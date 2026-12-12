//! Muse Film Studio — local web app (one .exe). Opens http://127.0.0.1:8765 in the browser.
mod assemble;
mod ffmpeg;
mod muse;
mod prompts;
mod store;
mod worker;

use axum::body::Bytes;
use axum::extract::{Path, Request};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde_json::{json, Value};
use tower::ServiceExt;
use tower_http::services::ServeFile;

use muse::Muse;
use store::{find, find_mut, lock, new_slot, now, s, slot_mut};

const INDEX: &str = include_str!("../ui/index.html");

struct ApiErr(StatusCode, String);
impl IntoResponse for ApiErr {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"detail": self.1}))).into_response()
    }
}
type R = Result<Json<Value>, ApiErr>;

fn err(code: u16, msg: &str) -> ApiErr {
    ApiErr(StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST), msg.into())
}
fn ok(extra: Value) -> R {
    let mut v = json!({"ok": true});
    if let Value::Object(m) = extra {
        for (k, x) in m {
            v[k] = x;
        }
    }
    Ok(Json(v))
}
fn body(b: &Bytes) -> Value {
    serde_json::from_slice(b).unwrap_or_else(|_| json!({}))
}
fn not_found() -> ApiErr {
    err(404, "Không tìm thấy dự án")
}

/// Run `f` on a project under the store lock, then save it.
fn edit<T>(pid: &str, f: impl FnOnce(&mut Value) -> Result<T, ApiErr>) -> Result<T, ApiErr> {
    let mut st = lock();
    let r = {
        let p = st.projects.get_mut(pid).ok_or_else(not_found)?;
        f(p)?
    };
    st.save(pid);
    Ok(r)
}

fn creds() -> Result<(String, String), ApiErr> {
    let st = lock();
    let (t, e) = (s(&st.settings, "token"), s(&st.settings, "email"));
    if t.is_empty() || e.is_empty() {
        return Err(err(400, "Chưa cài đặt token và email."));
    }
    Ok((t, e))
}

// ---------------------------------------------------------------- pages
async fn index() -> Html<&'static str> {
    Html(INDEX)
}

