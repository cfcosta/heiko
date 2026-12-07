//! Keeps a crate's look in the design language: only the files a
//! crate names may write raw design values (a font size or weight, a
//! color literal, a numeric radius or spacing). Everything else takes
//! them from the kit's `theme` and `components`, whose values come from
//! [`crate::theme`]. `heiko-ui` and every plugin's UI run [`check`] in a
//! test. The kit holds itself to [`check_strict`], which also refuses a
//! raw `rems(...)` and GPUI's own white and black; the other crates move
//! to it as they are redrawn.
//!
//! It reads source files as text, so it needs no toolkit: the kit
//! re-exports it as `heiko_ui_kit::design`.

use std::path::{Path, PathBuf};

/// What only the design files may write, and what to use instead.
const RULES: [(&str, &str); 5] = [
    ("text_size(", "a `Type` with `.typeset(...)`"),
    ("FontWeight::", "a `theme::weight` token"),
    ("rgb(0x", "a `Theme` color"),
    ("rgba(0x", "a `Theme` color"),
    ("hsla(", "a `Theme` color"),
];

/// What [`check_strict`] refuses on top of [`RULES`].
const STRICT: [(&str, &str); 2] = [
    ("gpui::white()", "a `Theme` color"),
    ("gpui::black()", "a `Theme` color"),
];

/// Style methods that must take a token, not a number in `px(...)`.
const SPACED: [&str; 17] = [
    ".gap(",
    ".p(",
    ".px(",
    ".py(",
    ".pt(",
    ".pb(",
    ".pl(",
    ".pr(",
    ".m(",
    ".mt(",
    ".mb(",
    ".ml(",
    ".mr(",
    ".rounded(",
    ".rounded_t(",
    ".rounded_b(",
    ".rounded_l(",
];

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// Every raw design value under `src` outside the `allowed` files
/// (paths relative to `src`, with `/`), as `file:line: what; use what`.
pub fn check(src: &Path, allowed: &[&str]) -> Vec<String> {
    scan(src, allowed, false)
}

/// [`check`], and also every raw `rems(<number>)` and every
/// `gpui::white()` or `gpui::black()`: a size is a `theme::size` or
/// `sp(...)` token, and a color is the theme's.
pub fn check_strict(src: &Path, allowed: &[&str]) -> Vec<String> {
    scan(src, allowed, true)
}

/// Whether `code` holds `rems(` followed by a number, as a call of its
/// own and not the end of a longer name.
fn raw_rems(code: &str) -> bool {
    code.match_indices("rems(").any(|(at, _)| {
        let named = code[..at]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_');
        let rest = code[at + 5..].trim_start().trim_start_matches('-');
        !named && rest.starts_with(|c: char| c.is_ascii_digit() || c == '.')
    })
}

fn scan(src: &Path, allowed: &[&str], strict: bool) -> Vec<String> {
    let mut files = Vec::new();
    sources(src, &mut files);
    let mut found = Vec::new();
    for file in files {
        let name = file
            .strip_prefix(src)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if allowed.contains(&name.as_str()) {
            continue;
        }
        let text = std::fs::read_to_string(&file).unwrap();
        for (n, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            let strict_rules: &[(&str, &str)] =
                if strict { &STRICT } else { &[] };
            for (pattern, instead) in RULES.iter().chain(strict_rules) {
                if code.contains(pattern) {
                    found.push(format!(
                        "{name}:{}: `{pattern}`; use {instead}",
                        n + 1
                    ));
                }
            }
            if strict && raw_rems(code) {
                found.push(format!(
                    "{name}:{}: `rems(<number>)`; use a `theme::size` token or `sp(...)`",
                    n + 1
                ));
            }
            for method in SPACED {
                let Some(at) = code.find(&format!("{method}px(")) else {
                    continue;
                };
                // A number, or a choice between numbers, is a raw value;
                // an expression (`-size / 2.`) is geometry.
                let rest = &code[at + method.len() + 3..];
                let number = rest.trim_start_matches('-');
                let raw = number.starts_with(|c: char| c.is_ascii_digit())
                    || rest.starts_with("if ");
                if raw {
                    found.push(format!(
                        "{name}:{}: `{method}px(...)`; use `sp(...)` or a `radius` token",
                        n + 1
                    ));
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::raw_rems;

    #[test]
    fn a_raw_rems_is_a_number_and_not_an_expression() {
        assert!(raw_rems(".w(rems(1.5))"));
        assert!(raw_rems("rems( -0.5)"));
        assert!(raw_rems("gpui::rems(.5)"));
        assert!(!raw_rems(".w(rems(size / 16.))"));
        assert!(!raw_rems(".w(rems((size) / 16.))"));
        assert!(!raw_rems("to_rems(2.)"));
        assert!(!raw_rems("let rems = 4;"));
    }
}
