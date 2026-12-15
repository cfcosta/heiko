//! Packaging invariants from ADR 0051. The flake links and checks the
//! runtime plugin bundle, and Rust never embeds a file from `plugins/`.

use std::path::{Path, PathBuf};

/// Every file under `dir` named as `keep` likes, build output aside.
pub(crate) fn walk(
    dir: &Path,
    keep: &dyn Fn(&Path) -> bool,
    out: &mut Vec<PathBuf>,
) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            walk(&path, keep, out);
        } else if keep(&path) {
            out.push(path);
        }
    }
}

/// Where `relative` from `dir` lands, as `include_str!` reads it.
fn resolve(dir: &Path, relative: &str) -> PathBuf {
    let mut path = dir.canonicalize().unwrap();
    for part in relative.split('/') {
        match part {
            "." => {}
            ".." => {
                path.pop();
            }
            part => path.push(part),
        }
    }
    path
}

/// Nothing Cargo tracks points at `plugins/`, so editing one rebuilds no
/// crate. An embed from `crates/plugins/...` is fine; one that lands in the
/// root's `plugins/` is not.
#[test]
fn no_rust_embeds_or_watches_a_plugin() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    walk(
        &crates,
        &|path| path.extension().is_some_and(|ext| ext == "rs"),
        &mut files,
    );
    assert!(files.len() > 100, "the sources are read");
    let plugins = crates.join("../plugins").canonicalize().unwrap();
    let mut naming = Vec::new();
    for file in files {
        // This file spells what it looks for.
        if file.ends_with("tests/package.rs") {
            continue;
        }
        let name = file.display().to_string();
        let is_build = file.ends_with("build.rs");
        let text = std::fs::read_to_string(&file).unwrap();
        // A long path wraps onto its own line: an embed is read to its `)`.
        for embed in ["include_str!", "include_bytes!"] {
            for (at, _) in text.match_indices(embed) {
                let call = text[at..].split(')').next().unwrap_or("");
                let Some(literal) = call.split('"').nth(1) else {
                    continue;
                };
                let target = resolve(file.parent().unwrap(), literal);
                if target.starts_with(&plugins) {
                    naming.push(format!("{name}: {literal}"));
                }
            }
        }
        if is_build {
            for line in text.lines().filter(|line| line.contains("plugins")) {
                naming.push(format!("{name}: {line}"));
            }
        }
    }
    assert_eq!(naming, Vec::<String>::new());
}

/// No Luau package lives among the Rust: `plugins/` holds them all
/// (test fixtures under `fixtures/` are excluded).
#[test]
fn no_package_is_inside_a_crate() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut found = Vec::new();
    walk(
        &crates,
        &|path| {
            path.file_name().is_some_and(|name| name == "heiko.toml")
                && !path.components().any(|part| part.as_os_str() == "fixtures")
        },
        &mut found,
    );
    assert_eq!(found, Vec::<PathBuf>::new());
}
