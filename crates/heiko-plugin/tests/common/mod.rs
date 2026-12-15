#![allow(dead_code)]

use std::{
    path::{Path, PathBuf},
    process::Output,
};

pub const HEIKO_PLUGIN: &str = env!("CARGO_BIN_EXE_heiko-plugin");

pub fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("canonical workspace root")
}

pub fn plugins_dir() -> PathBuf {
    workspace_root().join("plugins")
}

pub fn combined_output(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}
