//! Background queue: script-parsing chats, reference images, keyframes and clips.
//! State lives in project.json; the queue only holds keys, so a restart picks up where it stopped:
//! a job that was already sent keeps its jobid and is only polled again, never resent.
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::panic::AssertUnwindSafe;
use std::sync::atomic::Ordering;
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::thread::{sleep, spawn};
use std::time::{Duration, Instant};

use crate::muse::{assistant_text, error_of, Muse, MuseErr};
use crate::prompts as P;
use crate::store::{self, find, find_mut, lock, new_slot, now, s, slot, slot_mut, target_mut, CONCURRENCY};

const MAX_THREADS: usize = 8;

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Key {
    pub pid: String,
    pub kind: String,
    pub item: String,
}

struct WState {
    queue: VecDeque<Key>,
    inflight: HashSet<Key>,
    active: usize,
    paused: bool,
    reason: String,
    resets_at: Option<String>,
}

struct Worker {
    st: Mutex<WState>,
    cv: Condvar,
}

static W: OnceLock<Worker> = OnceLock::new();

fn w() -> &'static Worker {
    W.get_or_init(|| Worker {
        st: Mutex::new(WState { queue: VecDeque::new(), inflight: HashSet::new(), active: 0, paused: false,
                                reason: String::new(), resets_at: None }),
        cv: Condvar::new(),
    })
}

fn wl() -> MutexGuard<'static, WState> {
    w().st.lock().unwrap_or_else(|e| e.into_inner())
}

fn poll() -> f64 {
    std::env::var("STUDIO_POLL").ok().and_then(|v| v.parse().ok()).unwrap_or(10.0)
}

fn is_paused() -> bool {
    wl().paused
}

// ------------------------------------------------------------------ helpers
fn with_project<R>(pid: &str, f: impl FnOnce(&mut Value) -> R) -> Option<R> {
    let mut st = lock();
    let r = {
        let p = st.projects.get_mut(pid)?;
        f(p)
    };
    st.save(pid);
    Some(r)
}

fn with_target<R>(pid: &str, kind: &str, item: &str, f: impl FnOnce(&mut Value) -> R) -> Option<R> {
    with_project(pid, |p| target_mut(p, kind, item).map(f)).flatten()
}

fn set_state(key: &Key, status: &str, error: Option<String>) {
    let media = !matches!(key.kind.as_str(), "bible" | "scene");
    with_target(&key.pid, &key.kind, &key.item, |t| {
        t["status"] = json!(status);
        t["error"] = json!(error);
        if media && status != "running" {
            t["jobid"] = Value::Null;
        }
    });
}

fn log(pid: &str, msg: &str) {
    lock().log(pid, msg);
}

fn client() -> Result<Muse, String> {
    let st = lock();
    let (t, e) = (s(&st.settings, "token"), s(&st.settings, "email"));
    if t.is_empty() || e.is_empty() {
        return Err("Chưa nhập token useapi.net và email tài khoản Muse trong Cài đặt.".into());
    }
    Ok(Muse::new(&t, &e))
}

// ------------------------------------------------------------------ public API
pub fn start() {
    w();
    for _ in 0..MAX_THREADS {
        spawn(run_loop);
    }
    spawn(monitor);
    recover();
}

pub fn status() -> Value {
    let g = wl();
    json!({"paused": g.paused, "reason": g.reason, "resets_at": g.resets_at, "queued": g.queue.len(), "active": g.active})
}

pub fn enqueue(pid: &str, kind: &str, item: &str) -> bool {
    let key = Key { pid: pid.into(), kind: kind.into(), item: item.into() };
    if wl().inflight.contains(&key) {
        return false;
    }
    let ok = with_target(pid, kind, item, |t| {
        if t["status"] != "running" {
            t["status"] = json!("queued");
            t["error"] = Value::Null;
        }
    })
    .is_some();
    if !ok {
        return false;
    }
    {
        let mut g = wl();
        if !g.inflight.insert(key.clone()) {
            return false;
        }
        g.queue.push_back(key);
    }
    w().cv.notify_all();
    true
}

