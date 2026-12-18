//! Tree diffs as the tools show them: a list of changed paths, and
//! Git-style unified diff text (`docs/reference/vcs.md`, "vcs_diff").

#![allow(
    clippy::disallowed_methods,
    reason = "runs only inside a job in spawn_blocking (ADR 0028)"
)]

use futures_util::StreamExt as _;
use heiko_ui_data::diff::{DiffKind, Hunk, HunkLine};
use heiko_ui_plugin::vcs::{ChangeKind, ChangedPath, FileDiff};
use jj_lib::{
    backend::MergedTreeValue,
    conflicts::{ConflictMaterializeOptions, materialize_tree_value},
    diff_presentation::unified::{GitDiffPart, git_diff_part},
    matchers::Matcher,
    merge::Merge,
    merged_tree::MergedTree,
    repo::Repo,
    settings::UserSettings,
};
use pollster::block_on;

use crate::{error::VcsError, ui::change_diff::quote_git_path};

/// The most bytes of diff text a tool returns: 50 KiB, as `heiko-tools`.
pub const MAX_DIFF_BYTES: usize = 50 * 1024;

/// Compare native merge meaning, not incidental arity or addend order.
/// The native delta `before - after + absent` cancels to absent exactly
/// when its tree-value terms agree. jj-lib owns flattening/cancellation;
/// file presence, executable bits and copy provenance stay in the values.
pub(crate) fn tree_values_match(
    before: &MergedTreeValue,
    after: &MergedTreeValue,
) -> bool {
    before == after
        || Merge::from_vec(vec![before.clone(), after.clone(), Merge::absent()])
            .flatten()
            .simplify()
            .is_absent()
}

/// The paths that differ between `from` and `to` under `matcher`.
pub(crate) fn changed_paths(
    from: &MergedTree,
    to: &MergedTree,
    matcher: &dyn Matcher,
) -> Result<Vec<ChangedPath>, VcsError> {
    block_on(async {
        let mut stream = from.diff(to, matcher);
        let mut changes = Vec::new();
        while let Some(entry) = stream.next().await {
            let values = entry.values?;
            // Native snapshots can cancel or reorder conflict terms
            // without editing the file or resolving its conflict.
            if tree_values_match(&values.before, &values.after) {
                continue;
            }
            changes.push(ChangedPath {
                path: entry.path.as_internal_file_string().to_owned(),
                kind: kind(values.before.is_absent(), values.after.is_absent()),
            });
        }
        Ok(changes)
    })
}

/// Visits every changed file between `from` and `to` under `matcher` with its
/// materialized Git diff parts and configured context lines.
fn for_each_file_diff(
    repo: &dyn Repo,
    settings: &UserSettings,
    from: &MergedTree,
    to: &MergedTree,
    matcher: &dyn Matcher,
    mut visit: impl FnMut(String, ChangeKind, &GitDiffPart, &GitDiffPart, usize),
) -> Result<(), VcsError> {
    let context: usize = settings.get("diff.git.context")?;
    let options = ConflictMaterializeOptions {
        marker_style: settings.get("ui.conflict-marker-style")?,
        marker_len: None,
        merge: repo.store().merge_options().clone(),
    };
    let store = repo.store();
    block_on(async {
        let mut stream = from.diff(to, matcher);
        while let Some(entry) = stream.next().await {
            let path = entry.path;
            let values = entry.values?;
            if tree_values_match(&values.before, &values.after) {
                continue;
            }
            let name = path.as_internal_file_string().to_owned();
            let change =
                kind(values.before.is_absent(), values.after.is_absent());
            let before = materialize_tree_value(
                store,
                &path,
                values.before,
                from.labels(),
            )
            .await?;
            let after =
                materialize_tree_value(store, &path, values.after, to.labels())
                    .await?;
            let before = git_diff_part(&path, before, &options).await.map_err(
                |source| VcsError::Read {
                    name: name.clone(),
                    source,
                },
            )?;
            let after = git_diff_part(&path, after, &options).await.map_err(
                |source| VcsError::Read {
                    name: name.clone(),
                    source,
                },
            )?;
            visit(name, change, &before, &after, context);
        }
        Ok(())
    })
}

