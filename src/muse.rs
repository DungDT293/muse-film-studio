//! Client for the useapi.net Muse API (third party, not affiliated with Meta). Docs: https://useapi.net/docs/api-muse-v1
//! Rules from the official examples (github.com/useapi/muse-api):
//! - a POST that got no answer is never resent automatically (it may already be running and charged);
//! - 429 / 503 mean nothing was made: safe to send again after a pause;
//! - GETs and uploads are free and safe to repeat.
use serde_json::{json, Value};
use std::io::Read;
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

const UA: &str = "Mozilla/5.0 (compatible; muse-film-studio/1.0)";

#[derive(Debug)]
pub enum MuseErr {
    Api { status: i64, message: String },
    NoAnswer(String),
}

impl std::fmt::Display for MuseErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MuseErr::Api { status, message } => write!(f, "HTTP {status}: {message}"),
            MuseErr::NoAnswer(m) => write!(f, "{m}"),
        }
    }
}

impl MuseErr {
    pub fn status(&self) -> i64 {
        match self {
            MuseErr::Api { status, .. } => *status,
            MuseErr::NoAnswer(_) => 0,
        }
    }
    pub fn message(&self) -> String {
        match self {
            MuseErr::Api { message, .. } => message.clone(),
            MuseErr::NoAnswer(m) => m.clone(),
        }
    }
}

pub fn base() -> String {
    std::env::var("MUSE_API_BASE").unwrap_or_else(|_| "https://api.useapi.net/v1/muse".into()).trim_end_matches('/').to_string()
}

