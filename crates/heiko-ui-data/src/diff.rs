//! A diff's lines: read from a unified diff and counted (ADR 0055).
//! Highlighting and GPUI rendering live in `heiko-ui-kit::diff`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiffKind {
    Context,
    Added,
    Removed,
}

/// How a path changed between two trees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeKind {
    Added,
    Modified,
    Removed,
}

impl ChangeKind {
    /// The one-letter code `jj status` uses.
    pub fn letter(self) -> char {
        match self {
            Self::Added => 'A',
            Self::Modified => 'M',
            Self::Removed => 'D',
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDiff {
    pub path: String,
    pub kind: ChangeKind,
    pub hunks: Vec<Hunk>,
    pub added: usize,
    pub removed: usize,
    /// Git said the file is binary, so it has no hunks.
    pub binary: bool,
}

impl FileDiff {
    /// Its hunks as unified diff text again, each under its `@@` line:
    /// what the tree's diff piece draws.
    pub fn unified(&self) -> String {
        let mut text = String::new();
        for hunk in &self.hunks {
            text.push_str(&hunk.header);
            text.push('\n');
            for line in &hunk.lines {
                text.push(match line.kind {
                    DiffKind::Added => '+',
                    DiffKind::Removed => '-',
                    DiffKind::Context => ' ',
                });
                text.push_str(&line.text);
                text.push('\n');
            }
        }
        text
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hunk {
    /// `@@ -38,7 +38,12 @@`.
    pub header: String,
    pub lines: Vec<HunkLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HunkLine {
    pub kind: DiffKind,
    /// The line's number before the change; none for an added line.
    pub old: Option<u32>,
    /// The line's number after the change; none for a removed line.
    pub new: Option<u32>,
    pub text: String,
}

/// Reads a unified diff into lines, dropping the file and hunk headers.
///
/// Each `@@ -a,b +c,d @@` header says how many old and new lines its
/// hunk holds, and only those lines are read as the diff's own. So a
/// removed `-- comment` (written `--- comment`) or an added `++x`
/// (written `+++x`) stays a line, not a header.
pub fn parse(diff: &str) -> Vec<DiffLine> {
    read(diff).into_iter().map(|(line, _)| line).collect()
}

/// The number of each line [`parse`] reads, in its own version of the
/// file: an added or unchanged line's in the new file, a removed line's
/// in the old one.
pub fn line_numbers(diff: &str) -> Vec<u32> {
    read(diff).into_iter().map(|(_, number)| number).collect()
}

/// Reads unified diff text file by file, whether written by `git diff`
/// (`diff --git a/… b/…`) or plain `---`/`+++` headers.
///
/// Each hunk consumes only the old and new line counts declared in its
/// `@@ -a,b +c,d @@` header, so an added line starting with `++`
/// (`+++ …`) or a removed line starting with `--` (`--- …`) inside an
/// active hunk is never mis-parsed as a new file header, and trailing
/// lines after a hunk ends are never absorbed into it.
pub fn parse_files(diff: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    let (mut old_left, mut new_left) = (0usize, 0usize);
    let (mut old_at, mut new_at) = (0u32, 0u32);
    let mut in_git_header = false;
    let mut pending_old: Option<&str> = None;

    // Lines end at `\n` only: a `\r` before it is the line's own, as in
    // a file with CRLF line ends.
    for line in diff
        .split_inclusive('\n')
        .map(|line| line.strip_suffix('\n').unwrap_or(line))
    {
        if old_left > 0 || new_left > 0 {
            if line.starts_with('\\') {
                // `\ No newline at end of file` belongs to the line before.
                continue;
            }
            let hunk_line = match line.split_at_checked(1) {
                Some(("+", text)) if new_left > 0 => {
                    Some((DiffKind::Added, text))
                }
                Some(("-", text)) if old_left > 0 => {
                    Some((DiffKind::Removed, text))
                }
                Some((" ", text)) if old_left > 0 && new_left > 0 => {
                    Some((DiffKind::Context, text))
                }
                // An empty context line whose trailing space an editor trimmed.
                None if old_left > 0 && new_left > 0 => {
                    Some((DiffKind::Context, ""))
                }
                _ => None,
            };
            if let Some((kind, text)) = hunk_line {
                let file = files.last_mut().expect("active hunk has a file");
                let hunk =
                    file.hunks.last_mut().expect("active hunk is present");
                let (old, new) = match kind {
                    DiffKind::Added => {
                        new_left -= 1;
                        file.added += 1;
                        (None, Some(bump(&mut new_at)))
                    }
                    DiffKind::Removed => {
                        old_left -= 1;
                        file.removed += 1;
                        (Some(bump(&mut old_at)), None)
                    }
                    DiffKind::Context => {
                        old_left -= 1;
                        new_left -= 1;
                        (Some(bump(&mut old_at)), Some(bump(&mut new_at)))
                    }
                };
                hunk.lines.push(HunkLine {
                    kind,
                    old,
                    new,
                    text: text.to_owned(),
                });
                continue;
            }
            (old_left, new_left) = (0, 0);
        }

        if let Some(paths) = line.strip_prefix("diff --git a/") {
            let path = same_path(paths)
                .or_else(|| paths.split_once(" b/").map(|(path, _)| path))
                .unwrap_or(paths)
                .to_owned();
            files.push(new_file(path, ChangeKind::Modified));
            in_git_header = true;
            pending_old = None;
            continue;
        }
        if !in_git_header {
            if let Some(old_path) = line.strip_prefix("--- ") {
                pending_old = Some(old_path);
                continue;
            }
            if let Some(new_path) = line.strip_prefix("+++ ")
                && let Some(old_path) = pending_old.take()
            {
                let (path, kind) = header_file(old_path, new_path);
                files.push(new_file(path, kind));
                continue;
            }
        }
        pending_old = None;

        if in_git_header && line.starts_with("--- ") {
            continue;
        }
        if in_git_header && line.starts_with("+++ ") {
            in_git_header = false;
            continue;
        }
        if line.starts_with("@@") {
            in_git_header = false;
            if files.is_empty() {
                files.push(new_file(String::new(), ChangeKind::Modified));
            }
            ((old_at, old_left), (new_at, new_left)) = hunk_ranges(line);
            files.last_mut().expect("file exists").hunks.push(Hunk {
                header: line.to_owned(),
                lines: Vec::new(),
            });
            continue;
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        if line.starts_with("new file mode") {
            file.kind = ChangeKind::Added;
        } else if line.starts_with("deleted file mode") {
            file.kind = ChangeKind::Removed;
        } else if line.starts_with("Binary files ") {
            file.binary = true;
            in_git_header = false;
        }
    }
    files
}

fn new_file(path: String, kind: ChangeKind) -> FileDiff {
    FileDiff {
        path,
        kind,
        hunks: Vec::new(),
        added: 0,
        removed: 0,
        binary: false,
    }
}

fn header_file(old_path: &str, new_path: &str) -> (String, ChangeKind) {
    let clean = |raw: &str, prefix: &str| {
        let raw = raw.split('\t').next().unwrap_or(raw);
        raw.strip_prefix(prefix).unwrap_or(raw).to_owned()
    };
    let is_null =
        |raw: &str| raw == "/dev/null" || raw.starts_with("/dev/null\t");
    if is_null(old_path) {
        (clean(new_path, "b/"), ChangeKind::Added)
    } else if is_null(new_path) {
        (clean(old_path, "a/"), ChangeKind::Removed)
    } else {
        (clean(new_path, "b/"), ChangeKind::Modified)
    }
}

/// The path of `{path} b/{path}`, the rest of a `diff --git a/` line
/// for a file that kept its name: the halves agree, so a ` b/` inside
/// the path (`plan b/x.md`) does not cut it.
fn same_path(paths: &str) -> Option<&str> {
    let half = paths.len().checked_sub(3)? / 2;
    let path = paths.get(..half)?;
    (paths.get(half..)? == format!(" b/{path}")).then_some(path)
}

fn bump(number: &mut u32) -> u32 {
    let current = *number;
    *number += 1;
    current
}

/// The diff's lines, each with its number in its version of the file.
fn read(diff: &str) -> Vec<(DiffLine, u32)> {
    parse_files(diff)
        .into_iter()
        .flat_map(|file| file.hunks)
        .flat_map(|hunk| hunk.lines)
        .map(|line| {
            let number = match line.kind {
                DiffKind::Removed => line.old.unwrap_or(0),
                DiffKind::Added | DiffKind::Context => line.new.unwrap_or(0),
            };
            (
                DiffLine {
                    kind: line.kind,
                    text: line.text,
                },
                number,
            )
        })
        .collect()
}

/// Where the old and new sides of `@@ -38,7 +38,12 @@` start and how
/// many lines each holds. A side with no count (`-38`) holds one line;
/// an empty side (`-0,0`) starts at 1, where its first line would be.
fn hunk_ranges(header: &str) -> ((u32, usize), (u32, usize)) {
    let range = |sign: char| {
        header
            .split_whitespace()
            .find_map(|part| part.strip_prefix(sign))
            .map_or((1, 0), |range| match range.split_once(',') {
                Some((start, count)) => (
                    start.parse::<u32>().unwrap_or(0).max(1),
                    count.parse().unwrap_or(0),
                ),
                None => (range.parse::<u32>().unwrap_or(0).max(1), 1),
            })
    };
    (range('-'), range('+'))
}

/// `+12 −3`.
pub fn stat(lines: &[DiffLine]) -> String {
    let (added, removed) = counts(lines);
    format!("+{added} −{removed}")
}

/// How many lines the diff adds and removes.
pub fn counts(lines: &[DiffLine]) -> (usize, usize) {
    let added = lines.iter().filter(|l| l.kind == DiffKind::Added).count();
    let removed = lines.iter().filter(|l| l.kind == DiffKind::Removed).count();
    (added, removed)
}

/// The squares of a diffstat.
pub const SQUARES: usize = 5;

/// A diffstat's [`SQUARES`] squares: how many are green and how many
/// red, by the share of lines added and removed. A share half way
/// between two counts goes to the larger side, green when the sides are
/// even, so a diff the other way round draws the other way round. A
/// side with any lines keeps a square; a diff that changes none has no
/// squares lit.
pub fn squares(added: usize, removed: usize) -> (usize, usize) {
    let total = added + removed;
    if total == 0 {
        return (0, 0);
    }
    if removed == 0 {
        return (SQUARES, 0);
    }
    if added == 0 {
        return (0, SQUARES);
    }
    let share = |side: usize| (side * SQUARES + total / 2) / total;
    let green = if added >= removed {
        share(added)
    } else {
        SQUARES - share(removed)
    };
    let green = green.clamp(1, SQUARES - 1);
    (green, SQUARES - green)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each line is numbered in its own version of the file: a removed
    /// line in the old one, the others in the new one.
    #[test]
    fn lines_are_numbered_in_their_version_of_the_file() {
        let diff = "--- a\n+++ b\n@@ -14,3 +14,4 @@\n keep\n-old\n+new\n+more\n                     end\n@@ -40 +41 @@\n-x\n+y\n";
        assert_eq!(line_numbers(diff), [14, 15, 15, 16, 17, 40, 41]);
        assert_eq!(line_numbers(diff).len(), parse(diff).len());
    }

    /// The squares follow the share of lines added, and a side with any
    /// lines keeps one.
    #[test]
    fn a_diffstat_has_five_squares_by_share() {
        assert_eq!(squares(0, 0), (0, 0));
        assert_eq!(squares(38, 0), (5, 0));
        assert_eq!(squares(0, 2), (0, 5));
        assert_eq!(squares(3, 1), (4, 1));
        assert_eq!(squares(1, 1), (3, 2));
        assert_eq!(squares(500, 1), (4, 1));
        assert_eq!(squares(1, 500), (1, 4));
    }

    /// Added `++ foo` (`+++ foo`) and removed `-- bar` (`--- bar`) lines
    /// inside an active hunk stay hunk lines instead of starting a new
    /// file, and plain `---`/`+++` headers after a hunk finishes open the
    /// next file cleanly while trailing non-hunk text is ignored.
    #[test]
    fn parse_files_keeps_header_like_lines_inside_active_hunks() {
        let diff = "\
--- a/first.sql
+++ b/first.sql
@@ -1,3 +1,3 @@
 -- heading
--- bar
+++ foo
 keep
--- /dev/null
+++ b/second.rs
@@ -0,0 +1,2 @@
+++ added_increment
+done
[Diff truncated at 50KB]
";
        let files = parse_files(diff);
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].path, "first.sql");
        assert_eq!(files[0].kind, ChangeKind::Modified);
        assert_eq!((files[0].added, files[0].removed), (1, 1));
        let first_lines: Vec<_> = files[0].hunks[0]
            .lines
            .iter()
            .map(|l| (l.kind, l.old, l.new, l.text.as_str()))
            .collect();
        assert_eq!(
            first_lines,
            [
                (DiffKind::Context, Some(1), Some(1), "-- heading"),
                (DiffKind::Removed, Some(2), None, "-- bar"),
                (DiffKind::Added, None, Some(2), "++ foo"),
                (DiffKind::Context, Some(3), Some(3), "keep"),
            ]
        );

        assert_eq!(files[1].path, "second.rs");
        assert_eq!(files[1].kind, ChangeKind::Added);
        assert_eq!((files[1].added, files[1].removed), (2, 0));
        let second_lines: Vec<_> = files[1].hunks[0]
            .lines
            .iter()
            .map(|l| (l.kind, l.old, l.new, l.text.as_str()))
            .collect();
        assert_eq!(
            second_lines,
            [
                (DiffKind::Added, None, Some(1), "++ added_increment"),
                (DiffKind::Added, None, Some(2), "done"),
            ]
        );
    }

    #[hegel::test(test_cases = 150)]
    fn parse_files_preserves_header_like_hunk_lines_across_files(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let samples = [
            "++ foo",
            "-- bar",
            "++ b/fake.rs",
            "-- a/fake.rs",
            "@@ -1,1 +1,1 @@",
            "diff --git a/fake.rs b/fake.rs",
            "new file mode 100644",
            "plain\r",
            "",
        ];
        let file_count =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
        let mut diff = String::new();
        let mut expected = Vec::new();

        for idx in 0..file_count {
            let use_git_header = tc.draw(gs::booleans());
            let path = if use_git_header && tc.draw(gs::booleans()) {
                format!("plan b/file_{idx}.rs")
            } else {
                format!("src/file_{idx}.rs")
            };
            let old_start =
                tc.draw(gs::integers::<u32>().min_value(1).max_value(40));
            let new_start =
                tc.draw(gs::integers::<u32>().min_value(1).max_value(40));
            let line_count =
                tc.draw(gs::integers::<usize>().min_value(1).max_value(10));

            let mut body = String::new();
            let mut lines = Vec::new();
            let (mut old_n, mut new_n, mut added, mut removed) =
                (0u32, 0u32, 0usize, 0usize);
            for _ in 0..line_count {
                let text = tc.draw(gs::sampled_from(samples.to_vec()));
                match tc.draw(gs::integers::<u8>().max_value(2)) {
                    0 => {
                        body.push_str(&format!(" {text}\n"));
                        lines.push((
                            DiffKind::Context,
                            Some(old_start + old_n),
                            Some(new_start + new_n),
                            text,
                        ));
                        old_n += 1;
                        new_n += 1;
                    }
                    1 => {
                        body.push_str(&format!("+{text}\n"));
                        lines.push((
                            DiffKind::Added,
                            None,
                            Some(new_start + new_n),
                            text,
                        ));
                        new_n += 1;
                        added += 1;
                    }
                    _ => {
                        body.push_str(&format!("-{text}\n"));
                        lines.push((
                            DiffKind::Removed,
                            Some(old_start + old_n),
                            None,
                            text,
                        ));
                        old_n += 1;
                        removed += 1;
                    }
                }
            }
            if use_git_header {
                diff.push_str(&format!("diff --git a/{path} b/{path}\n"));
            }
            diff.push_str(&format!(
                "--- a/{path}\n+++ b/{path}\n@@ -{old_start},{old_n} +{new_start},{new_n} @@\n{body}"
            ));
            expected.push((path, added, removed, lines));
        }

        let parsed = parse_files(&diff);
        assert_eq!(parsed.len(), expected.len());
        for (file, (path, added, removed, lines)) in
            parsed.iter().zip(&expected)
        {
            assert_eq!(&file.path, path);
            assert_eq!(file.added, *added);
            assert_eq!(file.removed, *removed);
            let actual: Vec<_> = file.hunks[0]
                .lines
                .iter()
                .map(|l| (l.kind, l.old, l.new, l.text.as_str()))
                .collect();
            assert_eq!(&actual, lines);
        }
    }
}