/// The diff from `from` to `to` under `matcher`, as unified diff text
/// with the config's `diff.git.context` lines of context (three by
/// default), and the paths it touches. A conflicted file shows its
/// markers in the config's `ui.conflict-marker-style`, merged with the
/// store's merge options, as `jj diff --git` writes it.
pub(crate) fn unified(
    repo: &dyn Repo,
    settings: &UserSettings,
    from: &MergedTree,
    to: &MergedTree,
    matcher: &dyn Matcher,
) -> Result<(String, Vec<ChangedPath>), VcsError> {
    let mut text = String::new();
    let mut changes = Vec::new();
    for_each_file_diff(
        repo,
        settings,
        from,
        to,
        matcher,
        |name, change, before, after, context| {
            file_diff(&mut text, &name, before, after, context);
            changes.push(ChangedPath {
                path: name,
                kind: change,
            });
        },
    )?;
    Ok((text, changes))
}

/// Collects structured per-file diffs directly during tree iteration so unusual
/// filenames or file contents can never split or corrupt file boundaries and
/// downstream consumers never re-parse unified diff text.
pub(crate) fn unified_files(
    repo: &dyn Repo,
    settings: &UserSettings,
    from: &MergedTree,
    to: &MergedTree,
    matcher: &dyn Matcher,
) -> Result<Vec<FileDiff>, VcsError> {
    let mut files = Vec::new();
    for_each_file_diff(
        repo,
        settings,
        from,
        to,
        matcher,
        |name, change, before, after, context| {
            files.push(structured_file_diff(
                name, change, before, after, context,
            ));
        },
    )?;
    Ok(files)
}

fn structured_file_diff(
    path: String,
    kind: ChangeKind,
    before: &GitDiffPart,
    after: &GitDiffPart,
    context: usize,
) -> FileDiff {
    let old_mode = before.mode.map(|m| m.to_string());
    let new_mode = after.mode.map(|m| m.to_string());
    if before.content.contents == after.content.contents {
        return FileDiff {
            path,
            kind,
            hunks: Vec::new(),
            added: 0,
            removed: 0,
            binary: false,
            old_mode,
            new_mode,
            truncated: false,
        };
    }
    if before.content.is_binary || after.content.is_binary {
        return FileDiff {
            path,
            kind,
            hunks: Vec::new(),
            added: 0,
            removed: 0,
            binary: true,
            old_mode,
            new_mode,
            truncated: false,
        };
    }
    let old = String::from_utf8_lossy(&before.content.contents);
    let new = String::from_utf8_lossy(&after.content.contents);
    let (hunks, added, removed) =
        structured_hunks(&git_lines(&old), &git_lines(&new), context);
    FileDiff {
        path,
        kind,
        hunks,
        added,
        removed,
        binary: false,
        old_mode,
        new_mode,
        truncated: false,
    }
}

fn structured_hunks(
    old: &[&str],
    new: &[&str],
    context: usize,
) -> (Vec<Hunk>, usize, usize) {
    use similar::{ChangeTag, TextDiff, udiff::UnifiedHunkHeader};

    let mut hunks = Vec::new();
    let mut added = 0usize;
    let mut removed = 0usize;
    let diff = TextDiff::from_slices(old, new);
    for group in diff.grouped_ops(context) {
        let header = UnifiedHunkHeader::new(&group).to_string();
        let mut lines = Vec::new();
        for op in &group {
            for change in diff.iter_changes(op) {
                let kind = match change.tag() {
                    ChangeTag::Equal => DiffKind::Context,
                    ChangeTag::Delete => {
                        removed += 1;
                        DiffKind::Removed
                    }
                    ChangeTag::Insert => {
                        added += 1;
                        DiffKind::Added
                    }
                };
                let text = change
                    .value()
                    .strip_suffix('\n')
                    .unwrap_or(change.value())
                    .to_owned();
                lines.push(HunkLine {
                    kind,
                    old: change
                        .old_index()
                        .and_then(|i| u32::try_from(i + 1).ok()),
                    new: change
                        .new_index()
                        .and_then(|i| u32::try_from(i + 1).ok()),
                    text,
                });
            }
        }
        hunks.push(Hunk { header, lines });
    }
    (hunks, added, removed)
}

