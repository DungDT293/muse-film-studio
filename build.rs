// Embeds ffmpeg into the executable when MUSE_FFMPEG points at an ffmpeg binary
// (the release workflow downloads one). Without it the app looks for ffmpeg next to the exe or on PATH.
use std::{env, fs, path::Path};

fn main() {
    println!("cargo:rustc-check-cfg=cfg(embedded_ffmpeg)");
    println!("cargo:rerun-if-env-changed=MUSE_FFMPEG");
    println!("cargo:rerun-if-changed=ui/index.html");
    let out = Path::new(&env::var("OUT_DIR").unwrap()).join("ffmpeg.bin");
    match env::var("MUSE_FFMPEG") {
        Ok(p) if Path::new(&p).is_file() => {
            println!("cargo:rerun-if-changed={p}");
            fs::copy(&p, &out).expect("copy ffmpeg");
            println!("cargo:rustc-cfg=embedded_ffmpeg");
        }
        _ => {
            fs::write(&out, b"").unwrap();
        }
    }
}
