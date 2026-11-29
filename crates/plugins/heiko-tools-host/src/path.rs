//! Resolving the paths models give (`docs/reference/tools.md`, "read"),
//! ported from pi's `path-utils.ts` and `normalizePath`.
//!
//! - Unicode space variants become plain spaces.
//! - A leading `@` is stripped (models copy `@file` mentions).
//! - `~` and a leading `~/` expand to the home directory; any other
//!   leading `~` is literal, so `~draft.md` is a file of that name.
//! - A `file://` URL becomes its path.
//! - A relative path resolves against the tool's root.
//!
//! For reading, a path that does not exist is retried as macOS writes
//! screenshot names: a narrow no-break space before `AM`/`PM` (either
//! case), NFD normalization, curly apostrophes, and NFD with curly
//! apostrophes.

use std::path::{Component, Path, PathBuf};

use unicode_normalization::UnicodeNormalization;

/// Where a tool's paths resolve: its root directory, and the home
/// directory `~` stands for. When `confined`, paths may never escape
/// `dir` (including via `~`, `..`, absolute paths, or symlinks).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    dir: PathBuf,
    home: Option<PathBuf>,
    confined: bool,
}

const NARROW_NO_BREAK_SPACE: char = '\u{202F}';

fn is_unicode_space(c: char) -> bool {
    matches!(
        c,
        '\u{00A0}' | '\u{2000}'
            ..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}'
    )
}