fn kind(before_absent: bool, after_absent: bool) -> ChangeKind {
    match (before_absent, after_absent) {
        (true, _) => ChangeKind::Added,
        (_, true) => ChangeKind::Removed,
        _ => ChangeKind::Modified,
    }
}

/// Appends one file's diff, as `git diff` writes it, returning `(added, removed)` line counts.
fn file_diff(
    out: &mut String,
    path: &str,
    before: &GitDiffPart,
    after: &GitDiffPart,
    context: usize,
) -> (usize, usize) {
    let a_name = quote_git_path(&format!("a/{path}"));
    let b_name = quote_git_path(&format!("b/{path}"));
    out.push_str(&format!("diff --git {a_name} {b_name}\n"));
    match (before.mode, after.mode) {
        (None, Some(mode)) => {
            out.push_str(&format!("new file mode {mode}\n"));
        }
        (Some(mode), None) => {
            out.push_str(&format!("deleted file mode {mode}\n"));
        }
        (Some(old), Some(new)) if old != new => {
            out.push_str(&format!("old mode {old}\nnew mode {new}\n"));
        }
        _ => {}
    }
    if before.content.contents == after.content.contents {
        return (0, 0);
    }
    let old_name = match before.mode {
        Some(_) => a_name,
        None => "/dev/null".to_owned(),
    };
    let new_name = match after.mode {
        Some(_) => b_name,
        None => "/dev/null".to_owned(),
    };
    if before.content.is_binary || after.content.is_binary {
        out.push_str(&format!(
            "Binary files {old_name} and {new_name} differ\n"
        ));
        return (0, 0);
    }
    let old = String::from_utf8_lossy(&before.content.contents);
    let new = String::from_utf8_lossy(&after.content.contents);
    out.push_str(&format!("--- {old_name}\n+++ {new_name}\n"));
    unified_hunks(out, &git_lines(&old), &git_lines(&new), context)
}

/// `text`'s lines as Git splits them: each ends at `\n`, and the last
/// may end without one. A lone `\r` is part of its line, not an end.
fn git_lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// Appends the hunks from `old` to `new`, with `context` lines of
/// context, returning `(added, removed)` line counts.
/// A line without its `\n` is followed by `\ No newline at end of file`,
/// as Git writes it. `similar`'s own unified diff is not used: it takes
/// a lone `\r` for a line end, so it would split lines Git keeps whole
/// and leave out the marker after a last line that ends in `\r`.
fn unified_hunks(
    out: &mut String,
    old: &[&str],
    new: &[&str],
    context: usize,
) -> (usize, usize) {
    use similar::{ChangeTag, TextDiff, udiff::UnifiedHunkHeader};

    let mut added = 0usize;
    let mut removed = 0usize;
    let diff = TextDiff::from_slices(old, new);
    for group in diff.grouped_ops(context) {
        out.push_str(&format!("{}\n", UnifiedHunkHeader::new(&group)));
        for op in &group {
            for change in diff.iter_changes(op) {
                out.push(match change.tag() {
                    ChangeTag::Equal => ' ',
                    ChangeTag::Delete => {
                        removed += 1;
                        '-'
                    }
                    ChangeTag::Insert => {
                        added += 1;
                        '+'
                    }
                });
                let line = change.value();
                out.push_str(line);
                if !line.ends_with('\n') {
                    out.push_str("\n\\ No newline at end of file\n");
                }
            }
        }
    }
    (added, removed)
}

