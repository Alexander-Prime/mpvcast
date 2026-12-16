use std::{env, process::Command};

fn main() {
    println!("cargo::rerun-if-changed=client");
    let out_dir = env::var("OUT_DIR").expect("cargo sets OUT_DIR");
    let status = Command::new("esbuild")
        .args([
            "client/app.jsx",
            "--bundle",
            "--minify",
            "--jsx=automatic",
            "--jsx-import-source=preact",
            "--alias:preact=./client/vendor/preact",
            &format!("--outdir={out_dir}"),
        ])
        .status()
        .expect("esbuild is on PATH");
    assert!(status.success(), "esbuild failed to bundle the client");
}