fn pending_keys(statuses: &[&str]) -> Vec<Key> {
    let st = lock();
    let mut keys = vec![];
    let has = |v: &Value| statuses.contains(&v["status"].as_str().unwrap_or(""));
    for (pid, p) in &st.projects {
        let k = |kind: &str, item: String| Key { pid: pid.clone(), kind: kind.into(), item };
        if has(&p["parse"]["bible"]) {
            keys.push(k("bible", String::new()));
        }
        for (i, sc) in p["parse"]["scenes"].as_array().into_iter().flatten().enumerate() {
            if has(sc) {
                keys.push(k("scene", i.to_string()));
            }
        }
        for (kind, list) in [("char", "characters"), ("loc", "locations")] {
            for it in p[list].as_array().into_iter().flatten() {
                if has(&it["ref"]) {
                    keys.push(k(kind, s(it, "id")));
                }
            }
        }
        for sh in p["shots"].as_array().into_iter().flatten() {
            for kind in ["keyframe", "video"] {
                if has(&sh[kind]) {
                    keys.push(k(kind, s(sh, "id")));
                }
            }
        }
    }
    keys
}

fn recover() {
    {
        let mut st = lock();
        let pids: Vec<String> = st.projects.keys().cloned().collect();
        for pid in pids {
            let changed = {
                let p = st.projects.get_mut(&pid).unwrap();
                if p["export"]["status"] == "running" {
                    p["export"]["status"] = json!("error");
                    p["export"]["error"] = json!("Ứng dụng đã tắt giữa chừng. Bấm Ghép phim lại.");
                    true
                } else {
                    false
                }
            };
            if changed {
                st.save(&pid);
            }
        }
    }
    for k in pending_keys(&["queued", "running", "waiting_quota"]) {
        enqueue(&k.pid, &k.kind, &k.item);
    }
}

pub fn resume() -> usize {
    {
        let mut g = wl();
        g.paused = false;
        g.reason.clear();
    }
    let keys = pending_keys(&["waiting_quota"]);
    let n = keys.len();
    for k in keys {
        enqueue(&k.pid, &k.kind, &k.item);
    }
    n
}

fn pause(reason: &str, muse: Option<&Muse>) {
    {
        let mut g = wl();
        g.paused = true;
        g.reason = reason.into();
    }
    let acc = match muse {
        Some(m) => m.account().ok(),
        None => client().ok().and_then(|m| m.account().ok()),
    };
    if let Some(r) = acc.and_then(|a| a["quota"]["resetsAt"].as_str().map(String::from)) {
        wl().resets_at = Some(r);
    }
}

/// While paused for the weekly allowance, check the account every 10 minutes after resetsAt.
fn monitor() {
    loop {
        sleep(Duration::from_secs(60));
        let (paused, resets) = {
            let g = wl();
            (g.paused, g.resets_at.clone())
        };
        if !paused {
            continue;
        }
        let due = resets
            .and_then(|r| chrono::DateTime::parse_from_rfc3339(&r).ok())
            .map(|t| chrono::Utc::now() >= t)
            .unwrap_or(true);
        if !due {
            continue;
        }
        if let Ok(m) = client() {
            if let Ok(acc) = m.account() {
                let q = &acc["quota"];
                let health_ok = acc["health"].as_str().map(|h| h == "OK").unwrap_or(true);
                let quota_ok = q["quotaStatus"].as_str().map(|x| x == "SUFFICIENT").unwrap_or(true);
                if health_ok && quota_ok {
                    resume();
                } else if let Some(r) = q["resetsAt"].as_str() {
                    wl().resets_at = Some(r.into());
                }
            }
        }
        sleep(Duration::from_secs(540));
    }
}

fn run_loop() {
    loop {
        let key = {
            let mut g = wl();
            loop {
                if g.active < CONCURRENCY.load(Ordering::SeqCst).max(1) {
                    if let Some(k) = g.queue.pop_front() {
                        g.active += 1;
                        break k;
                    }
                }
                g = w().cv.wait_timeout(g, Duration::from_secs(5)).unwrap_or_else(|e| e.into_inner()).0;
            }
        };
        let again = std::panic::catch_unwind(AssertUnwindSafe(|| run(&key))).unwrap_or_else(|_| {
            set_state(&key, "error", Some("Lỗi không mong đợi trong tool. Bấm Làm lại.".into()));
            None
        });
        {
            let mut g = wl();
            g.active -= 1;
            g.inflight.remove(&key);
        }
        w().cv.notify_all();
        if let Some(d) = again {
            spawn(move || {
                sleep(d);
                enqueue(&key.pid, &key.kind, &key.item);
            });
        }
    }
}