/// What follows a diff cut to [`MAX_DIFF_BYTES`] in `vcs_show`'s text.
pub(crate) const CUT_NOTICE: &str = "\n[Diff truncated at 50KB. Pass paths \
                                     to see the rest, a few files at a time.]";

fn is_diff_header_line(line: &str) -> bool {
    line.starts_with("diff --git ")
        || line.starts_with("new file mode ")
        || line.starts_with("deleted file mode ")
        || line.starts_with("old mode ")
        || line.starts_with("new mode ")
        || line.starts_with("--- ")
        || line.starts_with("+++ ")
        || line.starts_with("@@ ")
}

/// Returns a bounded page of `text` starting at byte `offset` (snapped down to
/// a UTF-8 char boundary) of at most `limit` bytes (clamped to `1..=MAX_DIFF_BYTES`).
///
/// Prefers cutting at the last `\n` within `limit`, unless no `\n` fits or only
/// diff headers precede a single oversized line (`> limit`), in which case it
/// cuts at `floor_char_boundary(start + limit)` (advancing at least one char)
/// so every page makes forward content progress.
///
/// Returns `(slice, next_offset, total_bytes)`.
pub(crate) fn cut_window(
    text: &str,
    offset: usize,
    limit: usize,
) -> (String, Option<usize>, usize) {
    let total_bytes = text.len();
    let limit = limit.clamp(1, MAX_DIFF_BYTES);
    if offset >= total_bytes {
        return (String::new(), None, total_bytes);
    }
    let start = text.floor_char_boundary(offset);
    let remaining = total_bytes - start;
    if remaining <= limit {
        return (text[start..].to_owned(), None, total_bytes);
    }
    let mut max_end = text.floor_char_boundary(start + limit);
    if max_end == start {
        // Limit is smaller than the single UTF-8 character at `start`: advance
        // one character so pagination always makes forward progress.
        max_end = text.ceil_char_boundary(start + 1);
    }
    let end = match text[start..max_end].rfind('\n') {
        Some(rel) => {
            let line_end = start + rel + 1;
            let next_line_len = text[line_end..]
                .find('\n')
                .map_or(total_bytes - line_end, |pos| pos + 1);
            let only_headers_before_oversized_line = next_line_len > limit
                && text[start..line_end].lines().all(is_diff_header_line);
            if only_headers_before_oversized_line {
                max_end
            } else {
                line_end
            }
        }
        None => max_end,
    };
    let next_offset = (end < total_bytes).then_some(end);
    (text[start..end].to_owned(), next_offset, total_bytes)
}

#[cfg(test)]
mod tests {
    use hegel::generators as gs;

    use super::*;

    type Leaf = Option<(u8, bool, u8)>;

    fn native_terms(terms: &[Leaf]) -> MergedTreeValue {
        use jj_lib::backend::{CopyId, FileId, TreeValue};
        Merge::from_vec(
            terms
                .iter()
                .map(|value| {
                    value.map(|(blob, executable, copy)| TreeValue::File {
                        // Synthetic identities for a pure algebra test; no store reads.
                        id: FileId::new(vec![blob; 20]),
                        executable,
                        copy_id: CopyId::new(vec![copy]),
                    })
                })
                .collect::<Vec<_>>(),
        )
    }

    fn signed_terms(terms: &[Leaf]) -> std::collections::BTreeMap<Leaf, i32> {
        let mut counts = std::collections::BTreeMap::new();
        for (index, value) in terms.iter().enumerate() {
            *counts.entry(*value).or_default() +=
                if index % 2 == 0 { 1 } else { -1 };
        }
        counts.retain(|_, count| *count != 0);
        counts
    }

