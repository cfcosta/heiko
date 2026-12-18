//! What a `vcs_diff` or `vcs_show` result shows: one change and its
//! diff against its parent, file by file, each file in hunks whose
//! lines carry their old and new line numbers. `vcs_show` adds the
//! author and parents.

pub use heiko_ui_data::diff::{
    DiffKind,
    FileDiff,
    Hunk,
    HunkLine,
    parse_files,
    quote_git_path,
    unquote_git_path,
};
use heiko_ui_data::format::counted;
use serde::Deserialize;
use serde_json::Value;

use super::change_log::Change;
use crate::{ChangeInfo, ChangedPath, details};

/// The tool whose results read as a [`ChangeDiff`] of the files alone.
pub const DIFF_TOOL: &str = details::DIFF;
/// The tool whose results read as a [`ChangeDiff`] with its author and
/// parents.
pub const SHOW_TOOL: &str = details::SHOW;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChangeDiff {
    pub change: Change,
    /// Empty for `vcs_diff`, which does not send them.
    pub parents: Vec<Change>,
    pub author: Option<Author>,
    pub files: Vec<FileDiff>,
    /// The diff was cut at 50 KB: the last file may end early and later
    /// ones are missing.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct Author {
    pub name: String,
    #[serde(default)]
    pub email: String,
}

#[derive(Deserialize)]
struct Details {
    change: ChangeInfo,
    files: Vec<ChangedPath>,
    diff: String,
    truncated: bool,
    #[serde(default)]
    parents: Vec<ChangeInfo>,
    author: Option<Author>,
}

impl ChangeDiff {
    /// Reads a `vcs_diff` or `vcs_show` result's details. `None` when
    /// they are not that shape.
    pub fn parse(details: &Value) -> Option<Self> {
        let details = Details::deserialize(details).ok()?;
        let files = files_of(&details.diff, &details.files, details.truncated);
        Some(Self {
            change: Change::new(details.change),
            parents: details.parents.into_iter().map(Change::new).collect(),
            author: details.author,
            files,
            truncated: details.truncated,
        })
    }

    pub fn added(&self) -> usize {
        self.files.iter().map(|file| file.added).sum()
    }

    pub fn removed(&self) -> usize {
        self.files.iter().map(|file| file.removed).sum()
    }

    /// `+81 −18`, as the edit card sums up its diff.
    pub fn stat(&self) -> String {
        format!("+{} −{}", self.added(), self.removed())
    }

    /// `4 files`.
    pub fn file_count(&self) -> String {
        counted(self.files.len(), "file")
    }
}