fn run(key: &Key) -> Option<Duration> {
    if !lock().projects.contains_key(&key.pid) {
        return None;
    }
    match key.kind.as_str() {
        "bible" | "scene" => chat_task(key),
        _ => media(key),
    }
}

fn handle_api_error(key: &Key, e: &MuseErr, muse: Option<&Muse>) -> Option<Duration> {
    match e.status() {
        412 => {
            pause("Hết hạn mức tuần của tài khoản Muse.", muse);
            set_state(key, "waiting_quota", Some("Đang chờ hạn mức tuần mới.".into()));
            log(&key.pid, "Hết hạn mức tuần Muse: tạm dừng, sẽ tự chạy tiếp khi hạn mức được làm mới.");
        }
        596 => {
            let r = "Tài khoản Muse cần đăng nhập lại (kiểm tra bảo mật của Meta). Đăng nhập muse.ai rồi thêm lại tài khoản trên useapi.net.";
            pause(r, muse);
            set_state(key, "waiting_quota", Some(r.into()));
        }
        403 => set_state(key, "error", Some(format!("Muse từ chối: {}. Hãy sửa prompt rồi làm lại.", e.message()))),
        401 => set_state(key, "error", Some("Token useapi.net không đúng.".into())),
        _ => set_state(key, "error", Some(e.to_string())),
    }
    None
}

// ------------------------------------------------------------------ chats (script parsing)
fn chat_task(key: &Key) -> Option<Duration> {
    let (pid, kind, item) = (key.pid.as_str(), key.kind.as_str(), key.item.as_str());
    if is_paused() {
        set_state(key, "waiting_quota", Some("Đang chờ hạn mức tuần mới.".into()));
        return None;
    }
    let muse = match client() {
        Ok(m) => m,
        Err(e) => {
            set_state(key, "error", Some(e));
            return None;
        }
    };
    let prep = with_project(pid, |p| {
        let (chars, locs, title, script) = (p["characters"].clone(), p["locations"].clone(), s(p, "title"), s(p, "script"));
        let t = target_mut(p, kind, item)?;
        t["status"] = json!("running");
        let chat_id = t["chatId"].as_str().filter(|x| !x.is_empty()).map(String::from);
        let mut msg = if kind == "bible" {
            P::bible_prompt(&title, &script)
        } else {
            P::shots_prompt(&chars, &locs, item.parse().unwrap_or(0), &s(t, "text"))
        };
        if t["tries"].as_u64().unwrap_or(0) > 0 {
            msg.push_str(P::RETRY_SUFFIX);
        }
        Some((chat_id, msg))
    })
    .flatten();
    let (chat_id, message) = prep?;

    let chat_id = match chat_id {
        Some(c) => c,
        None => match muse.chat_start(&message) {
            Ok(c) => {
                with_target(pid, kind, item, |t| t["chatId"] = json!(c));
                c
            }
            Err(MuseErr::NoAnswer(m)) => {
                set_state(key, "error", Some(m));
                return None;
            }
            Err(e) => return handle_api_error(key, &e, Some(&muse)),
        },
    };
    let chat = match muse.run_chat(&chat_id, poll().min(8.0), 900) {
        Ok(c) => c,
        Err(e) => {
            if e.status() != 504 {
                with_target(pid, kind, item, |t| t["chatId"] = Value::Null);
            }
            return handle_api_error(key, &e, Some(&muse));
        }
    };

    let text = assistant_text(&chat);
    let data = P::extract_json(&text);
    let result = with_project(pid, |p| {
        let ok = match (kind, &data) {
            ("bible", Some(d)) if d["characters"].as_array().map(|a| !a.is_empty()).unwrap_or(false) => {
                apply_bible(p, d);
                let st = p["stage"].as_u64().unwrap_or(1).max(2);
                p["stage"] = json!(st);
                true
            }
            ("scene", Some(d)) if d["shots"].as_array().map(|a| !a.is_empty()).unwrap_or(false) => {
                let shots: Vec<Value> = d["shots"].as_array().unwrap().iter().filter(|x| x.is_object()).map(|x| norm_shot(p, x)).collect();
                if let Some(t) = target_mut(p, kind, item) {
                    t["shots"] = json!(shots);
                }
                true
            }
            _ => false,
        };
        let t = target_mut(p, kind, item)?;
        if ok {
            t["status"] = json!("done");
            t["error"] = Value::Null;
        } else {
            let tries = t["tries"].as_u64().unwrap_or(0) + 1;
            t["tries"] = json!(tries);
            t["chatId"] = Value::Null;
            if tries < 3 {
                t["status"] = json!("queued");
            } else {
                t["status"] = json!("error");
                let snippet: String = text.chars().take(300).collect();
                t["error"] = json!(format!("Muse không trả về JSON hợp lệ sau 3 lần. Câu trả lời cuối: {snippet}"));
            }
        }
        let requeue = t["status"] == "queued";
        if ok && kind == "scene" {
            merge_scene(p, item.parse().unwrap_or(0));
        }
        Some((ok, requeue))
    })
    .flatten();
    match result {
        Some((true, _)) => {
            log(pid, &if kind == "bible" {
                "Đã phân tích nhân vật và bối cảnh.".to_string()
            } else {
                format!("Đã chia shot cho cảnh {}.", item.parse::<usize>().unwrap_or(0) + 1)
            });
            None
        }
        Some((false, true)) => Some(Duration::from_secs(5)),
        _ => None,
    }
}

