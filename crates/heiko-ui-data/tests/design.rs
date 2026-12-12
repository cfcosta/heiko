//! Current palette checks for the shared data crate.

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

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

const CONSTRUCTORS: &[&str] = &["Color::rgb", "Color::rgba"];

fn raw_colors(line: &str) -> impl Iterator<Item = &'static str> {
    let code = line.split_once("//").map_or(line, |(code, _)| code);
    CONSTRUCTORS.iter().copied().filter(move |constructor| {
        code.match_indices(constructor).any(|(index, name)| {
            let tail = code[index + name.len()..].trim_start();
            tail.strip_prefix('(')
                .map(str::trim_start)
                .is_some_and(|arg| arg.starts_with("0x"))
        })
    })
}

#[derive(Default)]
struct Scan {
    files: usize,
    violations: Vec<(String, usize, &'static str)>,
}

fn scan(root: &Path, allowed: &[&str]) -> Scan {
    fn visit(root: &Path, dir: &Path, allowed: &[&str], scan: &mut Scan) {
        for item in std::fs::read_dir(dir).unwrap() {
            let item = item.unwrap();
            let path = item.path();
            if item.file_type().unwrap().is_dir() {
                visit(root, &path, allowed, scan);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                scan.files += 1;
                let name = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                if !allowed.contains(&name.as_str()) {
                    for (index, line) in std::fs::read_to_string(path)
                        .unwrap()
                        .lines()
                        .enumerate()
                    {
                        scan.violations.extend(
                            raw_colors(line)
                                .map(|rule| (name.clone(), index + 1, rule)),
                        );
                    }
                }
            }
        }
    }
    let mut scan = Scan::default();
    visit(root, root, allowed, &mut scan);
    scan.violations.sort_unstable();
    scan
}

#[test]
fn current_design_rules_find_real_palette_constructors_and_keep_tokens_in_theme()
 {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let guarded = scan(&src, &["theme.rs"]);
    assert!(guarded.files > 1, "expected the actual data sources");
    assert!(guarded.violations.is_empty(), "{:?}", guarded.violations);
    let raw = scan(&src, &[]);
    assert!(
        raw.violations
            .iter()
            .any(|(path, _, rule)| path == "theme.rs" && *rule == "Color::rgb")
    );
}

#[test]
fn current_design_rules_report_both_color_calls_and_allow_definitions_and_comments()
 {
    let tree = TempTree::new();
    tree.write(
        "theme.rs",
        "let rgb = Color::rgb(0x112233); let rgba = Color::rgba(0x112233ff);",
    );
    tree.write("nested/panel.rs", "let color = theme.accent; // Color::rgb(0x444444)\n// Color::rgba(0x112233ff)\nlet geometry = Color::rgb(dynamic);\n");
    let clean = scan(&tree.0, &["theme.rs"]);
    assert_eq!(clean.files, 2);
    assert!(clean.violations.is_empty(), "{:?}", clean.violations);
    for rgb in [0u32, 1, 0x00ffff, 0xffffff] {
        tree.write("nested/panel.rs", &format!("let rgb = Color::rgb ({rgb:#x});\nlet rgba = Color::rgba( {:#x});\n", (rgb << 8) | 0xff));
        assert_eq!(
            scan(&tree.0, &["theme.rs"]).violations,
            [
                ("nested/panel.rs".into(), 1, "Color::rgb"),
                ("nested/panel.rs".into(), 2, "Color::rgba"),
            ],
        );
    }
}