async fn media(Path((pid, path)): Path<(String, String)>, req: Request) -> Response {
    let base = lock().project_dir(&pid);
    let full = base.join(&path);
    let (Ok(b), Ok(f)) = (base.canonicalize(), full.canonicalize()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !f.starts_with(&b) || !f.is_file() {
        return StatusCode::NOT_FOUND.into_response();
    }
    match ServeFile::new(f).oneshot(req).await {
        Ok(r) => r.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

// ---------------------------------------------------------------- settings / account
async fn get_settings() -> Json<Value> {
    Json(lock().public_settings())
}

async fn put_settings(b: Bytes) -> Json<Value> {
    let mut st = lock();
    st.save_settings(&body(&b));
    Json(st.public_settings())
}

async fn status() -> Json<Value> {
    Json(worker::status())
}

async fn account() -> Json<Value> {
    let Ok((t, e)) = creds() else { return Json(json!({"error": "Chưa cài đặt token và email."})) };
    let res = tokio::task::spawn_blocking(move || Muse::new(&t, &e).account().map(|a| (e, a))).await;
    Json(match res {
        Ok(Ok((email, a))) => {
            let q = &a["quota"];
            json!({"email": email, "health": a["health"], "tier": q["tier"], "percentUsed": q["percentUsed"],
                   "resetsAt": q["resetsAt"], "quotaStatus": q["quotaStatus"]})
        }
        Ok(Err(e)) => json!({"error": e.to_string()}),
        Err(e) => json!({"error": e.to_string()}),
    })
}

async fn resume() -> R {
    let n = tokio::task::spawn_blocking(worker::resume).await.unwrap_or(0);
    ok(json!({"requeued": n}))
}

// ---------------------------------------------------------------- projects
async fn list_projects() -> Json<Value> {
    let st = lock();
    let mut out: Vec<Value> = st
        .projects
        .values()
        .map(|p| {
            let shots: Vec<&Value> = p["shots"].as_array().into_iter().flatten().filter(|x| !x["skip"].as_bool().unwrap_or(false)).collect();
            let done = shots.iter().filter(|x| !x["video"]["selected"].is_null()).count();
            json!({"id": p["id"], "title": p["title"], "created": p["created"], "stage": p["stage"], "shots": shots.len(), "done": done})
        })
        .collect();
    out.sort_by(|a, b| s(b, "created").cmp(&s(a, "created")));
    Json(json!(out))
}

async fn create_project(b: Bytes) -> R {
    let v = body(&b);
    let (title, script) = (s(&v, "title").trim().to_string(), s(&v, "script").trim().to_string());
    if title.is_empty() || script.is_empty() {
        return Err(err(400, "Cần tiêu đề và kịch bản"));
    }
    Ok(Json(lock().create(&title, &script)))
}

async fn get_project(Path(pid): Path<String>) -> R {
    lock().projects.get(&pid).cloned().map(Json).ok_or_else(not_found)
}

async fn delete_project(Path(pid): Path<String>) -> R {
    let mut st = lock();
    if !st.projects.contains_key(&pid) {
        return Err(not_found());
    }
    st.delete(&pid);
    ok(json!({}))
}

async fn put_script(Path(pid): Path<String>, b: Bytes) -> R {
    let v = body(&b);
    edit(&pid, |p| {
        let t = s(&v, "title");
        if !t.trim().is_empty() {
            p["title"] = json!(t.trim());
        }
        if v.get("script").is_some() {
            p["script"] = json!(s(&v, "script"));
        }
        Ok(())
    })?;
    ok(json!({}))
}

// ---------------------------------------------------------------- step 2: bible
async fn parse_bible(Path(pid): Path<String>) -> R {
    let start = edit(&pid, |p| {
        let b = &mut p["parse"]["bible"];
        if b["status"] == "queued" || b["status"] == "running" {
            return Ok(false);
        }
        b["chatId"] = Value::Null;
        b["tries"] = json!(0);
        b["error"] = Value::Null;
        Ok(true)
    })?;
    if start {
        worker::enqueue(&pid, "bible", "");
    }
    ok(json!({"started": start}))
}

/// Save edited characters / locations. Media slots and approvals are kept by id.
async fn put_bible(Path(pid): Path<String>, b: Bytes) -> R {
    let v = body(&b);
    edit(&pid, |p| {
        for key in ["characters", "locations"] {
            let Some(items) = v[key].as_array() else { continue };
            let old = p[key].clone();
            let mut new = vec![];
            for it in items {
                let id = s(it, "id");
                if id.is_empty() || s(it, "name").is_empty() {
                    continue;
                }
                let mut m = find(&old, &id).cloned().unwrap_or_else(|| json!({}));
                for f in ["name", "age", "gender", "appearance", "voice", "outfits", "description", "time_of_day"] {
                    if let Some(x) = it.get(f) {
                        m[f] = x.clone();
                    }
                }
                m["id"] = json!(id);
                if m["ref"].is_null() {
                    m["ref"] = new_slot();
                }
                if m["approved"].is_null() {
                    m["approved"] = json!(false);
                }
                if let Some(a) = it.get("approved").and_then(|a| a.as_bool()) {
                    m["approved"] = json!(a);
                }
                new.push(m);
            }
            p[key] = json!(new);
        }
        Ok(())
    })?;
    ok(json!({}))
}

async fn gen_ref(Path((pid, kind, item)): Path<(String, String, String)>, b: Bytes) -> R {
    if kind != "char" && kind != "loc" {
        return Err(err(400, "kind"));
    }
    let v = body(&b);
    edit(&pid, |p| {
        let sl = slot_mut(p, &kind, &item).ok_or_else(|| err(404, "Không tìm thấy"))?;
        if let Some(o) = v.get("prompt_override") {
            sl["prompt_override"] = json!(o.as_str().unwrap_or(""));
        }
        sl["attempts"] = json!(0);
        Ok(())
    })?;
    ok(json!({"queued": worker::enqueue(&pid, &kind, &item)}))
}

async fn gen_missing(Path(pid): Path<String>) -> R {
    let todo: Vec<(String, String)> = {
        let st = lock();
        let p = st.projects.get(&pid).ok_or_else(not_found)?;
        let mut t = vec![];
        for (kind, list) in [("char", "characters"), ("loc", "locations")] {
            for it in p[list].as_array().into_iter().flatten() {
                let r = &it["ref"];
                if r["selected"].is_null() && r["status"] != "queued" && r["status"] != "running" {
                    t.push((kind.to_string(), s(it, "id")));
                }
            }
        }
        t
    };
    let n = todo.iter().filter(|(k, i)| worker::enqueue(&pid, k, i)).count();
    ok(json!({"queued": n}))
}

async fn upload_ref(Path((pid, kind, item)): Path<(String, String, String)>, headers: HeaderMap, b: Bytes) -> R {
    let mime = headers.get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("image/jpeg").split(';').next().unwrap_or("").trim().to_string();
    let ext = match mime.as_str() {
        "image/jpeg" => ".jpg",
        "image/png" => ".png",
        "image/webp" => ".webp",
        _ => return Err(err(400, "Chỉ nhận ảnh JPG, PNG hoặc WebP")),
    };
    if b.is_empty() {
        return Err(err(400, "File trống"));
    }
    let (t, e) = creds()?;
    let data = b.to_vec();
    let m2 = mime.clone();
    let d2 = data.clone();
    let asset = tokio::task::spawn_blocking(move || Muse::new(&t, &e).upload(&d2, &m2))
        .await
        .map_err(|e| err(500, &e.to_string()))?
        .map_err(|e| err(502, &format!("Tải ảnh lên Muse lỗi: {e}")))?;
    let mut st = lock();
    let n = st.projects.get(&pid).and_then(|p| store::slot(p, &kind, &item)).and_then(|sl| sl["takes"].as_array().map(|a| a.len())).ok_or_else(|| err(404, "Không tìm thấy"))?;
    let rel = format!("refs/{kind}-{item}-u{}{ext}", n + 1);
    std::fs::write(st.path(&pid, &rel), &data).map_err(|e| err(500, &e.to_string()))?;
    {
        let p = st.projects.get_mut(&pid).ok_or_else(not_found)?;
        let sl = slot_mut(p, &kind, &item).ok_or_else(|| err(404, "Không tìm thấy"))?;
        sl["takes"].as_array_mut().unwrap().push(json!({"assetId": asset, "file": rel, "prompt": "(ảnh tải lên)", "text": "", "created": now()}));
        sl["selected"] = json!(n);
        sl["status"] = json!("done");
        sl["error"] = Value::Null;
    }
    st.save(&pid);
    ok(json!({}))
}

async fn put_ref_override(Path((pid, kind, item)): Path<(String, String, String)>, b: Bytes) -> R {
    let v = body(&b);
    edit(&pid, |p| {
        let sl = slot_mut(p, &kind, &item).ok_or_else(|| err(404, "Không tìm thấy"))?;
        sl["prompt_override"] = json!(s(&v, "prompt_override"));
        Ok(())
    })?;
    ok(json!({}))
}

async fn ref_prompt(Path((pid, kind, item)): Path<(String, String, String)>) -> R {
    let st = lock();
    let p = st.projects.get(&pid).ok_or_else(not_found)?;
    let list = if kind == "char" { "characters" } else { "locations" };
    let it = find(&p[list], &item).ok_or_else(|| err(404, "Không tìm thấy"))?;
    let auto = if kind == "char" { prompts::character_ref_prompt(it, &st.settings) } else { prompts::location_ref_prompt(it, &st.settings) };
    Ok(Json(json!({"auto": auto, "override": s(&it["ref"], "prompt_override")})))
}

async fn select_take(Path((pid, kind, item)): Path<(String, String, String)>, b: Bytes) -> R {
    let v = body(&b);
    let i = v["take"].as_u64().ok_or_else(|| err(400, "take"))? as usize;
    edit(&pid, |p| {
        let sl = slot_mut(p, &kind, &item).ok_or_else(|| err(404, "Không tìm thấy"))?;
        if i >= sl["takes"].as_array().map(|a| a.len()).unwrap_or(0) {
            return Err(err(400, "take"));
        }
        sl["selected"] = json!(i);
        Ok(())
    })?;
    ok(json!({}))
}

async fn approve(Path((pid, kind, item)): Path<(String, String, String)>, b: Bytes) -> R {
    let v = body(&b);
    let a = v["approved"].as_bool().unwrap_or(false);
    edit(&pid, |p| {
        let list = if kind == "char" { "characters" } else { "locations" };
        let it = find_mut(&mut p[list], &item).ok_or_else(|| err(404, "Không tìm thấy"))?;
        if a && it["ref"]["selected"].is_null() {
            return Err(err(400, "Cần có ảnh tham chiếu trước khi duyệt"));
        }
        it["approved"] = json!(a);
        Ok(())
    })?;
    ok(json!({}))
}

// ---------------------------------------------------------------- step 3: shots
async fn parse_shots(Path(pid): Path<String>) -> R {
    let n = edit(&pid, |p| {
        if p["characters"].as_array().map(|a| a.is_empty()).unwrap_or(true) {
            return Err(err(400, "Cần phân tích nhân vật trước"));
        }
        let scenes = prompts::split_scenes(&s(p, "script"));
        p["parse"]["scenes"] = json!(scenes
            .iter()
            .map(|sc| json!({"title": sc.title, "text": sc.text, "status": "idle", "chatId": null, "tries": 0, "error": null, "shots": []}))
            .collect::<Vec<_>>());
        p["shots"] = json!([]);
        p["next_shot"] = json!(1);
        Ok(scenes.len())
    })?;
    for i in 0..n {
        worker::enqueue(&pid, "scene", &i.to_string());
    }
    ok(json!({"scenes": n}))
}

async fn parse_scene(Path((pid, idx)): Path<(String, usize)>) -> R {
    edit(&pid, |p| {
        let sc = p["parse"]["scenes"].get_mut(idx).ok_or_else(|| err(404, "Không tìm thấy cảnh"))?;
        sc["chatId"] = Value::Null;
        sc["tries"] = json!(0);
        sc["error"] = Value::Null;
        Ok(())
    })?;
    ok(json!({"queued": worker::enqueue(&pid, "scene", &idx.to_string())}))
}

const SHOT_FIELDS: [&str; 11] = ["location", "characters", "camera", "action", "dialogue", "sound", "skip", "trim_start", "trim_end", "scene", "scene_title"];

/// Save the whole edited shot list (order, edits, new and deleted shots). Media is kept by shot id.
async fn put_shots(Path(pid): Path<String>, b: Bytes) -> R {
    let v = body(&b);
    edit(&pid, |p| {
        let old = p["shots"].clone();
        let mut next = p["next_shot"].as_u64().unwrap_or(old.as_array().map(|a| a.len() as u64).unwrap_or(0) + 1);
        let mut new = vec![];
        for it in v["shots"].as_array().into_iter().flatten() {
            let sid = s(it, "id");
            let mut sh = match find(&old, &sid) {
                Some(x) if !sid.is_empty() => x.clone(),
                _ => {
                    let id = format!("s{next:03}");
                    next += 1;
                    json!({"id": id, "keyframe": new_slot(), "video": new_slot(), "skip": false, "trim_start": 0, "trim_end": 0,
                           "scene": 0, "scene_title": "", "location": "", "characters": [], "camera": "", "action": "", "dialogue": [], "sound": ""})
                }
            };
            for f in SHOT_FIELDS {
                if let Some(x) = it.get(f) {
                    sh[f] = x.clone();
                }
            }
            new.push(sh);
        }
        p["shots"] = json!(new);
        p["next_shot"] = json!(next);
        Ok(())
    })?;
    ok(json!({}))
}

async fn put_shot(Path((pid, sid)): Path<(String, String)>, b: Bytes) -> R {
    let v = body(&b);
    edit(&pid, |p| {
        let sh = find_mut(&mut p["shots"], &sid).ok_or_else(|| err(404, "Không tìm thấy shot"))?;
        for f in SHOT_FIELDS {
            if let Some(x) = v.get(f) {
                sh[f] = x.clone();
            }
        }
        Ok(())
    })?;
    ok(json!({}))
}

async fn put_override(Path((pid, sid)): Path<(String, String)>, b: Bytes) -> R {
    let v = body(&b);
    edit(&pid, |p| {
        let sh = find_mut(&mut p["shots"], &sid).ok_or_else(|| err(404, "Không tìm thấy shot"))?;
        for stage in ["keyframe", "video"] {
            if let Some(x) = v.get(stage) {
                sh[stage]["prompt_override"] = json!(x.as_str().unwrap_or(""));
            }
        }
        Ok(())
    })?;
    ok(json!({}))
}

async fn shot_prompts(Path((pid, sid)): Path<(String, String)>) -> R {
    let st = lock();
    let p = st.projects.get(&pid).ok_or_else(not_found)?;
    let sh = find(&p["shots"], &sid).ok_or_else(|| err(404, "Không tìm thấy shot"))?;
    let set = &st.settings;
    let use_kf = set["use_keyframe"].as_bool().unwrap_or(true);
    let (kp, ki) = prompts::keyframe_job(p, sh, set);
    let kf = if use_kf { Some(prompts::selected_asset(&sh["keyframe"]).unwrap_or_else(|| "(khung hình đầu)".into())) } else { None };
    let (vp, vi) = prompts::video_job(p, sh, set, kf.as_deref());
    let keys = |v: &Value| v.as_object().map(|m| m.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
    Ok(Json(json!({
        "keyframe": {"auto": kp, "override": s(&sh["keyframe"], "prompt_override"), "inputs": keys(&ki)},
        "video": {"auto": vp, "override": s(&sh["video"], "prompt_override"), "inputs": keys(&vi)}
    })))
}

// ---------------------------------------------------------------- step 4: production
async fn produce(Path(pid): Path<String>) -> R {
    if !lock().projects.contains_key(&pid) {
        return Err(not_found());
    }
    let n = tokio::task::spawn_blocking(move || worker::produce(&pid)).await.unwrap_or(0);
    ok(json!({"queued": n}))
}

async fn retake(Path((pid, sid)): Path<(String, String)>, b: Bytes) -> R {
    let v = body(&b);
    let stage = { let x = s(&v, "stage"); if x.is_empty() { "video".to_string() } else { x } };
    if stage != "keyframe" && stage != "video" {
        return Err(err(400, "stage"));
    }
    let busy = edit(&pid, |p| {
        let sh = find_mut(&mut p["shots"], &sid).ok_or_else(|| err(404, "Không tìm thấy shot"))?;
        let sl = &mut sh[stage.as_str()];
        if sl["status"] == "queued" || sl["status"] == "running" {
            return Ok(true);
        }
        if let Some(o) = v.get("prompt_override") {
            sl["prompt_override"] = json!(o.as_str().unwrap_or(""));
        }
        sl["attempts"] = json!(0);
        if stage == "keyframe" && v["then_video"].as_bool().unwrap_or(true) {
            sl["then_video"] = json!(true);
        }
        Ok(false)
    })?;
    if busy {
        return ok(json!({"queued": false, "message": "Shot này đang chạy"}));
    }
    ok(json!({"queued": worker::enqueue(&pid, &stage, &sid)}))
}

async fn redownload(Path((pid, sid)): Path<(String, String)>) -> R {
    let (t, e) = creds()?;
    let todo: Vec<(String, usize, String, std::path::PathBuf, String)> = {
        let st = lock();
        let p = st.projects.get(&pid).ok_or_else(not_found)?;
        let sh = find(&p["shots"], &sid).ok_or_else(|| err(404, "Không tìm thấy shot"))?;
        let mut v = vec![];
        for k in ["keyframe", "video"] {
            for (i, take) in sh[k]["takes"].as_array().into_iter().flatten().enumerate() {
                if take["file"].is_null() {
                    let rel = format!("{}/{k}-{sid}-t{}{}", if k == "video" { "clips" } else { "keyframes" }, i + 1, if k == "video" { ".mp4" } else { ".webp" });
                    v.push((k.to_string(), i, s(take, "assetId"), st.path(&pid, &rel), rel));
                }
            }
        }
        v
    };
    let pid2 = pid.clone();
    let fixed = tokio::task::spawn_blocking(move || {
        let m = Muse::new(&t, &e);
        let mut n = 0;
        for (k, i, aid, dest, rel) in todo {
            if m.download(&aid, &dest).is_ok() {
                let mut st = lock();
                if let Some(p) = st.projects.get_mut(&pid2) {
                    if let Some(sh) = find_mut(&mut p["shots"], &sid) {
                        sh[k.as_str()]["takes"][i]["file"] = json!(rel);
                    }
                }
                st.save(&pid2);
                n += 1;
            }
        }
        n
    })
    .await
    .unwrap_or(0);
    ok(json!({"fixed": fixed}))
}

// ---------------------------------------------------------------- step 5: export
async fn upload_music(Path(pid): Path<String>, headers: HeaderMap, b: Bytes) -> R {
    let mime = headers.get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").split(';').next().unwrap_or("").trim().to_string();
    let ext = match mime.as_str() {
        "audio/mpeg" | "audio/mp3" => ".mp3",
        "audio/wav" | "audio/x-wav" | "audio/wave" => ".wav",
        "audio/mp4" | "audio/x-m4a" | "audio/m4a" => ".m4a",
        "audio/aac" => ".aac",
        "audio/ogg" => ".ogg",
        _ => return Err(err(400, "Chỉ nhận file MP3, WAV, M4A, AAC hoặc OGG")),
    };
    if b.is_empty() {
        return Err(err(400, "File trống"));
    }
    let rel = format!("export/music{ext}");
    let path = lock().path(&pid, &rel);
    std::fs::write(path, &b).map_err(|e| err(500, &e.to_string()))?;
    edit(&pid, |p| {
        p["export"]["music"] = json!(rel);
        Ok(())
    })?;
    ok(json!({"file": rel}))
}

async fn export(Path(pid): Path<String>, b: Bytes) -> R {
    let v = body(&b);
    edit(&pid, |p| {
        if let Some(x) = v["music_volume"].as_f64() {
            p["export"]["music_volume"] = json!(x);
        }
        if v["remove_music"].as_bool().unwrap_or(false) {
            p["export"]["music"] = Value::Null;
        }
        let st = p["stage"].as_u64().unwrap_or(1).max(5);
        p["stage"] = json!(st);
        Ok(())
    })?;
    ok(json!({"started": assemble::start_export(&pid)}))
}

// ---------------------------------------------------------------- main
fn data_root() -> std::path::PathBuf {
    if let Ok(d) = std::env::var("STUDIO_DATA") {
        return d.into();
    }
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|p| p.join("data")))
        .unwrap_or_else(|| "data".into())
}

fn pause_exit(code: i32) -> ! {
    if cfg!(windows) {
        println!("\nNhấn Enter để đóng...");
        let mut s = String::new();
        let _ = std::io::stdin().read_line(&mut s);
    }
    std::process::exit(code)
}

#[tokio::main]
async fn main() {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("cmd").args(["/c", "chcp 65001 >nul"]).status();
    }
    let port: u16 = std::env::var("STUDIO_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8765);
    let url = format!("http://127.0.0.1:{port}");
    let root = data_root();
    println!("🎬 Muse Film Studio {}", env!("CARGO_PKG_VERSION"));
    println!("Dữ liệu: {}", root.display());

    let listener = match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
        Ok(l) => l,
        Err(_) => {
            println!("Tool đang chạy sẵn ở {url} (hoặc cổng {port} đang bị chiếm). Mở trình duyệt...");
            let _ = open::that(&url);
            pause_exit(0);
        }
    };
    store::init(root);
    worker::start();

    let app = Router::new()
        .route("/", get(index))
        .route("/media/:pid/*path", get(media))
        .route("/api/settings", get(get_settings).put(put_settings))
        .route("/api/status", get(status))
        .route("/api/account", get(account))
        .route("/api/resume", post(resume))
        .route("/api/projects", get(list_projects).post(create_project))
        .route("/api/projects/:pid", get(get_project).delete(delete_project))
        .route("/api/projects/:pid/script", put(put_script))
        .route("/api/projects/:pid/parse_bible", post(parse_bible))
        .route("/api/projects/:pid/bible", put(put_bible))
        .route("/api/projects/:pid/refs/generate_missing", post(gen_missing))
        .route("/api/projects/:pid/refs/:kind/:item/generate", post(gen_ref))
        .route("/api/projects/:pid/refs/:kind/:item/upload", post(upload_ref))
        .route("/api/projects/:pid/refs/:kind/:item/override", put(put_ref_override))
        .route("/api/projects/:pid/refs/:kind/:item/prompt", get(ref_prompt))
        .route("/api/projects/:pid/select/:kind/:item", post(select_take))
        .route("/api/projects/:pid/approve/:kind/:item", post(approve))
        .route("/api/projects/:pid/parse_shots", post(parse_shots))
        .route("/api/projects/:pid/parse_scene/:idx", post(parse_scene))
        .route("/api/projects/:pid/shots", put(put_shots))
        .route("/api/projects/:pid/shots/:sid", put(put_shot))
        .route("/api/projects/:pid/shots/:sid/override", put(put_override))
        .route("/api/projects/:pid/shots/:sid/prompts", get(shot_prompts))
        .route("/api/projects/:pid/shots/:sid/retake", post(retake))
        .route("/api/projects/:pid/shots/:sid/redownload", post(redownload))
        .route("/api/projects/:pid/produce", post(produce))
        .route("/api/projects/:pid/music", post(upload_music))
        .route("/api/projects/:pid/export", post(export))
        .layer(axum::extract::DefaultBodyLimit::max(200 * 1024 * 1024));

    println!("Đang chạy tại {url}");
    println!("Đóng cửa sổ này để tắt tool. Tiến độ đã được lưu, mở lại sẽ chạy tiếp.\n");
    if std::env::var("STUDIO_NO_BROWSER").is_err() {
        let _ = open::that(&url);
    }
    if let Err(e) = axum::serve(listener, app).await {
        println!("Lỗi máy chủ: {e}");
        pause_exit(1);
    }
}