fn uid(base: &str, used: &mut HashSet<String>) -> String {
    let base = store::slugify(if base.is_empty() { "x" } else { base });
    let mut id = base.clone();
    let mut i = 2;
    while used.contains(&id) {
        id = format!("{base}-{i}");
        i += 1;
    }
    used.insert(id.clone());
    id
}

fn apply_bible(p: &mut Value, data: &Value) {
    let mut used = HashSet::new();
    let mut chars = vec![];
    for c in data["characters"].as_array().into_iter().flatten() {
        let name = s(c, "name");
        if name.is_empty() {
            continue;
        }
        let id_src = { let i = s(c, "id"); if i.is_empty() { name.clone() } else { i } };
        let cid = uid(&id_src, &mut used);
        let mut oused = HashSet::new();
        let outfits: Vec<Value> = c["outfits"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|o| !s(o, "description").is_empty())
            .map(|o| {
                let oid = { let i = s(o, "id"); if i.is_empty() { "o".into() } else { i } };
                json!({"id": uid(&oid, &mut oused), "label": s(o, "label"), "description": s(o, "description")})
            })
            .collect();
        chars.push(json!({"id": cid, "source_id": c["id"], "name": name, "age": c["age"], "gender": s(c, "gender"),
            "appearance": s(c, "appearance"), "voice": s(c, "voice"), "outfits": outfits, "approved": false, "ref": new_slot()}));
    }
    let mut used = HashSet::new();
    let mut locs = vec![];
    for l in data["locations"].as_array().into_iter().flatten() {
        let name = s(l, "name");
        if name.is_empty() {
            continue;
        }
        let id_src = { let i = s(l, "id"); if i.is_empty() { name.clone() } else { i } };
        locs.push(json!({"id": uid(&id_src, &mut used), "source_id": l["id"], "name": name,
            "description": s(l, "description"), "time_of_day": s(l, "time_of_day"), "approved": false, "ref": new_slot()}));
    }
    p["characters"] = json!(chars);
    p["locations"] = json!(locs);
}

fn norm_shot(p: &Value, sh: &Value) -> Value {
    let cids: HashSet<String> = p["characters"].as_array().into_iter().flatten().map(|c| s(c, "id")).collect();
    let lids: HashSet<String> = p["locations"].as_array().into_iter().flatten().map(|l| s(l, "id")).collect();
    let mut chars: Vec<Value> = vec![];
    for e in sh["characters"].as_array().into_iter().flatten() {
        let (id, outfit) = match e {
            Value::String(x) => (x.clone(), String::new()),
            Value::Object(_) => (s(e, "id"), s(e, "outfit")),
            _ => continue,
        };
        if cids.contains(&id) && !chars.iter().any(|c| c["id"] == id.as_str()) {
            chars.push(json!({"id": id, "outfit": outfit}));
        }
    }
    let dlg: Vec<Value> = sh["dialogue"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| !s(d, "line").trim().is_empty())
        .map(|d| json!({"speaker": s(d, "speaker"), "emotion": s(d, "emotion"), "line": s(d, "line").trim()}))
        .collect();
    let loc = s(sh, "location");
    let _ = lids.contains(&loc);
    json!({"location": loc, "characters": chars, "camera": s(sh, "camera"), "action": s(sh, "action"),
           "dialogue": dlg, "sound": s(sh, "sound")})
}

