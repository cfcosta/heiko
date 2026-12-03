//! heiko-ui-remote takes its look from `heiko-ui-kit`. Only `ui/components.rs`,
//! which holds the components that know heiko's own types, may write raw
//! design values (`heiko_ui_kit::design::check`). The shell of ADR 0075
//! is held to `check_strict`: no raw `rems(...)` and no color of GPUI's
//! own either. The other screens move to it as they are redrawn.

use std::path::Path;

/// The files of the shell: the sidebar and the phone's bars, the
/// layout, the chat, the composer, the run's panel and the end cards.
const STRICT: [&str; 16] = [
    "ui/chrome.rs",
    "ui/crew.rs",
    "ui/ending.rs",
    "ui/inspector.rs",
    "ui/landing.rs",
    "ui/mod.rs",
    "ui/push.rs",
    "ui/queue.rs",
    "ui/screens/inbox.rs",
    "ui/screens/issue.rs",
    "ui/screens/issues.rs",
    "ui/stopped.rs",
    "ui/stretch.rs",
    "ui/transcript.rs",
    "workspace/composer.rs",
    "workspace/layout.rs",
];

#[test]
fn only_the_design_files_hold_design_values() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let found = heiko_ui_kit::design::check(&src, &["ui/components.rs"]);
    assert!(
        found.is_empty(),
        "design values outside the design files:\n{}",
        found.join("\n")
    );
}

#[test]
fn the_shell_holds_no_raw_size_or_color() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for file in STRICT {
        assert!(src.join(file).is_file(), "{file} is a file of the shell");
    }
    let found: Vec<String> = heiko_ui_kit::design::check_strict(&src, &[])
        .into_iter()
        .filter(|found| {
            STRICT
                .iter()
                .any(|file| found.starts_with(&format!("{file}:")))
        })
        .collect();
    assert!(
        found.is_empty(),
        "raw design values in the shell:\n{}",
        found.join("\n")
    );
}