/// The files of a tool's diff, each with the kind the tool's own list
/// gives it. A file with no hunks (a mode change, an empty file) comes
/// from the list; a cut diff leaves out the files past the cut.
pub fn files_of(
    diff: &str,
    changes: &[ChangedPath],
    truncated: bool,
) -> Vec<FileDiff> {
    let mut files = parse_files(diff);
    for change in changes {
        match files.iter_mut().find(|file| file.path == change.path) {
            Some(file) => file.kind = change.kind,
            None if !truncated => files.push(FileDiff {
                path: change.path.clone(),
                kind: change.kind,
                hunks: Vec::new(),
                added: 0,
                removed: 0,
                binary: false,
                old_mode: None,
                new_mode: None,
                truncated: false,
            }),
            None => {}
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::ChangeKind;

    const DIFF: &str = "\
diff --git a/src/retry.rs b/src/retry.rs
--- a/src/retry.rs
+++ b/src/retry.rs
@@ -38,4 +38,5 @@
     /// How long to wait.
-    pub fn delay(&self) -> Duration {
+    pub fn delay(&self, hint: Option<Duration>) -> Duration {
+        // The hint wins.
         self.base

diff --git a/tests/new.rs b/tests/new.rs
new file mode 100644
--- /dev/null
+++ b/tests/new.rs
@@ -0,0 +1,2 @@
+fn one() {}
+fn two() {}
\\ No newline at end of file
diff --git a/old.rs b/old.rs
deleted file mode 100644
--- a/old.rs
+++ /dev/null
@@ -1 +0,0 @@
-gone
diff --git a/logo.png b/logo.png
Binary files a/logo.png and b/logo.png differ
";

    #[test]
    fn reads_files_and_numbers_their_lines() {
        let files = parse_files(DIFF);
        let paths: Vec<_> = files
            .iter()
            .map(|file| {
                (file.path.as_str(), file.kind, file.added, file.removed)
            })
            .collect();
        assert_eq!(
            paths,
            [
                ("src/retry.rs", ChangeKind::Modified, 2, 1),
                ("tests/new.rs", ChangeKind::Added, 2, 0),
                ("old.rs", ChangeKind::Removed, 0, 1),
                ("logo.png", ChangeKind::Modified, 0, 0),
            ]
        );
        assert!(files[3].binary && files[3].hunks.is_empty());

        let hunk = &files[0].hunks[0];
        assert_eq!(hunk.header, "@@ -38,4 +38,5 @@");
        let numbers: Vec<_> = hunk
            .lines
            .iter()
            .map(|line| (line.kind, line.old, line.new))
            .collect();
        assert_eq!(
            numbers,
            [
                (DiffKind::Context, Some(38), Some(38)),
                (DiffKind::Removed, Some(39), None),
                (DiffKind::Added, None, Some(39)),
                (DiffKind::Added, None, Some(40)),
                (DiffKind::Context, Some(40), Some(41)),
                (DiffKind::Context, Some(41), Some(42)),
            ]
        );
        assert_eq!(hunk.lines[4].text, "        self.base");
        assert_eq!(hunk.lines[5].text, "");

        let added = &files[1].hunks[0].lines;
        assert_eq!(added.len(), 2, "the no-newline note is not a line");
        assert_eq!((added[0].old, added[0].new), (None, Some(1)));
        let removed = &files[2].hunks[0].lines;
        assert_eq!((removed[0].old, removed[0].new), (Some(1), None));
    }

    /// Shrunk from heiko-vcs-host's `a_diff_parsed_back_is_the_diff_written`:
    /// a ` b/` in a path is part of it, and a line of a file with CRLF
    /// line ends keeps its `\r`.
    #[test]
    fn a_path_with_b_in_it_and_a_crlf_line_read_as_written() {
        let files = parse_files(
            "diff --git a/ b/ b/ b/\nnew file mode 100644\n\
             diff --git a/plan b/x.md b/plan b/x.md\n\
             --- a/plan b/x.md\n+++ b/plan b/x.md\n\
             @@ -1 +1 @@\n-a\r\n+b\n",
        );
        let paths: Vec<_> =
            files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, [" b/", "plan b/x.md"]);
        let lines: Vec<_> = files[1].hunks[0]
            .lines
            .iter()
            .map(|line| line.text.as_str())
            .collect();
        assert_eq!(lines, ["a\r", "b"]);
    }

    /// A file's hunks as text read back as the same lines, so the tree's
    /// diff piece draws what the card parsed.
    #[test]
    fn a_files_unified_text_reads_back_as_its_lines() {
        for file in parse_files(DIFF) {
            let lines: Vec<_> = file
                .hunks
                .iter()
                .flat_map(|hunk| &hunk.lines)
                .map(|line| (line.kind, line.text.clone()))
                .collect();
            let read: Vec<_> = heiko_ui_data::diff::parse(&file.unified())
                .into_iter()
                .map(|line| (line.kind, line.text))
                .collect();
            assert_eq!(read, lines, "{}", file.path);
        }
    }

    fn info(id: &str, description: &str) -> Value {
        json!({
            "change_id": id, "commit_id": format!("{id}-commit"),
            "description": description, "empty": false, "conflict": false,
            "immutable": false, "working_copy": false,
            "divergent": false, "bookmarks": [],
        })
    }

    #[test]
    fn a_show_has_its_author_and_parents() {
        let show = ChangeDiff::parse(&json!({
            "change": info("onvkmqwo", "feat(heiko-ai): honor retry-after\n\nBody.\n"),
            "parents": [info("qzpxumwy", "heiko: run r turn 2\n")],
            "author": { "name": "heiko", "email": "heiko@localhost" },
            "files": [
                { "path": "src/retry.rs", "kind": "modified" },
                { "path": "tests/new.rs", "kind": "added" },
                { "path": "old.rs", "kind": "removed" },
                { "path": "logo.png", "kind": "modified" },
            ],
            "diff": DIFF,
            "truncated": false,
        }))
        .expect("a show");
        assert_eq!(show.change.subject, "honor retry-after");
        assert_eq!(show.parents[0].scope.as_deref(), Some("heiko"));
        assert_eq!(show.author.as_ref().unwrap().name, "heiko");
        assert_eq!(show.stat(), "+4 −2");
        assert_eq!(show.file_count(), "4 files");
    }

    #[test]
    fn a_cut_diff_keeps_the_files_it_reached() {
        let diff = ChangeDiff::parse(&json!({
            "change": info("onvkmqwo", ""),
            "files": [
                { "path": "src/retry.rs", "kind": "modified" },
                { "path": "never.rs", "kind": "added" },
            ],
            "diff": DIFF.split("diff --git a/tests").next().unwrap(),
            "truncated": true,
        }))
        .expect("a diff");
        assert!(diff.parents.is_empty() && diff.author.is_none());
        assert_eq!(diff.files.len(), 1, "never.rs is past the cut");

        // A mode change has no hunks, yet the file still shows.
        let mode = ChangeDiff::parse(&json!({
            "change": info("onvkmqwo", ""),
            "files": [{ "path": "run.sh", "kind": "modified" }],
            "diff": "diff --git a/run.sh b/run.sh\nold mode 100644\nnew mode 100755\n",
            "truncated": false,
        }))
        .unwrap();
        assert_eq!(mode.files[0].path, "run.sh");
        assert!(mode.files[0].hunks.is_empty());
    }

    #[test]
    fn header_like_added_and_removed_lines_stay_inside_their_hunk() {
        let diff = "\
--- a/first.sql
+++ b/first.sql
@@ -1,2 +1,2 @@
--- bar
+++ foo
 keep
--- a/second.sql
+++ b/second.sql
@@ -1 +1 @@
-x
+y
";
        let files = parse_files(diff);
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].path, "first.sql");
        let lines: Vec<_> = files[0].hunks[0]
            .lines
            .iter()
            .map(|l| (l.kind, l.text.as_str()))
            .collect();
        assert_eq!(
            lines,
            [
                (DiffKind::Removed, "-- bar"),
                (DiffKind::Added, "++ foo"),
                (DiffKind::Context, "keep"),
            ]
        );
        assert_eq!(files[1].path, "second.sql");
    }

    #[hegel::test(test_cases = 100)]
    fn parse_files_numbers_lines_monotonically_and_never_panics_on_truncation(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let file_count =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
        let mut diff = String::new();
        let mut expected_added = Vec::new();
        let mut expected_removed = Vec::new();
        for f in 0..file_count {
            let use_git = tc.draw(gs::booleans());
            let path = if use_git && tc.draw(gs::booleans()) {
                format!("dir b/file_{f}.rs")
            } else {
                format!("src/f{f}.rs")
            };
            let old_start =
                tc.draw(gs::integers::<u32>().min_value(1).max_value(50));
            let new_start =
                tc.draw(gs::integers::<u32>().min_value(1).max_value(50));
            let line_count =
                tc.draw(gs::integers::<usize>().min_value(1).max_value(12));
            let mut body = String::new();
            let (mut old_n, mut new_n, mut added, mut removed) =
                (0u32, 0u32, 0usize, 0usize);
            for l in 0..line_count {
                let header_like = tc.draw(gs::booleans());
                match tc.draw(gs::integers::<u8>().max_value(2)) {
                    0 => {
                        let text = if header_like {
                            format!("@@ -{l},1 +{l},1 @@")
                        } else {
                            format!("ctx {l}")
                        };
                        body.push_str(&format!(" {text}\n"));
                        old_n += 1;
                        new_n += 1;
                    }
                    1 => {
                        let text = if header_like {
                            format!("++ b/fake_{l}.rs")
                        } else {
                            format!("add {l}")
                        };
                        body.push_str(&format!("+{text}\n"));
                        new_n += 1;
                        added += 1;
                    }
                    _ => {
                        let text = if header_like {
                            format!("-- a/fake_{l}.rs")
                        } else {
                            format!("del {l}")
                        };
                        body.push_str(&format!("-{text}\n"));
                        old_n += 1;
                        removed += 1;
                    }
                }
            }
            if use_git {
                diff.push_str(&format!("diff --git a/{path} b/{path}\n"));
            }
            diff.push_str(&format!(
                "--- a/{path}\n+++ b/{path}\n@@ -{old_start},{old_n} +{new_start},{new_n} @@\n{body}"
            ));
            expected_added.push(added);
            expected_removed.push(removed);
        }

        let parsed = parse_files(&diff);
        assert_eq!(parsed.len(), file_count);
        for (idx, file) in parsed.iter().enumerate() {
            assert_eq!(file.added, expected_added[idx]);
            assert_eq!(file.removed, expected_removed[idx]);
            for hunk in &file.hunks {
                let mut prev_old = 0;
                let mut prev_new = 0;
                for line in &hunk.lines {
                    if let Some(o) = line.old {
                        assert!(
                            o > prev_old,
                            "old line numbers must strictly increase"
                        );
                        prev_old = o;
                    }
                    if let Some(n) = line.new {
                        assert!(
                            n > prev_new,
                            "new line numbers must strictly increase"
                        );
                        prev_new = n;
                    }
                }
            }
        }

        // Arbitrary UTF-8 prefix truncation must never panic.
        let cut = tc.draw(gs::integers::<usize>().max_value(diff.len()));
        let mut safe_cut = cut;
        while safe_cut > 0 && !diff.is_char_boundary(safe_cut) {
            safe_cut -= 1;
        }
        let truncated = parse_files(&diff[..safe_cut]);
        assert!(truncated.len() <= file_count);
    }
}
