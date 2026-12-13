use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/glasswave.rc");
    println!("cargo:rerun-if-changed=assets/glasswave.ico");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR missing"));
    let obj_path = out_dir.join("glasswave_res.o");

    let windres = if PathBuf::from(r"C:\mingw64\bin\windres.exe").exists() {
        r"C:\mingw64\bin\windres.exe"
    } else {
        "windres"
    };

    let status = Command::new(windres)
        .args([
            "-I",
            "assets",
            "assets/glasswave.rc",
            "-O",
            "coff",
            "-o",
            obj_path.to_str().unwrap(),
        ])
        .status()
        .expect("windres.exe çalıştırılamadı (C:\\mingw64\\bin\\windres.exe gerekli)");

    assert!(status.success(), "windres icon kaynağı derlenemedi");
    println!("cargo:rustc-link-arg-bins={}", obj_path.display());
}