/// Put the scene's new shots in place of its old ones, keeping scene order.
fn merge_scene(p: &mut Value, idx: usize) {
    let sc = p["parse"]["scenes"][idx].clone();
    let old: Vec<Value> = p["shots"].as_array().cloned().unwrap_or_default();
    let scene_of = |x: &Value| x["scene"].as_u64().unwrap_or(0) as usize;
    let others: Vec<Value> = old.into_iter().filter(|x| scene_of(x) != idx).collect();
    let mut taken: HashSet<String> = others.iter().map(|x| s(x, "id")).collect();
    let mut new = vec![];
    for (k, shot) in sc["shots"].as_array().into_iter().flatten().enumerate() {
        let mut sid = format!("c{:02}-{:02}", idx + 1, k + 1);
        while taken.contains(&sid) {
            sid.push('b');
        }
        taken.insert(sid.clone());
        let mut x = shot.clone();
        x["id"] = json!(sid);
        x["scene"] = json!(idx);
        x["scene_title"] = sc["title"].clone();
        x["skip"] = json!(false);
        x["trim_start"] = json!(0);
        x["trim_end"] = json!(0);
        x["keyframe"] = new_slot();
        x["video"] = new_slot();
        new.push(x);
    }
    let mut all: Vec<Value> = others.iter().filter(|x| scene_of(x) < idx).cloned().collect();
    all.extend(new);
    all.extend(others.iter().filter(|x| scene_of(x) > idx).cloned());
    p["shots"] = json!(all);
    let all_done = p["parse"]["scenes"].as_array().map(|a| a.iter().all(|x| x["status"] == "done")).unwrap_or(false);
    if all_done {
        let st = p["stage"].as_u64().unwrap_or(1).max(3);
        p["stage"] = json!(st);
    }
}

// ------------------------------------------------------------------ media jobs
pub fn build(p: &Value, kind: &str, item: &str, settings: &Value) -> Result<(String, String, Value), String> {
    let (job, mut prompt, inputs, slot_v) = match kind {
        "char" => {
            let c = find(&p["characters"], item).ok_or("Không tìm thấy nhân vật")?;
            ("image", P::character_ref_prompt(c, settings), json!({}), &c["ref"])
        }
        "loc" => {
            let l = find(&p["locations"], item).ok_or("Không tìm thấy bối cảnh")?;
            ("image", P::location_ref_prompt(l, settings), json!({}), &l["ref"])
        }
        _ => {
            let sh = find(&p["shots"], item).ok_or("Không tìm thấy shot")?;
            if kind == "keyframe" {
                let (pr, inp) = P::keyframe_job(p, sh, settings);
                ("image", pr, inp, &sh["keyframe"])
            } else {
                let kf = if settings["use_keyframe"].as_bool().unwrap_or(true) { P::selected_asset(&sh["keyframe"]) } else { None };
                let (pr, inp) = P::video_job(p, sh, settings, kf.as_deref());
                ("video", pr, inp, &sh["video"])
            }
        }
    };
    let ov = s(slot_v, "prompt_override");
    if !ov.trim().is_empty() {
        prompt = ov.trim().to_string();
    }
    if !P::referenced_inputs_ok(&prompt, &inputs) {
        let names: Vec<String> = inputs.as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default();
        return Err(format!(
            "Prompt nhắc tới image_N không có trong ảnh tham chiếu của shot này. Ảnh đang gửi: {}.",
            if names.is_empty() { "không có".into() } else { names.join(", ") }
        ));
    }
    Ok((job.into(), prompt, inputs))
}

