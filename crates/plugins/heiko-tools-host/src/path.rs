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
//! A run of a project with several repositories has them in its root
//! ([`Root::with_repos`]). Its home's files stay at plain paths. A path
//! that starts with `@<repository>/`, or is `@<repository>`, where
//! `<repository>` names another repository of the project, is that
//! repository's, relative to the run's workspace there. Any other
//! leading `@` is a mention, as above. A path into a repository the run
//! was not allowed into is refused, however it is written.
//!
//! For reading, a path that does not exist is retried as macOS writes
//! screenshot names: a narrow no-break space before `AM`/`PM` (either
//! case), NFD normalization, curly apostrophes, and NFD with curly
//! apostrophes.

use std::path::{Component, Path, PathBuf};

use heiko_ui_plugin::{ENTER_REPOSITORY, Place, RunRepos};
use unicode_normalization::UnicodeNormalization;

/// Where a tool's paths resolve: its root directory, and the home
/// directory `~` stands for. When `confined`, paths may never escape
/// `dir` (including via `~`, `..`, absolute paths, or symlinks). With
/// `repos`, `@<repository>/` names another repository of the run's
/// project, and one the run was not allowed into is refused.
#[derive(Debug, Clone)]
pub struct Root {
    dir: PathBuf,
    home: Option<PathBuf>,
    confined: bool,
    repos: Option<RunRepos>,
}

/// Two roots are equal when their repositories are too, as they are
/// now: which the run works in may change later.
impl PartialEq for Root {
    fn eq(&self, other: &Self) -> bool {
        let repos = |root: &Self| root.repos.as_ref().map(RunRepos::all);
        self.dir == other.dir
            && self.home == other.home
            && self.confined == other.confined
            && repos(self) == repos(other)
    }
}

impl Eq for Root {}

const NARROW_NO_BREAK_SPACE: char = '\u{202F}';