    /// An independent signed-term map checks native cancellation, including
    /// file presence, executable bits and copy provenance. Reordering adds
    /// or padding with a cancelling pair is not an edit; a new blob is.
    #[hegel::test(test_cases = 200)]
    fn tree_values_match_the_signed_term_model(tc: hegel::TestCase) {
        let leaf = || {
            gs::optional(hegel::tuples!(
                gs::integers::<u8>().max_value(3),
                gs::booleans(),
                gs::integers::<u8>().max_value(2)
            ))
        };
        let sides: usize = tc.draw(gs::integers().max_value(3));
        let before: Vec<Leaf> = tc.draw(
            gs::vecs(leaf())
                .min_size(2 * sides + 1)
                .max_size(2 * sides + 1),
        );
        let other_sides: usize = tc.draw(gs::integers().max_value(3));
        let after: Vec<Leaf> = tc.draw(
            gs::vecs(leaf())
                .min_size(2 * other_sides + 1)
                .max_size(2 * other_sides + 1),
        );
        let pair: Leaf = tc.draw(leaf());
        assert_eq!(
            tree_values_match(&native_terms(&before), &native_terms(&after)),
            signed_terms(&before) == signed_terms(&after)
        );
        let mut padded = before.clone();
        padded.extend([pair, pair]);
        assert!(tree_values_match(
            &native_terms(&before),
            &native_terms(&padded)
        ));
        let mut reordered = padded;
        let last = reordered.len() - 1;
        reordered.swap(0, last); // both are addends, not a role change
        assert!(tree_values_match(
            &native_terms(&before),
            &native_terms(&reordered)
        ));
        let mut changed = before.clone();
        *changed.last_mut().unwrap() = Some((4, false, 0));
        assert!(!tree_values_match(
            &native_terms(&before),
            &native_terms(&changed)
        ));
        // A nontrivial reordered conflict survives even the smallest draws.
        let witness = [Some((0, false, 0)), Some((1, false, 0)), None];
        let swapped = [None, Some((1, false, 0)), Some((0, false, 0))];
        assert!(tree_values_match(
            &native_terms(&witness),
            &native_terms(&swapped)
        ));
        for partner in [None, Some((0, true, 0)), Some((0, false, 1))] {
            assert!(!tree_values_match(
                &native_terms(&[Some((0, false, 0))]),
                &native_terms(&[partner])
            ));
        }
    }

    /// Text around [`MAX_DIFF_BYTES`] long: runs of one character, some
    /// of them several bytes wide, each maybe ending a line. Long runs
    /// make lines far longer than the limit as well as short ones. Or
    /// text right at the limit (see [`at_the_limit`]), which runs almost
    /// never reach.
    #[hegel::composite]
    fn text(tc: &hegel::TestCase) -> String {
        if tc.draw(gs::weighted_booleans(0.3)) {
            return tc.draw(at_the_limit());
        }
        let runs: Vec<(char, usize, bool)> = tc.draw(
            gs::vecs(hegel::tuples!(
                gs::sampled_from(vec!['a', 'é', '€', '😀']),
                gs::integers::<usize>().max_value(MAX_DIFF_BYTES / 2),
                gs::booleans(),
            ))
            .max_size(8),
        );
        let mut text = String::new();
        for (c, count, newline) in runs {
            text.extend(std::iter::repeat_n(c, count / c.len_utf8()));
            if newline {
                text.push('\n');
            }
        }
        text
    }

    /// Text within two bytes of [`MAX_DIFF_BYTES`] long, with line ends
    /// just before, at and just past the limit, and a three-byte
    /// character that may straddle it.
    #[hegel::composite]
    fn at_the_limit(tc: &hegel::TestCase) -> String {
        let len =
            MAX_DIFF_BYTES - 2 + tc.draw(gs::integers::<usize>().max_value(4));
        let mut bytes = vec![b'a'; len];
        let near = || {
            hegel::one_of!(
                gs::sampled_from(vec![
                    MAX_DIFF_BYTES - 2,
                    MAX_DIFF_BYTES - 1,
                    MAX_DIFF_BYTES,
                    MAX_DIFF_BYTES + 1,
                ]),
                gs::integers::<usize>().max_value(len - 1),
            )
        };
        if let Some(at) =
            tc.draw(gs::optional(near())).filter(|at| at + 3 <= len)
        {
            bytes[at..at + 3].copy_from_slice("€".as_bytes());
        }
        for at in tc.draw(gs::vecs(near()).max_size(2)) {
            if at < len && bytes[at].is_ascii() {
                bytes[at] = b'\n';
            }
        }
        String::from_utf8(bytes).expect("ASCII around a whole character")
    }