fn media(key: &Key) -> Option<Duration> {
    let (pid, kind, item) = (key.pid.as_str(), key.kind.as_str(), key.item.as_str());
    let paused = is_paused();
    // Phase 1: decide what to send (under the store lock)
    enum Next {
        Stop,
        Go(Option<String>, Value),
    }
    let next = {
        let mut st = lock();
        let settings = st.settings.clone();
        let decided = {
            let Some(p) = st.projects.get_mut(pid) else { return None };
            let jobid = slot(p, kind, item).and_then(|sl| sl["jobid"].as_str().filter(|x| !x.is_empty()).map(String::from));
            if slot(p, kind, item).is_none() {
                Next::Stop
            } else if jobid.is_none() && paused {
                let sl = slot_mut(p, kind, item).unwrap();
                sl["status"] = json!("waiting_quota");
                sl["error"] = json!("Đang chờ hạn mức tuần mới.");
                Next::Stop
            } else if jobid.is_none() {
                match build(p, kind, item, &settings) {
                    Err(e) => {
                        let sl = slot_mut(p, kind, item).unwrap();
                        sl["status"] = json!("error");
                        sl["error"] = json!(e);
                        Next::Stop
                    }
                    Ok((job, prompt, inputs)) => {
                        let pending = json!({"job": job, "prompt": prompt, "inputs": inputs});
                        let sl = slot_mut(p, kind, item).unwrap();
                        sl["pending"] = pending.clone();
                        sl["status"] = json!("running");
                        sl["error"] = Value::Null;
                        Next::Go(None, pending)
                    }
                }
            } else {
                let sl = slot_mut(p, kind, item).unwrap();
                sl["status"] = json!("running");
                sl["error"] = Value::Null;
                let pending = sl["pending"].clone();
                Next::Go(jobid, pending)
            }
        };
        st.save(pid);
        decided
    };
    let (jobid, pending) = match next {
        Next::Stop => return None,
        Next::Go(j, p) => (j, p),
    };
    let muse = match client() {
        Ok(m) => m,
        Err(e) => {
            set_state(key, "error", Some(e));
            return None;
        }
    };

    // Phase 2: send once
    let jobid = match jobid {
        Some(j) => j,
        None => {
            match muse.submit(&s(&pending, "job"), &s(&pending, "prompt"), &pending["inputs"]) {
                Ok(j) => {
                    with_target(pid, kind, item, |sl| {
                        sl["jobid"] = json!(j);
                        sl["submitted"] = json!(now());
                    });
                    j
                }
                Err(MuseErr::NoAnswer(m)) => {
                    set_state(key, "error", Some(m));
                    return None;
                }
                Err(e) if e.status() == 400 => {
                    set_state(key, "error", Some(format!("Muse không nhận yêu cầu (400): {}", e.message())));
                    return None;
                }
                Err(e) => return handle_api_error(key, &e, Some(&muse)),
            }
        }
    };

    // Phase 3: poll until the job leaves "started"
    let start = Instant::now();
    let job = loop {
        sleep(Duration::from_secs_f64(poll()));
        match muse.job(&jobid) {
            Err(e) => {
                set_state(key, "error", Some(format!("Không đọc được job {jobid}: {e}")));
                return None;
            }
            Ok(j) => {
                let st = s(&j, "status");
                if !["started", "created", "queued", "running"].contains(&st.as_str()) {
                    break j;
                }
            }
        }
        if start.elapsed().as_secs() > 1800 {
            set_state(key, "error", Some(format!("Job {jobid} chạy quá 30 phút. Bấm Làm lại để thử lại.")));
            return None;
        }
    };

    if job["status"] == "completed" {
        let want = if kind == "video" { "video" } else { "image" };
        let asset = job["result"]["assets"].as_array().and_then(|a| a.iter().find(|x| x["type"] == want).cloned());
        let Some(asset) = asset else {
            let said: String = s(&job["result"], "text").chars().take(200).collect();
            set_state(key, "error", Some(format!("Job xong nhưng không có file {want}. Muse nói: {said}")));
            return None;
        };
        let folder = match kind { "char" | "loc" => "refs", "keyframe" => "keyframes", _ => "clips" };
        let (n, dest_rel) = {
            let st = lock();
            let n = st.projects.get(pid).and_then(|p| slot(p, kind, item)).and_then(|sl| sl["takes"].as_array().map(|a| a.len())).unwrap_or(0) + 1;
            let mime = s(&asset, "mime");
            let ext = if want == "video" { ".mp4" } else if mime.contains("png") { ".png" } else if mime.contains("jpeg") { ".jpg" } else { ".webp" };
            (n, format!("{folder}/{kind}-{item}-t{n}{ext}"))
        };
        let _ = n;
        let dest = lock().path(pid, &dest_rel);
        let aid = s(&asset, "assetId");
        let file = match muse.download(&aid, &dest) {
            Ok(()) => json!(dest_rel),
            Err(e) => {
                log(pid, &format!("{kind} {item}: tạo xong nhưng chưa tải được file ({e}). Bấm Tải lại file."));
                Value::Null
            }
        };
        let then_video = with_project(pid, |p| {
            let mut then_video = false;
            if let Some(sl) = slot_mut(p, kind, item) {
                if !sl["takes"].is_array() {
                    sl["takes"] = json!([]);
                }
                sl["takes"].as_array_mut().unwrap().push(json!({"assetId": aid, "file": file, "prompt": pending["prompt"],
                    "text": s(&job["result"], "text"), "created": now()}));
                let len = sl["takes"].as_array().unwrap().len();
                sl["selected"] = json!(len - 1);
                sl["status"] = json!("done");
                sl["error"] = Value::Null;
                sl["jobid"] = Value::Null;
                sl["attempts"] = json!(0);
                if let Some(m) = sl.as_object_mut() {
                    m.remove("pending");
                    if kind == "keyframe" {
                        then_video = m.remove("then_video").and_then(|v| v.as_bool()).unwrap_or(false);
                    }
                }
            }
            if kind == "char" || kind == "loc" {
                let list = if kind == "char" { "characters" } else { "locations" };
                if let Some(it) = find_mut(&mut p[list], item) {
                    it["approved"] = json!(false);
                }
            }
            then_video
        })
        .unwrap_or(false);
        if then_video {
            enqueue(pid, "video", item);
        }
        return None;
    }

    let (code, message) = error_of(0, &job);
    let retry = with_target(pid, kind, item, |sl| {
        sl["jobid"] = Value::Null;
        let attempts = sl["attempts"].as_u64().unwrap_or(0);
        if (code == 503 || code == 429) && attempts < 3 {
            sl["attempts"] = json!(attempts + 1);
            sl["status"] = json!("queued");
            true
        } else {
            false
        }
    })
    .unwrap_or(false);
    if retry {
        return Some(Duration::from_secs(if code == 429 { 60 } else { 15 }));
    }
    match code {
        504 => set_state(key, "error", Some(format!(
            "Muse không xong kịp giờ (504), có thể vẫn đã tạo file. Job {jobid}. Kiểm tra thư viện Muse trước khi bấm Làm lại."))),
        502 => set_state(key, "error", Some(format!("Muse tạo file nhưng API không đọc được (502). Báo job {jobid} cho useapi.net."))),
        _ => return handle_api_error(key, &MuseErr::Api { status: code, message }, Some(&muse)),
    }
    None
}

// ------------------------------------------------------------------ user actions
/// Queue every shot that has no clip yet.
pub fn produce(pid: &str) -> usize {
    let use_kf = lock().settings["use_keyframe"].as_bool().unwrap_or(true);
    let todo = with_project(pid, |p| {
        let mut todo = vec![];
        for sh in p["shots"].as_array_mut().into_iter().flatten() {
            if sh["skip"].as_bool().unwrap_or(false) {
                continue;
            }
            let busy = |v: &Value| v["status"] == "queued" || v["status"] == "running";
            if !sh["video"]["selected"].is_null() || busy(&sh["video"]) {
                continue;
            }
            if use_kf && sh["keyframe"]["selected"].is_null() {
                if busy(&sh["keyframe"]) {
                    continue;
                }
                sh["keyframe"]["then_video"] = json!(true);
                todo.push(("keyframe".to_string(), s(sh, "id")));
            } else {
                todo.push(("video".to_string(), s(sh, "id")));
            }
        }
        let st = p["stage"].as_u64().unwrap_or(1).max(4);
        p["stage"] = json!(st);
        todo
    })
    .unwrap_or_default();
    todo.iter().filter(|(k, sid)| enqueue(pid, k, sid)).count()
}
