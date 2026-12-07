use std::{env, process::Command};

fn main() {
    println!("cargo::rerun-if-changed=client");
    let out_dir = env::var("OUT_DIR").expect("cargo sets OUT_DIR");
    let status = Command::new("esbuild")
        .args([
            "client/app.js",
            "client/style.css",
            "--bundle",
            "--minify",
            &format!("--outdir={out_dir}"),
        ])
        .status()
        .expect("esbuild is on PATH");
    assert!(status.success(), "esbuild failed to bundle the client");
}