    fn part(mode: Option<&'static str>, text: &str) -> GitDiffPart {
        use jj_lib::diff_presentation::FileContent;
        GitDiffPart {
            mode,
            hash: String::new(),
            content: FileContent {
                is_binary: false,
                contents: text.as_bytes().to_vec().into(),
            },
        }
    }

    /// Text of lines that look like a diff's own: signs, a hunk header,
    /// a file header, `\r` before a line end, and a last line that may
    /// have no end.
    #[hegel::composite]
    fn content(tc: &hegel::TestCase) -> String {
        let lines: Vec<(&str, &str)> = tc.draw(
            gs::vecs(hegel::tuples!(
                gs::sampled_from(vec![
                    "a",
                    "b",
                    "",
                    "+",
                    "-",
                    "-- c",
                    " ",
                    "\\",
                    "@@ -1 +1 @@",
                    "diff --git a/x b/x",
                ]),
                gs::sampled_from(vec!["\n", "\r\n", "\r", ""]),
            ))
            .max_size(8),
        );
        lines
            .iter()
            .map(|(line, end)| format!("{line}{end}"))
            .collect()
    }

    /// A diff the tool writes, read back by the card's parser
    /// (`crate::ui::change_diff::parse_files`), is the diff written:
    /// one file under its own path, of its kind, whose hunks, applied to
    /// the old text, give the new one, each line under its own numbers,
    /// and whose counts are its added and removed lines.
    /// Generator: paths with ` b/` and spaces in them, an added, removed
    /// or changed file, and text built of lines that look like a diff's
    /// own, some ending in `\r`.
    #[hegel::test]
    fn a_diff_parsed_back_is_the_diff_written(tc: hegel::TestCase) {
        use crate::ui::change_diff::parse_files;
        let path: Vec<&str> = tc.draw(
            gs::vecs(gs::sampled_from(vec![
                "plan",
                " b/",
                "x.md",
                " ",
                "é",
                "日本語",
                "\n",
                "\r",
                "\t",
                "\"",
                "\\",
            ]))
            .min_size(1)
            .max_size(4),
        );
        let path = path.concat();
        let (old_mode, new_mode) = tc.draw(gs::sampled_from(vec![
            (Some("100644"), Some("100644")),
            (Some("100644"), Some("100755")),
            (Some("100644"), Some("120000")),
            (None, Some("100644")),
            (Some("100644"), None),
        ]));
        let old = match old_mode {
            Some(_) => tc.draw(content()),
            None => String::new(),
        };
        let new = match new_mode {
            Some(_) => tc.draw(content()),
            None => String::new(),
        };
        let context: usize = tc.draw(gs::integers().max_value(3));
        let mut text = String::new();
        let (counted_added, counted_removed) = file_diff(
            &mut text,
            &path,
            &part(old_mode, &old),
            &part(new_mode, &new),
            context,
        );
        let files = parse_files(&text);
        let [file] = files.as_slice() else {
            panic!("one file in {text:?}: {files:?}");
        };
        assert_eq!(file.path, path);
        let kind = kind(old_mode.is_none(), new_mode.is_none());
        assert_eq!(file.kind, kind);
        let lines_of = |text: &str| -> Vec<String> {
            git_lines(text)
                .into_iter()
                .map(|line| line.strip_suffix('\n').unwrap_or(line).to_owned())
                .collect()
        };
        let (old, new) = (lines_of(&old), lines_of(&new));
        // The hunks applied to the old lines, those between them kept.
        let mut applied: Vec<String> = Vec::new();
        let mut next = 1;
        let (mut added, mut removed) = (0, 0);
        for line in file.hunks.iter().flat_map(|hunk| &hunk.lines) {
            if let Some(number) = line.old {
                let at = number as usize;
                assert_eq!(old[at - 1], line.text, "old line {number}");
                applied.extend_from_slice(&old[next - 1..at - 1]);
                next = at + 1;
            } else if let Some(number) = line.new {
                // An added line first in its hunk: the old lines before
                // the hunk come first.
                while applied.len() + 1 < number as usize {
                    applied.push(old[next - 1].clone());
                    next += 1;
                }
            }
            if let Some(number) = line.new {
                assert_eq!(new[number as usize - 1], line.text);
                applied.push(line.text.clone());
                assert_eq!(applied.len(), number as usize, "new line");
            }
            match (line.old, line.new) {
                (None, _) => added += 1,
                (_, None) => removed += 1,
                _ => {}
            }
        }
        applied.extend_from_slice(&old[next - 1..]);
        assert_eq!(applied, new);
        assert_eq!((file.added, file.removed), (added, removed));
        assert_eq!((counted_added, counted_removed), (added, removed));
    }

