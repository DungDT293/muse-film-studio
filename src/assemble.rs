//! Join the chosen take of every shot into one MP4 with ffmpeg, with optional background music.
use regex::Regex;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::OnceLock;

use crate::ffmpeg;
use crate::store::{lock, s};

fn progress(pid: &str, status: &str, msg: &str, file: Option<&str>, error: Option<&str>) {
    let mut st = lock();
    if let Some(p) = st.projects.get_mut(pid) {
        let e = &mut p["export"];
        e["status"] = json!(status);
        e["progress"] = json!(msg);
        if let Some(f) = file {
            e["file"] = json!(f);
        }
        e["error"] = json!(error);
    }
    st.save(pid);
}

fn probe(ff: &PathBuf, path: &PathBuf) -> (f64, bool) {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"Duration: (\d+):(\d+):([\d.]+)").unwrap());
    let out = ffmpeg::run(ff, &["-hide_banner".into(), "-i".into(), path.to_string_lossy().to_string()])
        .map(|o| String::from_utf8_lossy(&o.stderr).to_string())
        .unwrap_or_default();
    let dur = re
        .captures(&out)
        .map(|c| c[1].parse::<f64>().unwrap_or(0.0) * 3600.0 + c[2].parse::<f64>().unwrap_or(0.0) * 60.0 + c[3].parse::<f64>().unwrap_or(0.0))
        .unwrap_or(0.0);
    (dur, out.contains("Audio:"))
}

fn ff_ok(ff: &PathBuf, args: Vec<String>) -> Result<(), String> {
    let o = ffmpeg::run(ff, &args).map_err(|e| format!("Không chạy được ffmpeg: {e}"))?;
    if o.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&o.stderr);
        let tail: String = err.chars().rev().take(800).collect::<Vec<_>>().into_iter().rev().collect();
        Err(format!("ffmpeg lỗi: {tail}"))
    }
}

fn export(pid: String, aspect: String) {
    if let Err(e) = export_inner(&pid, &aspect) {
        progress(&pid, "error", "", None, Some(&e));
        lock().log(&pid, &format!("Ghép phim lỗi: {e}"));
    }
}

