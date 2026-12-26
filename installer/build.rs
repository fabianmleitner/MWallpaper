use flate2::write::DeflateEncoder;
use flate2::Compression;
use std::env;
use std::fs;
use std::io::Write;
use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let payload_src = manifest_dir
        .parent()
        .unwrap()
        .join("target")
        .join("release")
        .join("MWallpaper.exe");

    println!("cargo:rerun-if-changed={}", payload_src.display());

    let raw = fs::read(&payload_src).unwrap_or_else(|e| {
        panic!(
            "Failed to read {} (run `cargo build --release` in repo root first): {e}",
            payload_src.display()
        )
    });

    let mut encoder = DeflateEncoder::new(Vec::with_capacity(raw.len() / 2), Compression::best());
    encoder.write_all(&raw).expect("failed to compress payload");
    let compressed = encoder.finish().expect("failed to finish compression");

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    fs::write(out_dir.join("mwallpaper.deflate"), compressed)
        .expect("failed to write compressed payload");
}