    #[test]
    fn git_apply_stat_accepts_quoted_unusual_filenames() {
        use std::{
            io::Write as _,
            process::{Command, Stdio},
        };

        let mut diff_text = String::new();
        let names = [
            "line\nbreak.txt",
            "tab\tname.txt",
            "back\\slash.txt",
            "quote\"name.txt",
            "café\nuni.txt",
        ];
        for name in names {
            file_diff(
                &mut diff_text,
                name,
                &part(None, ""),
                &part(Some("100644"), "hello\n"),
                3,
            );
        }

        let mut child = Command::new("git")
            .args(["apply", "--stat"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn git apply --stat");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(diff_text.as_bytes())
            .unwrap();
        let output = child.wait_with_output().expect("wait git apply --stat");
        assert!(
            output.status.success(),
            "git apply --stat failed: {}\ndiff:\n{diff_text}",
            String::from_utf8_lossy(&output.stderr)
        );
        let parsed = crate::ui::change_diff::parse_files(&diff_text);
        let parsed_paths: Vec<&str> =
            parsed.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(parsed_paths, names);
    }

    /// Paging through `cut_window` from `offset = 0` until `next_offset` is
    /// `None` always makes forward progress and reconstructs the original text
    /// byte-for-byte, including >50 KiB single lines and multibyte UTF-8.
    #[hegel::test(test_cases = 250)]
    fn cut_window_reconstructs_full_text_byte_for_byte(tc: hegel::TestCase) {
        let text = tc.draw(text());
        let limit = tc.draw(hegel::one_of!(
            gs::just(MAX_DIFF_BYTES),
            gs::integers::<usize>().min_value(1).max_value(128),
            gs::integers::<usize>()
                .min_value(1024)
                .max_value(MAX_DIFF_BYTES),
        ));
        let mut rebuilt = String::new();
        let mut offset = 0usize;
        let mut pages = 0usize;
        loop {
            let (page, next, total) = cut_window(&text, offset, limit);
            assert_eq!(total, text.len());
            assert!(
                page.len() <= limit.max(4),
                "page exceeded limit: {} > {limit}",
                page.len()
            );
            rebuilt.push_str(&page);
            pages += 1;
            assert!(pages <= text.len() + 1, "pagination must terminate");
            match next {
                Some(next_offset) => {
                    assert!(
                        next_offset > offset,
                        "every page must advance: {next_offset} <= {offset}"
                    );
                    assert!(text.is_char_boundary(next_offset));
                    offset = next_offset;
                }
                None => break,
            }
        }
        assert_eq!(rebuilt, text);
    }
}
