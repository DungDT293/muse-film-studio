//! ffmpeg: embedded in release builds (see build.rs), extracted to data/bin on first use.
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::OnceLock;

#[cfg(embedded_ffmpeg)]
static EMBEDDED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ffmpeg.bin.gz"));
#[cfg(embedded_ffmpeg)]
const EMBEDDED_LEN: u64 = {
    // MUSE_FFMPEG_LEN is set by build.rs: size of the uncompressed ffmpeg
    let b = env!("MUSE_FFMPEG_LEN").as_bytes();
    let mut n: u64 = 0;
    let mut i = 0;
    while i < b.len() {
        n = n * 10 + (b[i] - b'0') as u64;
        i += 1;
    }
    n
};
#[cfg(not(embedded_ffmpeg))]
static EMBEDDED: &[u8] = &[];
#[cfg(not(embedded_ffmpeg))]
const EMBEDDED_LEN: u64 = 0;

fn exe_name() -> &'static str {
    if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" }
}

pub fn path(data_root: &std::path::Path) -> Result<PathBuf, String> {
    if !EMBEDDED.is_empty() {
        let dir = data_root.join("bin");
        let p = dir.join(exe_name());
        let ok = std::fs::metadata(&p).map(|m| m.len() == EMBEDDED_LEN).unwrap_or(false);
        if !ok {
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let tmp = dir.join("ffmpeg.tmp");
            let mut raw = Vec::with_capacity(EMBEDDED_LEN as usize);
            std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(EMBEDDED), &mut raw)
                .map_err(|e| format!("Không giải nén được ffmpeg: {e}"))?;
            std::fs::write(&tmp, raw).map_err(|e| format!("Không giải nén được ffmpeg: {e}"))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755));
            }
            std::fs::rename(&tmp, &p).map_err(|e| e.to_string())?;
        }
        return Ok(p);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            let p = d.join(exe_name());
            if p.is_file() {
                return Ok(p);
            }
        }
    }
    let probe = Command::new(exe_name()).arg("-version").output();
    match probe {
        Ok(o) if o.status.success() => Ok(PathBuf::from(exe_name())),
        _ => Err("Không tìm thấy ffmpeg. Hãy dùng bản MuseFilmStudio.exe trong mục Releases (đã có sẵn ffmpeg), hoặc đặt ffmpeg.exe cạnh file chạy.".into()),
    }
}

pub fn run(ff: &PathBuf, args: &[String]) -> std::io::Result<Output> {
    let mut c = Command::new(ff);
    c.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c.output()
}

/// H.264 encoders to try, best first, each with its quality flags.
/// The release build ships an LGPL ffmpeg (no libx264): OpenH264 works on every PC; Media Foundation
/// and the GPU encoders are kept as fallbacks.
pub fn h264_candidates(ff: &PathBuf) -> Vec<Vec<String>> {
    static ENC: OnceLock<Vec<Vec<String>>> = OnceLock::new();
    ENC.get_or_init(|| {
        let list = run(ff, &["-hide_banner".into(), "-encoders".into()])
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default();
        let has = |n: &str| list.lines().any(|l| l.split_whitespace().nth(1) == Some(n));
        let mut c: Vec<Vec<&str>> = vec![];
        if has("libx264") {
            c.push(vec!["-c:v", "libx264", "-preset", "veryfast", "-crf", "20"]);
        }
        if has("libopenh264") {
            c.push(vec!["-c:v", "libopenh264", "-b:v", "8M", "-maxrate", "10M"]);
        }
        if has("h264_mf") {
            c.push(vec!["-c:v", "h264_mf", "-b:v", "8M"]);
        }
        for hw in ["h264_nvenc", "h264_qsv", "h264_amf"] {
            if has(hw) {
                c.push(vec!["-c:v", hw, "-b:v", "8M"]);
            }
        }
        c.push(vec!["-c:v", "mpeg4", "-q:v", "3"]);
        c.into_iter().map(|v| v.into_iter().map(String::from).collect()).collect()
    })
    .clone()
}