pub fn enc(v: &str) -> String {
    let mut out = String::new();
    for b in v.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// An error answer is { error: "…" } or a failed job record { …, error: { code, message } }.
pub fn error_of(status: i64, data: &Value) -> (i64, String) {
    match &data["error"] {
        Value::Object(e) => (
            e.get("code").and_then(|c| c.as_i64()).unwrap_or(status),
            e.get("message").and_then(|m| m.as_str()).map(String::from).unwrap_or_else(|| data.to_string()),
        ),
        Value::String(m) => (status, m.clone()),
        _ => (status, data.to_string().chars().take(500).collect()),
    }
}

enum Body<'a> {
    None,
    Json(&'a Value),
    Raw(&'a [u8], &'a str),
}

pub struct Muse {
    token: String,
    pub email: String,
    agent: ureq::Agent,
}

impl Muse {
    pub fn new(token: &str, email: &str) -> Muse {
        let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(30)).timeout(Duration::from_secs(300)).build();
        Muse { token: token.into(), email: email.into(), agent }
    }

    /// Ok((status, retry_after, json)) when an HTTP answer arrived; Err(text) on network failure.
    fn req(&self, method: &str, path: &str, body: Body) -> Result<(i64, Option<u64>, Value), String> {
        let url = format!("{}/{}", base(), path);
        let r = self
            .agent
            .request(method, &url)
            .set("Accept", "application/json")
            .set("Authorization", &format!("Bearer {}", self.token))
            .set("User-Agent", UA);
        let res = match body {
            Body::None => r.call(),
            Body::Json(v) => r.send_json(v.clone()),
            Body::Raw(b, ct) => r.set("Content-Type", ct).send_bytes(b),
        };
        let resp = match res {
            Ok(resp) => resp,
            Err(ureq::Error::Status(_, resp)) => resp,
            Err(e) => return Err(e.to_string()),
        };
        let status = resp.status() as i64;
        let retry = resp.header("retry-after").and_then(|v| v.trim().parse().ok());
        let text = resp.into_string().unwrap_or_default();
        let data = if text.is_empty() { json!({}) } else { serde_json::from_str(&text).unwrap_or_else(|_| json!({"error": text})) };
        Ok((status, retry, data))
    }

    fn post(&self, path: &str, body: Body, idempotent: bool) -> Result<Value, MuseErr> {
        let tries = 6;
        for attempt in 1..=tries {
            let b = match &body {
                Body::None => Body::None,
                Body::Json(v) => Body::Json(v),
                Body::Raw(x, c) => Body::Raw(x, c),
            };
            match self.req("POST", path, b) {
                Err(e) => {
                    if idempotent && attempt < tries {
                        sleep(Duration::from_secs(10));
                        continue;
                    }
                    return Err(MuseErr::NoAnswer(format!(
                        "POST {path}: không nhận được phản hồi ({e}). Có thể yêu cầu đã được nhận nên không gửi lại tự động."
                    )));
                }
                Ok((st, retry, data)) => {
                    if (200..300).contains(&st) {
                        return Ok(data);
                    }
                    let (_, msg) = error_of(st, &data);
                    if (st == 429 || st == 503) && attempt < tries {
                        sleep(Duration::from_secs(retry.filter(|r| *r > 0).unwrap_or(30)));
                        continue;
                    }
                    return Err(MuseErr::Api { status: st, message: msg });
                }
            }
        }
        unreachable!()
    }

    fn get(&self, path: &str) -> Result<Value, MuseErr> {
        let mut last = String::new();
        for _ in 0..8 {
            match self.req("GET", path, Body::None) {
                Err(e) => last = e,
                Ok((200, _, d)) => return Ok(d),
                Ok((st, _, d)) => {
                    let (_, msg) = error_of(st, &d);
                    if st == 429 || st >= 500 {
                        last = format!("HTTP {st}: {msg}");
                    } else {
                        return Err(MuseErr::Api { status: st, message: msg });
                    }
                }
            }
            sleep(Duration::from_secs(8));
        }
        Err(MuseErr::Api { status: 0, message: format!("GET {path}: không đọc được sau 8 lần ({last})") })
    }

    pub fn account(&self) -> Result<Value, MuseErr> {
        self.get(&format!("accounts/{}", enc(&self.email)))
    }

    pub fn upload(&self, data: &[u8], mime: &str) -> Result<String, MuseErr> {
        let d = self.post(&format!("assets?email={}", enc(&self.email)), Body::Raw(data, mime), true)?;
        Ok(d["assetId"].as_str().unwrap_or_default().to_string())
    }

    pub fn download(&self, asset_id: &str, dest: &Path) -> Result<(), MuseErr> {
        let tmp = dest.with_extension("part");
        let mut last = String::new();
        for _ in 0..4 {
            let url = format!("{}/assets/{}", base(), enc(asset_id));
            let res = self.agent.get(&url).set("Authorization", &format!("Bearer {}", self.token)).set("User-Agent", UA).call();
            match res {
                Ok(resp) => {
                    let mut buf = Vec::new();
                    match resp.into_reader().take(4 << 30).read_to_end(&mut buf) {
                        Ok(_) => {
                            if std::fs::write(&tmp, &buf).is_ok() && std::fs::rename(&tmp, dest).is_ok() {
                                return Ok(());
                            }
                            last = "không ghi được file".into();
                        }
                        Err(e) => last = e.to_string(),
                    }
                }
                Err(ureq::Error::Status(code, _)) => {
                    last = format!("HTTP {code}");
                    if ![429, 500, 502, 503, 504].contains(&code) {
                        break;
                    }
                }
                Err(e) => last = e.to_string(),
            }
            let _ = std::fs::remove_file(&tmp);
            sleep(Duration::from_secs(8));
        }
        Err(MuseErr::Api { status: 0, message: format!("Không tải được file {asset_id}: {last}") })
    }

    pub fn submit(&self, kind: &str, prompt: &str, inputs: &Value) -> Result<String, MuseErr> {
        let mut body = json!({"prompt": prompt, "email": self.email, "async": true});
        if let Value::Object(m) = inputs {
            for (k, v) in m {
                body[k] = v.clone();
            }
        }
        let d = self.post(&format!("jobs/{kind}"), Body::Json(&body), false)?;
        Ok(d["jobid"].as_str().unwrap_or_default().to_string())
    }

    pub fn job(&self, jobid: &str) -> Result<Value, MuseErr> {
        self.get(&format!("jobs/{}", enc(jobid)))
    }

    pub fn chat_start(&self, message: &str) -> Result<String, MuseErr> {
        let body = json!({"message": message, "email": self.email});
        let d = self.post("chats", Body::Json(&body), false)?;
        Ok(d["chatId"].as_str().unwrap_or_default().to_string())
    }

    /// Poll a chat until Muse finished answering. Every permission request is denied: only text is needed.
    pub fn run_chat(&self, chat_id: &str, poll: f64, max_secs: u64) -> Result<Value, MuseErr> {
        let start = Instant::now();
        let mut answered: Vec<String> = vec![];
        loop {
            sleep(Duration::from_secs_f64(poll));
            let chat = self.get(&format!("chats/{}", enc(chat_id)))?;
            let pending = chat["pendingApprovals"].as_array().cloned().unwrap_or_default();
            for ap in &pending {
                if let Some(aid) = ap["approvalId"].as_str() {
                    if !answered.iter().any(|a| a == aid) {
                        answered.push(aid.into());
                        let _ = self.post(
                            &format!("chats/{}/approvals/{}", enc(chat_id), enc(aid)),
                            Body::Json(&json!({"decision": "deny"})),
                            false,
                        );
                    }
                }
            }
            let msgs = chat["messages"].as_array().cloned().unwrap_or_default();
            let st = chat["status"].as_str().unwrap_or("");
            if ["completed", "interrupted", "failed"].contains(&st)
                && pending.is_empty()
                && msgs.last().map(|m| m["role"] == "assistant").unwrap_or(false)
            {
                return Ok(chat);
            }
            if start.elapsed().as_secs() > max_secs {
                return Err(MuseErr::Api { status: 504, message: format!("Chat {chat_id} chưa xong sau {} phút", max_secs / 60) });
            }
        }
    }
}

pub fn assistant_text(chat: &Value) -> String {
    chat["messages"]
        .as_array()
        .map(|ms| {
            ms.iter()
                .filter(|m| m["role"] == "assistant")
                .filter_map(|m| m["text"].as_str())
                .filter(|t| !t.is_empty())
                .last()
                .unwrap_or("")
                .to_string()
        })
        .unwrap_or_default()
}
