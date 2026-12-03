//! Embeds the brand marks in `assets/brand/` when they are present.
//!
//! `assets/brand/chatgpt-mark.svg`, `assets/brand/google-mark.svg`, and
//! `assets/brand/github-mark.svg` are embedded into `brand.rs` for onboarding
//! tiles; if any file is absent, `Brand::svg` is `None` and a fallback icon
//! stands in.

use std::{env, fs, path::Path};

const MARKS: [(&str, &str); 3] = [
    ("CHATGPT_MARK", "chatgpt-mark.svg"),
    ("GOOGLE_MARK", "google-mark.svg"),
    ("GITHUB_MARK", "github-mark.svg"),
];

fn main() {
    let assets =
        Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("assets");
    let dir = assets.join("brand");
    // Watched where it always is: Cargo runs a script again on every
    // build while a path it watches is missing, as the marks usually
    // are, and so rebuilt every crate above this one each time. Cargo
    // scans a watched directory, so marks dropped in still count.
    println!("cargo:rerun-if-changed={}", assets.display());
    let mut out = String::new();
    for (name, file) in MARKS {
        let path = dir.join(file);
        let value = if path.is_file() {
            format!("Some(include_bytes!({:?}))", path.display().to_string())
        } else {
            "None".to_owned()
        };
        out.push_str(&format!("pub const {name}: Option<&[u8]> = {value};\n"));
    }
    let target = Path::new(&env::var("OUT_DIR").unwrap()).join("brand.rs");
    fs::write(target, out).unwrap();
}
