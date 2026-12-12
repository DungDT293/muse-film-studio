// Embeds ffmpeg (gzip-compressed) into the executable when MUSE_FFMPEG points at an ffmpeg binary
// (the release workflow downloads one). Without it the app looks for ffmpeg next to the exe or on PATH.
use std::io::Write;
use std::{env, fs, path::Path};

fn main() {
    println!("cargo:rustc-check-cfg=cfg(embedded_ffmpeg)");
    println!("cargo:rerun-if-env-changed=MUSE_FFMPEG");
    println!("cargo:rerun-if-changed=ui/index.html");
    let out = Path::new(&env::var("OUT_DIR").unwrap()).join("ffmpeg.bin.gz");
    match env::var("MUSE_FFMPEG") {
        Ok(p) if Path::new(&p).is_file() => {
            println!("cargo:rerun-if-changed={p}");
            let raw = fs::read(&p).expect("read ffmpeg");
            let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
            enc.write_all(&raw).unwrap();
            fs::write(&out, enc.finish().unwrap()).unwrap();
            println!("cargo:rustc-env=MUSE_FFMPEG_LEN={}", raw.len());
            println!("cargo:rustc-cfg=embedded_ffmpeg");
        }
        _ => {
            fs::write(&out, b"").unwrap();
        }
    }
}
