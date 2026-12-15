// Puts the emoji PNGs (`assets/emoji-png`, drawn by `node tools/emojis.mjs png`) into the binary,
// so the bot can upload a new or changed one by itself (`app_emojis.rs`).
use std::{env, fs, path::PathBuf};

fn main() {
    let dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../assets/emoji-png");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut names: Vec<String> = fs::read_dir(&dir)
        .map(|r| {
            r.filter_map(|e| e.ok()?.file_name().into_string().ok())
                .filter_map(|f| f.strip_suffix(".png").map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    let rows: String = names
        .iter()
        .map(|n| {
            let path = dir.join(format!("{n}.png")).canonicalize().unwrap();
            format!(
                "({n:?}, include_bytes!({:?})),\n",
                path.display().to_string()
            )
        })
        .collect();
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("emoji_png.rs");
    fs::write(out, format!("&[\n{rows}]")).unwrap();
}
