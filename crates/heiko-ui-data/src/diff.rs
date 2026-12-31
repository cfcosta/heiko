//! A diff's lines: read from a unified diff and counted (ADR 0055).
//! Highlighting and Rune rendering live in `heiko-ui-kit-rune`.

use serde::{Deserialize, Serialize};

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct DiffLine {
    #[n(0)]
    pub kind: DiffKind,
    #[n(1)]
    pub text: String,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
pub enum DiffKind {
    #[n(0)]
    Context,
    #[n(1)]
    Added,
    #[n(2)]
    Removed,
}

/// How a path changed between two trees.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
#[serde(rename_all = "lowercase")]
pub enum ChangeKind {
    #[n(0)]
    Added,
    #[n(1)]
    Modified,
    #[n(2)]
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

    /// Its name, as serde writes it: `added`, `modified`, `removed`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Modified => "modified",
            Self::Removed => "removed",
        }
    }
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct FileDiff {
    #[n(0)]
    pub path: String,
    #[n(1)]
    pub kind: ChangeKind,
    #[n(2)]
    pub hunks: Vec<Hunk>,
    #[n(3)]
    pub added: usize,
    #[n(4)]
    pub removed: usize,
    /// Git said the file is binary, so it has no hunks.
    #[n(5)]
    pub binary: bool,
    /// File mode before the change (e.g. `"100644"`), when present in headers.
    #[n(6)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_mode: Option<String>,
    /// File mode after the change (e.g. `"100755"`), when present in headers.
    #[n(7)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_mode: Option<String>,
    /// Whether hunk lines or line text were trimmed to stay within wire byte
    /// or line caps.
    #[n(8)]
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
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

    /// Describes non-line metadata changes (mode/file-type changes, or empty
    /// added/removed files) without inventing line counts.
    pub fn metadata_summary(&self) -> Option<String> {
        if let (Some(old), Some(new)) =
            (self.old_mode.as_deref(), self.new_mode.as_deref())
            && old != new
        {
            return Some(match mode_transition_label(old, new) {
                Some(label) => format!("mode {old} → {new} ({label})"),
                None => format!("mode {old} → {new}"),
            });
        }
        if self.hunks.is_empty() && !self.binary {
            let (verb, mode) = match self.kind {
                ChangeKind::Added => ("added", self.new_mode.as_deref()),
                ChangeKind::Removed => ("removed", self.old_mode.as_deref()),
                ChangeKind::Modified => return None,
            };
            return Some(match mode {
                Some("100755") => {
                    format!("Empty file {verb} (mode 100755, executable)")
                }
                Some("120000") => format!("Symlink {verb} (mode 120000)"),
                Some("160000") => format!("Submodule {verb} (mode 160000)"),
                Some("100644") | None => format!("Empty file {verb}"),
                Some(mode) => format!("Empty file {verb} (mode {mode})"),
            });
        }
        None
    }
}

/// Drops hunks past `bytes` of text, from the first file that does not
/// fit on. Every file stays in the list with its counts, so a reader can
/// tell a cut diff from an empty one.
pub fn fit(files: &mut [FileDiff], mut bytes: usize) {
    let mut full = false;
    for file in files {
        let lines = file.hunks.iter().flat_map(|hunk| &hunk.lines);
        let size: usize = lines.map(|line| line.text.len() + 2).sum();
        full |= size > bytes;
        if full && size > 0 {
            file.hunks.clear();
            file.truncated = true;
        } else {
            bytes -= size;
        }
    }
}

fn mode_transition_label(old: &str, new: &str) -> Option<&'static str> {
    match new {
        "100755" => Some("executable"),
        "120000" => Some("symlink"),
        "160000" => Some("submodule"),
        "100644" if old == "100755" => Some("non-executable"),
        "100644" => Some("regular file"),
        _ => None,
    }
}