impl Root {
    /// A root at `dir`, with `~` meaning `$HOME`.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            home: std::env::var_os("HOME").map(PathBuf::from),
            confined: false,
        }
    }

    /// A root confined strictly to `dir`: `~` does not expand and no path
    /// (lexical or via symlink) may resolve outside `dir`.
    pub fn confined(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            home: None,
            confined: true,
        }
    }

    /// Replaces the home directory `~` expands to. Ignored when confined.
    pub fn with_home(mut self, home: impl Into<PathBuf>) -> Self {
        if !self.confined {
            self.home = Some(home.into());
        }
        self
    }

    pub fn is_confined(&self) -> bool {
        self.confined
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The canonical root directory when it exists on disk, otherwise its
    /// lexically normalized path.
    fn canonical_root(&self) -> PathBuf {
        std::fs::canonicalize(&self.dir).unwrap_or_else(|_| normalize(&self.dir))
    }

    async fn canonical_root_async(&self) -> PathBuf {
        tokio::fs::canonicalize(&self.dir)
            .await
            .unwrap_or_else(|_| normalize(&self.dir))
    }

    /// Whether `path` lies inside this root (checking symlinks on the
    /// deepest existing ancestor). Always `true` when unconfined.
    pub fn contains(&self, path: &Path) -> bool {
        if !self.confined {
            return true;
        }
        self.check_confined(path).is_ok()
    }

    /// Verifies that `candidate` stays within `self.dir`, canonicalizing
    /// its deepest existing ancestor so symlinks cannot escape.
    fn check_confined(&self, candidate: &Path) -> Result<PathBuf, ()> {
        let canon_root = self.canonical_root();
        let lexical_root = normalize(&self.dir);
        let lexical = normalize(candidate);
        if !lexical.starts_with(&lexical_root)
            && !lexical.starts_with(&canon_root)
        {
            return Err(());
        }
        let mut probe = lexical.as_path();
        let mut tail = Vec::new();
        loop {
            match std::fs::canonicalize(probe) {
                Ok(canon) => {
                    if !canon.starts_with(&canon_root) {
                        return Err(());
                    }
                    let mut out = canon;
                    for part in tail.into_iter().rev() {
                        out.push(part);
                    }
                    return Ok(out);
                }
                Err(_) => {
                    let Some(name) = probe.file_name() else {
                        return Err(());
                    };
                    tail.push(name.to_os_string());
                    let Some(parent) = probe.parent() else {
                        return Err(());
                    };
                    probe = parent;
                }
            }
        }
    }

    /// The absolute, lexically normalized path `input` names, rejecting
    /// any escape outside `self.dir` when confined.
    pub fn resolve_checked(&self, input: &str) -> Result<PathBuf, String> {
        if !self.confined {
            return Ok(self.resolve(input));
        }
        let cleaned = clean_input(input);
        if cleaned == "~" || cleaned.starts_with("~/") {
            return Err(format!("path is outside the workspace: {input}"));
        }
        let candidate = self.resolve(input);
        self.check_confined(&candidate)
            .map_err(|()| format!("path is outside the workspace: {input}"))
    }

    /// Async counterpart to [`Self::resolve_checked`], canonicalizing
    /// through tokio's files without blocking a Tokio worker.
    pub async fn resolve_checked_async(
        &self,
        input: &str,
    ) -> Result<PathBuf, String> {
        if !self.confined {
            return Ok(self.resolve(input));
        }
        let cleaned = clean_input(input);
        if cleaned == "~" || cleaned.starts_with("~/") {
            return Err(format!("path is outside the workspace: {input}"));
        }
        let candidate = self.resolve(input);
        self.check_confined_async(&candidate)
            .await
            .map_err(|()| format!("path is outside the workspace: {input}"))
    }

    async fn check_confined_async(
        &self,
        candidate: &Path,
    ) -> Result<PathBuf, ()> {
        let canon_root = self.canonical_root_async().await;
        let lexical_root = normalize(&self.dir);
        let lexical = normalize(candidate);
        if !lexical.starts_with(&lexical_root)
            && !lexical.starts_with(&canon_root)
        {
            return Err(());
        }
        let mut probe = lexical.as_path();
        let mut tail = Vec::new();
        loop {
            match tokio::fs::canonicalize(probe).await {
                Ok(canon) => {
                    if !canon.starts_with(&canon_root) {
                        return Err(());
                    }
                    let mut out = canon;
                    for part in tail.into_iter().rev() {
                        out.push(part);
                    }
                    return Ok(out);
                }
                Err(_) => {
                    let Some(name) = probe.file_name() else {
                        return Err(());
                    };
                    tail.push(name.to_os_string());
                    let Some(parent) = probe.parent() else {
                        return Err(());
                    };
                    probe = parent;
                }
            }
        }
    }

    /// [`Self::resolve_read`], rejecting any escape outside `self.dir`
    /// when confined.
    pub fn resolve_read_checked(&self, input: &str) -> Result<PathBuf, String> {
        if !self.confined {
            return Ok(self.resolve_read(input));
        }
        let resolved = self.resolve_checked(input)?;
        if resolved.exists() {
            return Ok(resolved);
        }
        let text = resolved.to_string_lossy().into_owned();
        let nfd: String = text.nfd().collect();
        let candidates = [
            am_pm_variant(&text),
            nfd.clone(),
            curly_variant(&text),
            curly_variant(&nfd),
        ];
        Ok(candidates
            .into_iter()
            .filter(|candidate| *candidate != text)
            .map(PathBuf::from)
            .find_map(|candidate| {
                let checked = self.check_confined(&candidate).ok()?;
                checked.exists().then_some(checked)
            })
            .unwrap_or(resolved))
    }

    /// The absolute, lexically normalized path `input` names.
    pub fn resolve(&self, input: &str) -> PathBuf {
        let path = clean_input(input);
        let expanded = match (&self.home, path.as_str()) {
            (Some(home), "~") => home.clone(),
            (Some(home), p) if p.starts_with("~/") => home.join(&p[2..]),
            (_, p) => match p.strip_prefix("file://") {
                Some(local) => PathBuf::from(local),
                None => PathBuf::from(p),
            },
        };
        normalize(&self.dir.join(expanded))
    }

    /// [`Self::resolve`], then, if nothing exists there, the macOS
    /// screenshot variants in pi's order; the first that exists wins,
    /// and the resolved path is kept when none does.
    pub fn resolve_read(&self, input: &str) -> PathBuf {
        let resolved = self.resolve(input);
        if resolved.exists() {
            return resolved;
        }
        let text = resolved.to_string_lossy().into_owned();
        let nfd: String = text.nfd().collect();
        let candidates = [
            am_pm_variant(&text),
            nfd.clone(),
            curly_variant(&text),
            curly_variant(&nfd),
        ];
        candidates
            .into_iter()
            .filter(|candidate| *candidate != text)
            .map(PathBuf::from)
            .find(|candidate| candidate.exists())
            .unwrap_or(resolved)
    }
}

/// Normalizes unicode space variants and strips a leading `@` mention.
fn clean_input(input: &str) -> String {
    let mut path: String = input
        .chars()
        .map(|c| if is_unicode_space(c) { ' ' } else { c })
        .collect();
    if let Some(rest) = path.strip_prefix('@') {
        path = rest.to_owned();
    }
    path
}

/// `" AM."`/`" pm."` and the like, with a narrow no-break space instead
/// of the space, as macOS names screenshots.
fn am_pm_variant(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut rest = path;
    while let Some(index) = rest.find(' ') {
        out.push_str(&rest[..index]);
        let after = &rest[index + 1..];
        let marker = after.get(..3).filter(|m| {
            let m = m.to_ascii_lowercase();
            m == "am." || m == "pm."
        });
        out.push(if marker.is_some() {
            NARROW_NO_BREAK_SPACE
        } else {
            ' '
        });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Straight apostrophes as the right single quotation mark macOS uses.
fn curly_variant(path: &str) -> String {
    path.replace('\'', "\u{2019}")
}

/// Removes `.` and resolves `..` without touching the filesystem.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}
