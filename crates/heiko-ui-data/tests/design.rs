//! Design lint (`heiko_ui_data::design`): `heiko-ui-data` itself holds
//! no raw GPUI literals outside its token and lint definitions, and
//! `check` / `check_strict` flag forbidden literals while allowing
//! geometry expressions, comments, and allowlisted files.

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use heiko_ui_data::design::{check, check_strict};

struct TempTree(PathBuf);

impl TempTree {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "heiko-ui-data-design-test-{}-{id}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, rel: &str, contents: &str) {
        let path = self.0.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, contents).unwrap();
    }
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn ui_data_sources_hold_no_raw_design_calls_outside_theme_and_lint() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let found = check_strict(&src, &["theme.rs", "design.rs"]);
    assert!(
        found.is_empty(),
        "unexpected raw design calls in heiko-ui-data:\n{}",
        found.join("\n")
    );
}

#[test]
fn check_and_check_strict_report_raw_literals_and_skip_allowed_or_comments() {
    let tree = TempTree::new();
    tree.write(
        "allowed.rs",
        "fn token() { let _ = rgb(0x112233); let _ = rems(1.5); }\n",
    );
    tree.write(
        "nested/screen.rs",
        "// rgb(0x112233) and rems(2.0) in a comment are fine\n\
         fn clean() { el.ml(px(-size / 2.)).w(rems(width / 16.)); }\n\
         fn bad() {\n\
             el.text_size(px(14.))\n\
                 .gap(px(8.))\n\
                 .bg(rgb(0x123456))\n\
                 .border_color(gpui::white())\n\
                 .h(rems(2.25));\n\
         }\n",
    );

    let normal = check(&tree.0, &["allowed.rs"]);
    assert_eq!(normal.len(), 3, "{normal:?}");
    assert!(
        normal
            .iter()
            .any(|s| s.contains("nested/screen.rs:4: `text_size(`"))
    );
    assert!(
        normal
            .iter()
            .any(|s| s.contains("nested/screen.rs:5: `.gap(px(...)`"))
    );
    assert!(
        normal
            .iter()
            .any(|s| s.contains("nested/screen.rs:6: `rgb(0x`"))
    );

    let strict = check_strict(&tree.0, &["allowed.rs"]);
    assert_eq!(strict.len(), 5, "{strict:?}");
    assert!(
        strict
            .iter()
            .any(|s| s.contains("nested/screen.rs:7: `gpui::white()`"))
    );
    assert!(
        strict
            .iter()
            .any(|s| s.contains("nested/screen.rs:8: `rems(<number>)`"))
    );
}
