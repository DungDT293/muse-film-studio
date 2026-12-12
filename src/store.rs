//! Projects live in data/projects/<id>/project.json next to their media. One global mutex guards every change.
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

use crate::prompts::DEFAULT_STYLE;

pub struct Store {
    pub root: PathBuf,
    pub projects: BTreeMap<String, Value>,
    pub settings: Value,
}

static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
pub static CONCURRENCY: AtomicUsize = AtomicUsize::new(4);

pub fn init(root: PathBuf) {
    let s = Store::load(root);
    CONCURRENCY.store(s.settings["concurrency"].as_u64().unwrap_or(4) as usize, Ordering::SeqCst);
    let _ = STORE.set(Mutex::new(s));
}

pub fn lock() -> MutexGuard<'static, Store> {
    STORE.get().expect("store").lock().unwrap_or_else(|e| e.into_inner())
}

pub fn now() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

pub fn new_slot() -> Value {
    json!({"status": "idle", "jobid": null, "error": null, "attempts": 0, "takes": [], "selected": null,
           "prompt_override": ""})
}

pub fn default_settings() -> Value {
    json!({"token": "", "email": "", "aspect": "16:9", "style": DEFAULT_STYLE, "use_keyframe": true, "concurrency": 4})
}

pub fn slugify(text: &str) -> String {
    let ascii = deunicode::deunicode(text).to_lowercase();
    let mut out = String::new();
    let mut dash = false;
    for c in ascii.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    let out = out.trim_end_matches('-').to_string();
    let out: String = out.chars().take(50).collect();
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() { "phim".into() } else { out }
}

pub fn write_json(path: &Path, v: &Value) {
    if let Some(d) = path.parent() {
        let _ = fs::create_dir_all(d);
    }
    let tmp = path.with_extension("json.tmp");
    if fs::write(&tmp, serde_json::to_vec_pretty(v).unwrap()).is_ok() {
        let _ = fs::rename(&tmp, path);
    }
}

// ---------------------------------------------------------------- small Value helpers
pub fn s(v: &Value, k: &str) -> String {
    match &v[k] {
        Value::String(x) => x.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

pub fn find<'a>(arr: &'a Value, id: &str) -> Option<&'a Value> {
    arr.as_array()?.iter().find(|x| x["id"].as_str() == Some(id))
}

pub fn find_mut<'a>(arr: &'a mut Value, id: &str) -> Option<&'a mut Value> {
    arr.as_array_mut()?.iter_mut().find(|x| x["id"].as_str() == Some(id))
}

/// kind: char | loc | keyframe | video
pub fn slot_mut<'a>(p: &'a mut Value, kind: &str, id: &str) -> Option<&'a mut Value> {
    let list = match kind {
        "char" => "characters",
        "loc" => "locations",
        "keyframe" | "video" => "shots",
        _ => return None,
    };
    let field = if kind == "char" || kind == "loc" { "ref" } else { kind };
    let it = find_mut(&mut p[list], id)?;
    if it.get(field).map(|v| v.is_null()).unwrap_or(true) {
        it[field] = new_slot();
    }
    it.get_mut(field)
}

pub fn slot<'a>(p: &'a Value, kind: &str, id: &str) -> Option<&'a Value> {
    let list = match kind {
        "char" => "characters",
        "loc" => "locations",
        "keyframe" | "video" => "shots",
        _ => return None,
    };
    let field = if kind == "char" || kind == "loc" { "ref" } else { kind };
    find(&p[list], id).map(|it| &it[field])
}

/// Parsing tasks and media slots share one "target" with a status field.
pub fn target_mut<'a>(p: &'a mut Value, kind: &str, item: &str) -> Option<&'a mut Value> {
    match kind {
        "bible" => p.pointer_mut("/parse/bible"),
        "scene" => {
            let i: usize = item.parse().ok()?;
            p.pointer_mut("/parse/scenes")?.as_array_mut()?.get_mut(i)
        }
        _ => slot_mut(p, kind, item),
    }
}