/// Maximum symlink hops followed when verifying dangling symlinks.
const MAX_SYMLINK_HOPS: usize = 16;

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
            repos: None,
        }
    }

    /// A root confined strictly to `dir`: `~` does not expand and no path
    /// (lexical or via symlink) may resolve outside `dir`.
    pub fn confined(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            home: None,
            confined: true,
            repos: None,
        }
    }

    /// Replaces the home directory `~` expands to. Ignored when confined.
    pub fn with_home(mut self, home: impl Into<PathBuf>) -> Self {
        if !self.confined {
            self.home = Some(home.into());
        }
        self
    }

    /// The repositories of the run's project, which `@<repository>/`
    /// paths name and which bound where its paths may lie. Ignored when
    /// confined: an agent's sandbox has one repository.
    pub fn with_repos(mut self, repos: RunRepos) -> Self {
        if !self.confined {
            self.repos = Some(repos);
        }
        self
    }

    /// The repository the run was not allowed into that holds `path`,
    /// if one does. `None` with no repositories given.
    pub fn refused_at(&self, path: &Path) -> Option<String> {
        self.repos.as_ref()?.refused_at(path)
    }

    /// [`Self::resolve`] among the run's repositories: another
    /// repository's files by `@<repository>/`, and no path, however it
    /// is written, into one the run was not allowed into.
    fn resolve_among(
        &self,
        repos: &RunRepos,
        input: &str,
    ) -> Result<PathBuf, String> {
        let resolved = match repos.place(&clean_spaces(input)) {
            Place::Refused(name) => return Err(refused(&name, input)),
            // `..` may lead out of it again: checked below.
            Place::In(_, path) => normalize(&path),
            Place::Home => self.resolve(input),
        };
        match repos.refused_at(&resolved) {
            Some(name) => Err(refused(&name, input)),
            None => Ok(resolved),
        }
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
        std::fs::canonicalize(&self.dir)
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
    /// its deepest existing ancestor and resolving any dangling symlinks
    /// so symlinks cannot escape.
    fn check_confined(&self, candidate: &Path) -> Result<PathBuf, ()> {
        let canon_root = self.canonical_root();
        let lexical_root = normalize(&self.dir);
        self.check_confined_inner(candidate, &canon_root, &lexical_root, 0)
    }

    fn check_confined_inner(
        &self,
        candidate: &Path,
        canon_root: &Path,
        lexical_root: &Path,
        depth: usize,
    ) -> Result<PathBuf, ()> {
        if depth > MAX_SYMLINK_HOPS {
            return Err(());
        }
        let lexical = normalize(candidate);
        if !lexical.starts_with(lexical_root)
            && !lexical.starts_with(canon_root)
        {
            return Err(());
        }
        let mut probe = lexical.as_path();
        let mut tail = Vec::new();
        loop {
            match std::fs::canonicalize(probe) {
                Ok(canon) => {
                    if !canon.starts_with(canon_root) {
                        return Err(());
                    }
                    let mut out = canon;
                    for part in tail.into_iter().rev() {
                        out.push(part);
                    }
                    return Ok(out);
                }
                Err(_) => {
                    // If `probe` is a dangling symlink (exists as a symlink
                    // whose target does not exist), resolve its target
                    // against the canonical parent directory and re-verify
                    // confinement instead of treating it as a plain
                    // non-existent child.
                    if let Ok(meta) = std::fs::symlink_metadata(probe)
                        && meta.file_type().is_symlink()
                    {
                        let parent = probe.parent().ok_or(())?;
                        let canon_parent =
                            std::fs::canonicalize(parent).map_err(|_| ())?;
                        if !canon_parent.starts_with(canon_root) {
                            return Err(());
                        }
                        let target =
                            std::fs::read_link(probe).map_err(|_| ())?;
                        let mut next = if target.is_absolute() {
                            target
                        } else {
                            canon_parent.join(target)
                        };
                        for part in tail.into_iter().rev() {
                            next.push(part);
                        }
                        return self.check_confined_inner(
                            &next,
                            canon_root,
                            lexical_root,
                            depth + 1,
                        );
                    }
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
            return match &self.repos {
                Some(repos) => self.resolve_among(repos, input),
                None => Ok(self.resolve(input)),
            };
        }
        let cleaned = clean_input(input);
        if cleaned == "~" || cleaned.starts_with("~/") {
            return Err(format!("path is outside the workspace: {input}"));
        }
        let candidate = self.resolve(input);
        self.check_confined(&candidate)
            .map_err(|()| format!("path is outside the workspace: {input}"))
    }

    /// Async counterpart to [`Self::resolve_checked`], offloading symlink
    /// canonicalization to `spawn_blocking` so it never blocks a Tokio worker.
    pub async fn resolve_checked_async(
        &self,
        input: &str,
    ) -> Result<PathBuf, String> {
        if !self.confined {
            // No file is touched: nothing to offload.
            return self.resolve_checked(input);
        }
        let root = self.clone();
        let input = input.to_owned();
        tokio::task::spawn_blocking(move || root.resolve_checked(&input))
            .await
            .map_err(|error| format!("path check failed: {error}"))?
    }

    /// [`Self::resolve_read`], rejecting any escape outside `self.dir`
    /// when confined, and any path into a repository the run was not
    /// allowed into.
    pub fn resolve_read_checked(&self, input: &str) -> Result<PathBuf, String> {
        if !self.confined {
            let Some(repos) = &self.repos else {
                return Ok(self.resolve_read(input));
            };
            let resolved = self.resolve_among(repos, input)?;
            if resolved.exists() {
                return Ok(resolved);
            }
            // A variant is another path: it may lie where the typed one
            // does not.
            return Ok(screenshot_variants(&resolved)
                .into_iter()
                .find(|candidate| {
                    repos.refused_at(candidate).is_none() && candidate.exists()
                })
                .unwrap_or(resolved));
        }
        let resolved = self.resolve_checked(input)?;
        if resolved.exists() {
            return Ok(resolved);
        }
        Ok(screenshot_variants(&resolved)
            .into_iter()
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
        screenshot_variants(&resolved)
            .into_iter()
            .find(|candidate| candidate.exists())
            .unwrap_or(resolved)
    }
}

/// Alternate macOS screenshot filename variants for `resolved`, excluding
/// candidates identical to `resolved`.
fn screenshot_variants(resolved: &Path) -> Vec<PathBuf> {
    let text = resolved.to_string_lossy().into_owned();
    let nfd: String = text.nfd().collect();
    [
        am_pm_variant(&text),
        nfd.clone(),
        curly_variant(&text),
        curly_variant(&nfd),
    ]
    .into_iter()
    .filter(|candidate| *candidate != text)
    .map(PathBuf::from)
    .collect()
}

/// What a path into the repository `name`, which the run was not
/// allowed into, fails with; `input` is the path as the model gave it.
fn refused(name: &str, input: &str) -> String {
    format!(
        "path is in the repository {name}, which this run has not \
         entered: ask with the {ENTER_REPOSITORY} tool first: {input}"
    )
}

/// Unicode space variants as plain spaces.
fn clean_spaces(input: &str) -> String {
    input
        .chars()
        .map(|c| if is_unicode_space(c) { ' ' } else { c })
        .collect()
}

/// Normalizes unicode space variants and strips a leading `@` mention.
fn clean_input(input: &str) -> String {
    let mut path = clean_spaces(input);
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

#[cfg(all(test, unix))]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use std::os::unix::fs::symlink;

    use hegel::generators as gs;

    use super::*;

    #[tokio::test]
    async fn dangling_symlink_to_outside_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let inside = dir.path().join("inside");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(inside.join("sub")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        // Direct dangling symlink to a non-existent file outside root.
        symlink(outside.join("pwn.txt"), inside.join("escape")).unwrap();
        // Dangling symlink inside root whose relative target escapes only
        // when resolved against the canonical parent (`sub/to_root` -> `..`).
        symlink("..", inside.join("sub/to_root")).unwrap();
        symlink("../outside/pwn2.txt", inside.join("rel_escape")).unwrap();
        // Valid dangling symlink staying strictly inside root.
        symlink(inside.join("future.txt"), inside.join("ok_dangling")).unwrap();

        let root = Root::confined(&inside);
        let canon_inside = std::fs::canonicalize(&inside).unwrap();

        for bad in [
            "escape",
            "escape/nested",
            "rel_escape",
            "sub/to_root/rel_escape",
        ] {
            assert!(
                root.resolve_checked(bad).is_err(),
                "sync resolve_checked must reject {bad}"
            );
            assert!(
                root.resolve_checked_async(bad).await.is_err(),
                "async resolve_checked must reject {bad}"
            );
        }

        let ok_sync = root.resolve_checked("ok_dangling").unwrap();
        let ok_async = root.resolve_checked_async("ok_dangling").await.unwrap();
        assert_eq!(ok_sync, canon_inside.join("future.txt"));
        assert_eq!(ok_async, ok_sync);
    }

    #[tokio::test]
    async fn symlink_chain_and_loop_are_handled_safely() {
        let dir = tempfile::tempdir().unwrap();
        let inside = dir.path().join("inside");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        // 2-cycle loop inside root.
        symlink(inside.join("loop_b"), inside.join("loop_a")).unwrap();
        symlink(inside.join("loop_a"), inside.join("loop_b")).unwrap();

        // 2-hop dangling chain escaping outside.
        symlink(inside.join("hop2"), inside.join("hop1")).unwrap();
        symlink(outside.join("escaped.txt"), inside.join("hop2")).unwrap();

        // 2-hop dangling chain staying inside.
        symlink(inside.join("in2"), inside.join("in1")).unwrap();
        symlink(inside.join("final.txt"), inside.join("in2")).unwrap();

        let root = Root::confined(&inside);
        let canon_inside = std::fs::canonicalize(&inside).unwrap();

        assert!(root.resolve_checked("loop_a").is_err());
        assert!(root.resolve_checked_async("loop_a").await.is_err());
        assert!(root.resolve_checked("hop1").is_err());
        assert!(root.resolve_checked_async("hop1").await.is_err());

        let ok_sync = root.resolve_checked("in1").unwrap();
        let ok_async = root.resolve_checked_async("in1").await.unwrap();
        assert_eq!(ok_sync, canon_inside.join("final.txt"));
        assert_eq!(ok_async, ok_sync);
    }

    #[hegel::test]
    fn confined_resolution_never_escapes_root_through_symlinks(
        tc: hegel::TestCase,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let inside = dir.path().join("inside");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(inside.join("a/b")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(inside.join("a/existing.txt"), b"ok").unwrap();
        std::fs::write(outside.join("secret.txt"), b"secret").unwrap();

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        let slot_names = ["l0", "l1", "l2", "a/l3", "a/b/l4"];
        let targets = [
            // Inside existing / dangling (absolute & relative)
            inside.join("a/existing.txt"),
            inside.join("future.txt"),
            PathBuf::from("a/new_child"),
            PathBuf::from(".."),
            PathBuf::from("../.."),
            // Outside existing / dangling (absolute & relative)
            outside.join("secret.txt"),
            outside.join("new_outside.txt"),
            PathBuf::from("../outside/new_rel.txt"),
            PathBuf::from("../../outside/new_rel2.txt"),
            // Symlink-to-symlink chains / potential cycles
            inside.join("l0"),
            inside.join("l1"),
            inside.join("a/l3"),
        ];

        // Build a random graph of symlinks in `inside`.
        for slot in &slot_names {
            if tc.draw(gs::booleans()) {
                let target_idx = tc
                    .draw(gs::integers::<usize>().max_value(targets.len() - 1));
                let link_path = inside.join(slot);
                let _ = symlink(&targets[target_idx], &link_path);
            }
        }

        let root = Root::confined(&inside);
        let canon_inside = std::fs::canonicalize(&inside).unwrap();

        let queries = [
            "l0",
            "l1",
            "l2",
            "a/l3",
            "a/b/l4",
            "l0/child",
            "a/l3/l0",
            "a/b/l4/l2/leaf",
            "a/../l0",
            "../outside/secret.txt",
            "~/secret.txt",
        ];

        let query_count =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(6));
        for _ in 0..query_count {
            let q = queries
                [tc.draw(gs::integers::<usize>().max_value(queries.len() - 1))];
            let sync_res = root.resolve_checked(q);
            let async_res = rt.block_on(root.resolve_checked_async(q));

            assert_eq!(
                sync_res.is_ok(),
                async_res.is_ok(),
                "sync/async mismatch for query {q:?}"
            );
            if let (Ok(s), Ok(a)) = (sync_res, async_res) {
                assert_eq!(s, a, "sync/async resolved differently for {q:?}");
                assert!(
                    s.starts_with(&canon_inside),
                    "resolved path {s:?} escaped {canon_inside:?} for {q:?}"
                );
                // If we actually create the resolved target on disk, its
                // canonical path must still stay inside `canon_inside`,
                // and `outside` must remain untouched.
                if !s.exists()
                    && let Some(parent) = s.parent()
                    && std::fs::create_dir_all(parent).is_ok()
                    && std::fs::write(&s, b"probe").is_ok()
                {
                    let real = std::fs::canonicalize(&s).unwrap();
                    assert!(
                        real.starts_with(&canon_inside),
                        "writing to resolved path {s:?} landed at {real:?} outside {canon_inside:?}"
                    );
                }
            }
        }

        // Verify nothing new was ever written into `outside`.
        let outside_entries: Vec<_> = std::fs::read_dir(&outside)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            outside_entries,
            vec![std::ffi::OsString::from("secret.txt")]
        );
    }
}