/// Quotes `path` using Git's C-style quoting when it contains `"`, `\`,
/// or ASCII control characters (`< 0x20` or `0x7f`), keeping valid
/// printable UTF-8 unescaped.
pub fn quote_git_path(path: &str) -> String {
    let needs_quote = path
        .bytes()
        .any(|b| b < 0x20 || b == 0x7f || b == b'"' || b == b'\\');
    if !needs_quote {
        return path.to_owned();
    }
    let mut out = String::with_capacity(path.len() + 2);
    out.push('"');
    for ch in path.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\x0b' => out.push_str("\\v"),
            '\x0c' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\{:03o}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Unquotes a Git C-style quoted path (or returns an unquoted path as-is).
/// Returns `None` if a quoted string is unterminated or has an invalid escape.
pub fn unquote_git_path(raw: &str) -> Option<String> {
    if !raw.starts_with('"') {
        return Some(raw.to_owned());
    }
    let (decoded, rest) = parse_git_path_token(raw)?;
    rest.is_empty().then_some(decoded)
}

/// Parses a leading Git C-style quoted token `"..."` and returns
/// `(decoded_string, remaining_slice_after_closing_quote)`.
fn parse_git_path_token(input: &str) -> Option<(String, &str)> {
    let bytes = input.as_bytes();
    if bytes.first() != Some(&b'"') {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 1;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let decoded = String::from_utf8(out).ok()?;
                return Some((decoded, &input[i + 1..]));
            }
            b'\\' => {
                i += 1;
                let esc = *bytes.get(i)?;
                match esc {
                    b'"' => out.push(b'"'),
                    b'\\' => out.push(b'\\'),
                    b'a' => out.push(0x07),
                    b'b' => out.push(0x08),
                    b't' => out.push(b'\t'),
                    b'n' => out.push(b'\n'),
                    b'v' => out.push(0x0b),
                    b'f' => out.push(0x0c),
                    b'r' => out.push(b'\r'),
                    b'0'..=b'3' => {
                        let d0 = esc - b'0';
                        let d1 = bytes.get(i + 1).copied()?;
                        let d2 = bytes.get(i + 2).copied()?;
                        if !(b'0'..=b'7').contains(&d1)
                            || !(b'0'..=b'7').contains(&d2)
                        {
                            return None;
                        }
                        let val = (d0 << 6) | ((d1 - b'0') << 3) | (d2 - b'0');
                        out.push(val);
                        i += 2;
                    }
                    _ => return None,
                }
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    None
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Hunk {
    /// `@@ -38,7 +38,12 @@`.
    #[n(0)]
    pub header: String,
    #[n(1)]
    pub lines: Vec<HunkLine>,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct HunkLine {
    #[n(0)]
    pub kind: DiffKind,
    /// The line's number before the change; none for an added line.
    #[n(1)]
    pub old: Option<u32>,
    /// The line's number after the change; none for a removed line.
    #[n(2)]
    pub new: Option<u32>,
    #[n(3)]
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

        if let Some(rest) = line.strip_prefix("diff --git ")
            && let Some(path) = parse_git_diff_header_path(rest)
        {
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
        let parse_mode = |rest: &str| {
            let trimmed = rest.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        };
        if let Some(rest) = line.strip_prefix("new file mode") {
            file.kind = ChangeKind::Added;
            if let Some(mode) = rest.strip_prefix(' ').and_then(parse_mode) {
                file.new_mode = Some(mode);
            }
        } else if let Some(rest) = line.strip_prefix("deleted file mode") {
            file.kind = ChangeKind::Removed;
            if let Some(mode) = rest.strip_prefix(' ').and_then(parse_mode) {
                file.old_mode = Some(mode);
            }
        } else if let Some(mode) =
            line.strip_prefix("old mode ").and_then(parse_mode)
        {
            file.old_mode = Some(mode);
        } else if let Some(mode) =
            line.strip_prefix("new mode ").and_then(parse_mode)
        {
            file.new_mode = Some(mode);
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
        old_mode: None,
        new_mode: None,
        truncated: false,
    }
}

/// Extracts the path from the arguments of a `diff --git <old> <new>` line,
/// supporting both unquoted `a/<path> b/<path>` and Git C-style quoted
/// `"a/<path>" "b/<path>"` headers.
fn parse_git_diff_header_path(rest: &str) -> Option<String> {
    if rest.starts_with('"') {
        let (old_raw, after_old) = parse_git_path_token(rest)?;
        let new_part = after_old.strip_prefix(' ').unwrap_or(after_old);
        let new_raw = if new_part.starts_with('"') {
            parse_git_path_token(new_part).map(|(p, _)| p)
        } else if !new_part.is_empty() {
            Some(new_part.to_owned())
        } else {
            None
        };
        if let Some(new_raw) = new_raw
            && let Some(path) = new_raw.strip_prefix("b/")
        {
            return Some(path.to_owned());
        }
        return Some(old_raw.strip_prefix("a/").unwrap_or(&old_raw).to_owned());
    }
    let paths = rest.strip_prefix("a/")?;
    if let Some(path) = same_path(paths) {
        return Some(path.to_owned());
    }
    if let Some((_, quoted_new)) = paths.split_once(" \"")
        && let Some((new_raw, _)) =
            parse_git_path_token(&format!("\"{quoted_new}"))
        && let Some(path) = new_raw.strip_prefix("b/")
    {
        return Some(path.to_owned());
    }
    Some(
        paths
            .split_once(" b/")
            .map_or(paths, |(path, _)| path)
            .to_owned(),
    )
}

fn header_file(old_path: &str, new_path: &str) -> (String, ChangeKind) {
    let clean = |raw: &str, prefix: &str| {
        let decoded = if raw.starts_with('"') {
            parse_git_path_token(raw)
                .map(|(path, _)| path)
                .unwrap_or_else(|| {
                    raw.split('\t').next().unwrap_or(raw).to_owned()
                })
        } else {
            raw.split('\t').next().unwrap_or(raw).to_owned()
        };
        decoded.strip_prefix(prefix).unwrap_or(&decoded).to_owned()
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

    fn hunk_lines(
        file: &FileDiff,
    ) -> Vec<(DiffKind, Option<u32>, Option<u32>, &str)> {
        file.hunks[0]
            .lines
            .iter()
            .map(|l| (l.kind, l.old, l.new, l.text.as_str()))
            .collect()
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
        assert_eq!(
            hunk_lines(&files[0]),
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
        assert_eq!(
            hunk_lines(&files[1]),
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
            assert_eq!(&hunk_lines(file), lines);
        }
    }

    #[test]
    fn quote_and_unquote_git_path_edge_cases() {
        assert_eq!(quote_git_path("a/src/lib.rs"), "a/src/lib.rs");
        assert_eq!(quote_git_path("a/café/plan b.md"), "a/café/plan b.md");
        assert_eq!(quote_git_path("a/foo\nbar"), "\"a/foo\\nbar\"");
        assert_eq!(quote_git_path("a/foo\tbar"), "\"a/foo\\tbar\"");
        assert_eq!(quote_git_path("a/foo\rbar"), "\"a/foo\\rbar\"");
        assert_eq!(quote_git_path("a/\"q\"\\b"), "\"a/\\\"q\\\"\\\\b\"");
        assert_eq!(quote_git_path("a/\x07\x08\x0b\x0c"), "\"a/\\a\\b\\v\\f\"");
        assert_eq!(quote_git_path("a/\x01\x7f"), "\"a/\\001\\177\"");

        for sample in [
            "a/src/lib.rs",
            "a/café/plan b.md",
            "a/foo\nbar",
            "a/foo\tbar",
            "a/foo\rbar",
            "a/\"q\"\\b",
            "a/\x07\x08\x0b\x0c\x01\x7f",
        ] {
            let quoted = quote_git_path(sample);
            assert_eq!(unquote_git_path(&quoted).as_deref(), Some(sample));
        }
        // Octal-escaped UTF-8 (as Git emits with core.quotePath=true) decodes cleanly.
        assert_eq!(
            unquote_git_path("\"a/caf\\303\\251.txt\"").as_deref(),
            Some("a/café.txt")
        );
    }

    #[hegel::test(test_cases = 200)]
    fn quote_git_path_roundtrips_arbitrary_paths(tc: hegel::TestCase) {
        use hegel::generators as gs;

        let pieces: Vec<&str> = tc.draw(
            gs::vecs(gs::sampled_from(vec![
                "a",
                "/",
                " b/",
                " ",
                "\n",
                "\r",
                "\t",
                "\"",
                "\\",
                "\x07",
                "\x08",
                "\x0b",
                "\x0c",
                "\x01",
                "\x7f",
                "é",
                "日本語",
                "😀",
            ]))
            .min_size(1)
            .max_size(8),
        );
        let path = pieces.concat();
        let quoted = quote_git_path(&path);
        assert!(
            !quoted.contains('\n') && !quoted.contains('\r'),
            "quoted path must stay single-line: {quoted:?}"
        );
        assert_eq!(unquote_git_path(&quoted).as_deref(), Some(path.as_str()));
    }

    #[test]
    fn parse_files_extracts_modes_and_metadata_summaries() {
        let chmod =
            "diff --git a/run.sh b/run.sh\nold mode 100644\nnew mode 100755\n";
        let [file] = parse_files(chmod).try_into().unwrap();
        assert_eq!(file.old_mode.as_deref(), Some("100644"));
        assert_eq!(file.new_mode.as_deref(), Some("100755"));
        assert_eq!(
            file.metadata_summary().as_deref(),
            Some("mode 100644 → 100755 (executable)")
        );

        let symlink =
            "diff --git a/link b/link\nold mode 100644\nnew mode 120000\n";
        let [file] = parse_files(symlink).try_into().unwrap();
        assert_eq!(
            file.metadata_summary().as_deref(),
            Some("mode 100644 → 120000 (symlink)")
        );

        let empty_added =
            "diff --git a/empty.txt b/empty.txt\nnew file mode 100644\n";
        let [file] = parse_files(empty_added).try_into().unwrap();
        assert_eq!(file.kind, ChangeKind::Added);
        assert_eq!(file.new_mode.as_deref(), Some("100644"));
        assert_eq!(
            file.metadata_summary().as_deref(),
            Some("Empty file added")
        );

        let empty_removed =
            "diff --git a/gone.txt b/gone.txt\ndeleted file mode 100644\n";
        let [file] = parse_files(empty_removed).try_into().unwrap();
        assert_eq!(file.kind, ChangeKind::Removed);
        assert_eq!(file.old_mode.as_deref(), Some("100644"));
        assert_eq!(
            file.metadata_summary().as_deref(),
            Some("Empty file removed")
        );
    }

    #[hegel::test(test_cases = 150)]
    fn metadata_summary_reports_every_mode_change_and_empty_add_or_remove(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let modes = [
            None,
            Some("100644"),
            Some("100755"),
            Some("120000"),
            Some("160000"),
        ];
        let old_mode = tc.draw(gs::sampled_from(modes.to_vec()));
        let new_mode = tc.draw(gs::sampled_from(modes.to_vec()));
        let kind = match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => ChangeKind::Added,
            1 => ChangeKind::Modified,
            _ => ChangeKind::Removed,
        };
        let file = FileDiff {
            path: "f".to_owned(),
            kind,
            hunks: Vec::new(),
            added: 0,
            removed: 0,
            binary: false,
            old_mode: old_mode.map(str::to_owned),
            new_mode: new_mode.map(str::to_owned),
            truncated: false,
        };
        let summary = file.metadata_summary();
        if let (Some(old), Some(new)) = (old_mode, new_mode)
            && old != new
        {
            let text = summary.expect("mode transition must have a summary");
            assert!(text.contains(old) && text.contains(new), "{text}");
        } else if matches!(kind, ChangeKind::Added | ChangeKind::Removed) {
            assert!(
                summary.is_some(),
                "empty added/removed file must have a summary"
            );
        } else {
            assert!(summary.is_none());
        }
    }

    #[test]
    fn a_diff_that_does_not_fit_keeps_its_files_and_counts() {
        let file = |path: &str| {
            let text = format!(
                "diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n\
                 @@ -1,1 +1,1 @@\n-old line\n+new line\n"
            );
            parse_files(&text).remove(0)
        };
        let mut files = vec![file("a"), file("b"), file("c")];
        fit(&mut files, 25);
        let shown: Vec<_> = files
            .iter()
            .map(|f| (f.path.as_str(), f.added, f.hunks.len(), f.truncated))
            .collect();
        assert_eq!(
            shown,
            [("a", 1, 1, false), ("b", 1, 0, true), ("c", 1, 0, true)]
        );
    }
}