impl Store {
    fn load(root: PathBuf) -> Store {
        let pdir = root.join("projects");
        let _ = fs::create_dir_all(&pdir);
        let mut settings = default_settings();
        if let Ok(t) = fs::read_to_string(root.join("settings.json")) {
            if let Ok(Value::Object(m)) = serde_json::from_str::<Value>(&t) {
                for (k, v) in m {
                    settings[k] = v;
                }
            }
        }
        let mut projects = BTreeMap::new();
        if let Ok(rd) = fs::read_dir(&pdir) {
            for e in rd.flatten() {
                let f = e.path().join("project.json");
                if let Ok(t) = fs::read_to_string(&f) {
                    if let Ok(v) = serde_json::from_str::<Value>(&t) {
                        projects.insert(e.file_name().to_string_lossy().to_string(), v);
                    }
                }
            }
        }
        Store { root, projects, settings }
    }

    pub fn project_dir(&self, pid: &str) -> PathBuf {
        self.root.join("projects").join(pid)
    }

    /// Absolute path of a project file; creates its folder.
    pub fn path(&self, pid: &str, rel: &str) -> PathBuf {
        let mut p = self.project_dir(pid);
        for part in rel.split('/') {
            p.push(part);
        }
        if let Some(d) = p.parent() {
            let _ = fs::create_dir_all(d);
        }
        p
    }

    pub fn save(&self, pid: &str) {
        if let Some(p) = self.projects.get(pid) {
            write_json(&self.project_dir(pid).join("project.json"), p);
        }
    }

    pub fn save_settings(&mut self, values: &Value) {
        if let Value::Object(m) = values {
            for k in ["token", "email", "aspect", "style", "use_keyframe", "concurrency"] {
                if let Some(v) = m.get(k) {
                    if v.is_null() || (k == "token" && v.as_str() == Some("")) {
                        continue;
                    }
                    self.settings[k] = v.clone();
                }
            }
        }
        let c = self.settings["concurrency"].as_u64().unwrap_or(4).clamp(1, 8);
        self.settings["concurrency"] = json!(c);
        CONCURRENCY.store(c as usize, Ordering::SeqCst);
        write_json(&self.root.join("settings.json"), &self.settings);
    }

    pub fn public_settings(&self) -> Value {
        let mut s2 = self.settings.clone();
        let tok = s(&self.settings, "token");
        if let Some(m) = s2.as_object_mut() {
            m.remove("token");
        }
        s2["has_token"] = json!(!tok.is_empty());
        let chars: Vec<char> = tok.chars().collect();
        s2["token_hint"] = json!(if chars.len() > 12 {
            format!("{}…{}", chars[..5].iter().collect::<String>(), chars[chars.len() - 4..].iter().collect::<String>())
        } else {
            String::new()
        });
        s2
    }

    pub fn create(&mut self, title: &str, script: &str) -> Value {
        let base = slugify(title);
        let mut pid = base.clone();
        let mut i = 2;
        while self.projects.contains_key(&pid) || self.project_dir(&pid).exists() {
            pid = format!("{base}-{i}");
            i += 1;
        }
        let p = json!({
            "id": pid, "title": title, "script": script, "created": now(), "stage": 1,
            "parse": {"bible": {"status": "idle", "chatId": null, "error": null, "tries": 0}, "scenes": []},
            "characters": [], "locations": [], "shots": [],
            "export": {"status": "idle", "progress": "", "file": null, "error": null, "music": null, "music_volume": 0.15},
            "log": []
        });
        let _ = fs::create_dir_all(self.project_dir(&pid));
        self.projects.insert(pid.clone(), p.clone());
        self.save(&pid);
        p
    }

    pub fn delete(&mut self, pid: &str) {
        self.projects.remove(pid);
        let _ = fs::remove_dir_all(self.project_dir(pid));
    }

    pub fn log(&mut self, pid: &str, msg: &str) {
        if let Some(p) = self.projects.get_mut(pid) {
            if !p["log"].is_array() {
                p["log"] = json!([]);
            }
            let log = p["log"].as_array_mut().unwrap();
            log.push(json!(format!("[{}] {}", now(), msg)));
            let n = log.len();
            if n > 300 {
                log.drain(0..n - 300);
            }
            self.save(pid);
        }
    }
}