fn export_inner(pid: &str, aspect: &str) -> Result<(), String> {
    let root = lock().root.clone();
    let ff = ffmpeg::path(&root)?;
    let (items, music, vol) = {
        let st = lock();
        let p = st.projects.get(pid).ok_or("Không tìm thấy dự án")?;
        let mut items = vec![];
        for sh in p["shots"].as_array().into_iter().flatten() {
            if sh["skip"].as_bool().unwrap_or(false) {
                continue;
            }
            let Some(i) = sh["video"]["selected"].as_u64() else { continue };
            let take = &sh["video"]["takes"][i as usize];
            if let Some(f) = take["file"].as_str() {
                items.push((s(sh, "id"), f.to_string(), sh["trim_start"].as_f64().unwrap_or(0.0), sh["trim_end"].as_f64().unwrap_or(0.0)));
            }
        }
        let music = p["export"]["music"].as_str().map(String::from);
        (items, music, p["export"]["music_volume"].as_f64().unwrap_or(0.15))
    };
    if items.is_empty() {
        return Err("Chưa có clip nào để ghép.".into());
    }
    let (w, h) = if aspect == "16:9" { (1280, 720) } else { (720, 1280) };
    let candidates = ffmpeg::h264_candidates(&ff);
    let mut enc_idx = 0usize;
    let mut parts: Vec<PathBuf> = vec![];
    for (i, (sid, rel, t0, t1)) in items.iter().enumerate() {
        progress(pid, "running", &format!("Chuẩn hóa clip {}/{} ({sid})", i + 1, items.len()), None, None);
        let src = lock().path(pid, rel);
        let size = std::fs::metadata(&src).map(|m| m.len()).unwrap_or(0);
        let key = format!("{:x}", md5::compute(format!("{rel}|{t0}|{t1}|{w}x{h}|{size}")));
        let out = lock().path(pid, &format!("export/norm/{:04}-{sid}-{}.mp4", i, &key[..12]));
        if !out.exists() {
            let (dur, has_audio) = probe(&ff, &src);
            let end = if *t1 > 0.0 && dur > 0.0 { Some(dur - t1) } else { None };
            let tmp = out.with_extension("tmp.mp4");
            let make = |venc: &[String]| -> Vec<String> {
                let mut a: Vec<String> = vec!["-y".into(), "-hide_banner".into(), "-loglevel".into(), "error".into(), "-i".into(), src.to_string_lossy().into()];
                if !has_audio {
                    a.extend(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo"].map(String::from));
                }
                if *t0 > 0.0 {
                    a.extend(["-ss".into(), format!("{t0:.2}")]);
                }
                if let Some(e) = end {
                    a.extend(["-to".into(), format!("{e:.2}")]);
                }
                let vf = format!("scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps=30,format=yuv420p");
                a.extend(["-map".into(), "0:v:0".into(), "-map".into(), if has_audio { "0:a:0".into() } else { "1:a:0".into() }, "-vf".into(), vf]);
                a.extend(venc.iter().cloned());
                a.extend(["-c:a", "aac", "-b:a", "160k", "-ar", "48000", "-ac", "2", "-shortest"].map(String::from));
                a.push(tmp.to_string_lossy().into());
                a
            };
            // Try the encoders in order; once one works, keep using it for the next clips.
            let mut last_err = String::new();
            loop {
                let Some(enc) = candidates.get(enc_idx) else {
                    return Err(format!("Không bộ mã hóa video nào chạy được. Lỗi cuối: {last_err}"));
                };
                match ff_ok(&ff, make(enc)) {
                    Ok(()) => break,
                    Err(e) => {
                        last_err = e;
                        enc_idx += 1;
                    }
                }
            }
            std::fs::rename(&tmp, &out).map_err(|e| e.to_string())?;
        }
        parts.push(out);
    }

    progress(pid, "running", "Nối các clip", None, None);
    let list = lock().path(pid, "export/list.txt");
    let body: String = parts
        .iter()
        .map(|p| format!("file '{}'\n", p.to_string_lossy().replace('\\', "/").replace('\'', "'\\''")))
        .collect();
    std::fs::write(&list, body).map_err(|e| e.to_string())?;
    let joined = lock().path(pid, "export/joined.mp4");
    ff_ok(&ff, vec!["-y", "-hide_banner", "-loglevel", "error", "-f", "concat", "-safe", "0", "-i"].into_iter().map(String::from)
        .chain([list.to_string_lossy().to_string(), "-c".into(), "copy".into(), "-movflags".into(), "+faststart".into(), joined.to_string_lossy().to_string()])
        .collect())?;

    let final_rel = "export/final.mp4";
    let fin = lock().path(pid, final_rel);
    let music_path = music.map(|m| lock().path(pid, &m)).filter(|p| p.is_file());
    if let Some(mp) = music_path {
        progress(pid, "running", "Trộn nhạc nền", None, None);
        ff_ok(&ff, vec![
            "-y".into(), "-hide_banner".into(), "-loglevel".into(), "error".into(), "-i".into(), joined.to_string_lossy().into(),
            "-stream_loop".into(), "-1".into(), "-i".into(), mp.to_string_lossy().into(), "-filter_complex".into(),
            format!("[1:a]volume={vol:.2}[m];[0:a][m]amix=inputs=2:duration=first:dropout_transition=0:normalize=0[a]"),
            "-map".into(), "0:v".into(), "-map".into(), "[a]".into(), "-c:v".into(), "copy".into(), "-c:a".into(), "aac".into(),
            "-b:a".into(), "192k".into(), "-movflags".into(), "+faststart".into(), fin.to_string_lossy().into(),
        ])?;
    } else {
        std::fs::copy(&joined, &fin).map_err(|e| e.to_string())?;
    }
    let (dur, _) = probe(&ff, &fin);
    let msg = format!("Xong: {} clip, {} phút {} giây", parts.len(), (dur / 60.0) as u64, (dur % 60.0) as u64);
    progress(pid, "done", &msg, Some(final_rel), None);
    lock().log(pid, &format!("Đã ghép phim: {} clip.", parts.len()));
    Ok(())
}

pub fn start_export(pid: &str) -> bool {
    let aspect = {
        let mut st = lock();
        let aspect = s(&st.settings, "aspect");
        let Some(p) = st.projects.get_mut(pid) else { return false };
        if p["export"]["status"] == "running" {
            return false;
        }
        p["export"]["status"] = json!("running");
        p["export"]["progress"] = json!("Bắt đầu");
        p["export"]["error"] = Value::Null;
        st.save(pid);
        if aspect.is_empty() { "16:9".to_string() } else { aspect }
    };
    let pid = pid.to_string();
    std::thread::spawn(move || export(pid, aspect));
    true
}
