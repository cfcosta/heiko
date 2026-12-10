//! Syntax-highlighted, line-numbered unified and multi-file diff views in Rune
//! built on [`crate::theme::Theme`] and [`heiko_ui_data::diff`] (ADR 0055, ADR 0057).

use std::ops::Range;

pub use heiko_ui_data::diff::*;
use heiko_ui_data::syntax::{self, Lang};
use rune::{Color, El, Span, col, el, rich, row, text};

use crate::{
    pieces::change_counts,
    theme::{
        Theme,
        Type,
        Weight,
        radius,
        size,
        sp,
        text_style,
        text_style_weighted,
    },
};

/// Splits a display path on its last `'/'` into `(dir_prefix, basename)`.
///
/// Used across narrow diff cards and Workspace file rows so the final filename
/// stays distinguishable instead of disappearing behind a truncated directory
/// prefix.
pub fn split_display_path(path: &str) -> (Option<&str>, &str) {
    if path.is_empty() {
        return (None, "(unnamed file)");
    }
    match path.rsplit_once('/') {
        Some((dir, file)) if !file.is_empty() => (Some(dir), file),
        _ => (None, path),
    }
}

/// Renders a file path with its `basename` prioritized first and only the
/// directory prefix truncated on narrow viewports (preserving any leading
/// repository name in `dir_prefix`).
pub fn path_label(path: &str, primary_color: Color, t: &Theme) -> El {
    let (dir, basename) = split_display_path(path);
    let mut line = row().grow(1.0).min_w(0.0).center_y().gap(sp(1.5)).child(
        text(basename.to_owned())
            .font(text_style_weighted(
                Type::CODE.leading(1.0),
                Weight::SEMIBOLD,
            ))
            .color(primary_color)
            .selectable(true)
            .truncate()
            .shrink_by(0.01)
            .min_w(0.0),
    );
    if let Some(dir) = dir {
        line = line.child(
            text(dir.to_owned())
                .font(text_style(Type::CODE.leading(1.0)))
                .color(t.dim)
                .selectable(true)
                .truncate()
                .grow(1.0)
                .shrink_by(100.0)
                .min_w(0.0),
        );
    }
    line
}

/// Maximum number of diff lines rendered in a single diff view so huge
/// patches stay responsive on desktop and phone.
pub const MAX_DIFF_LINES: usize = 500;

/// One file section in a [`multi_file_diff`] view, with optional right-hand
/// attribution text (for example, an owning run label) paired with `+A −R` counts.
#[derive(Debug, Clone, Copy)]
pub struct DiffFileView<'a> {
    pub file: &'a FileDiff,
    pub attribution: Option<&'a str>,
}

impl<'a> DiffFileView<'a> {
    /// Wraps a [`FileDiff`] without extra attribution text.
    pub const fn new(file: &'a FileDiff) -> Self {
        Self {
            file,
            attribution: None,
        }
    }

    /// Wraps a [`FileDiff`] with right-hand attribution text (e.g. run name).
    pub const fn with_attribution(
        file: &'a FileDiff,
        attribution: &'a str,
    ) -> Self {
        Self {
            file,
            attribution: Some(attribution),
        }
    }
}

/// Renders one [`FileDiff`] card with file header, change kind letter, optional
/// attribution, `+added −removed` counts, hunk headers (`@@ ... @@`), line
/// numbers, `+`/`−` gutters, and syntax highlighting.
pub fn file_diff_card(entry: DiffFileView<'_>, t: &Theme) -> El {
    let mut budget = MAX_DIFF_LINES;
    let (card, omitted) = render_file_card(entry, &mut budget, t);
    if omitted == 0 {
        card
    } else {
        col()
            .w_full()
            .min_w(0.0)
            .gap(sp(1.5))
            .child(card)
            .child(omitted_lines_note(omitted, t))
    }
}

/// Renders a multi-file diff stack from [`DiffFileView`] entries sharing a
/// bounded line budget ([`MAX_DIFF_LINES`]).
pub fn multi_file_diff(files: &[DiffFileView<'_>], t: &Theme) -> El {
    if files.is_empty() {
        return row()
            .w_full()
            .min_w(0.0)
            .px(sp(3.0))
            .py(sp(2.5))
            .fill(t.well)
            .border(size::LINE, t.border)
            .radius(radius::BOX)
            .child(
                text("No file changes.")
                    .font(text_style(Type::CODE))
                    .color(t.dim),
            );
    }
    let mut budget = MAX_DIFF_LINES;
    let mut total_omitted = 0usize;
    let mut cards = Vec::with_capacity(files.len());
    for &entry in files {
        let (card, omitted) = render_file_card(entry, &mut budget, t);
        total_omitted += omitted;
        cards.push(card);
    }
    if total_omitted > 0 {
        cards.push(omitted_lines_note(total_omitted, t));
    }
    col().w_full().min_w(0.0).gap(sp(2.5)).children(cards)
}

/// Renders a multi-file diff stack from plain [`FileDiff`] slices.
pub fn file_diffs(files: &[FileDiff], t: &Theme) -> El {
    let views: Vec<DiffFileView<'_>> =
        files.iter().map(DiffFileView::new).collect();
    multi_file_diff(&views, t)
}

/// Renders unified diff text with line numbers, hunk headers (`@@ ... @@`),
/// `+`/`−` gutters, washes, and optional syntax highlighting.
///
/// Multi-file diffs (or diffs carrying explicit `diff --git` / `---`/`+++`
/// file headers) render each file under its own header; single-file hunk
/// streams (such as [`FileDiff::unified`]) render directly in a dark well
/// using `path` for syntax language detection.
pub fn unified_diff(diff_text: &str, path: Option<&str>, t: &Theme) -> El {
    let files = parse_files(diff_text);
    if files.len() > 1 || files.first().is_some_and(|f| !f.path.is_empty()) {
        return file_diffs(&files, t);
    }

    let lang = path.and_then(Lang::of_path);
    let mut budget = MAX_DIFF_LINES;
    let hunks = files
        .first()
        .map(|f| f.hunks.as_slice())
        .unwrap_or_default();
    let (mut rows, omitted) = render_hunk_rows(hunks, lang, &mut budget, t);
    if omitted > 0 {
        rows.push(
            row()
                .w_full()
                .min_w(0.0)
                .px(sp(2.5))
                .py(sp(1.0))
                .border_sides([size::LINE, 0.0, 0.0, 0.0], t.hairline)
                .child(omitted_lines_text(omitted, t)),
        );
    }
    col()
        .w_full()
        .min_w(0.0)
        .py(if rows.is_empty() { sp(1.5) } else { 0.0 })
        .fill(t.well)
        .border(size::LINE, t.border)
        .radius(radius::BOX)
        .clip_rounded(radius::BOX)
        .children(rows)
}

fn render_file_card(
    entry: DiffFileView<'_>,
    budget: &mut usize,
    t: &Theme,
) -> (El, usize) {
    let file = entry.file;
    let kind_color = match file.kind {
        ChangeKind::Added => t.added_text,
        ChangeKind::Removed => t.red,
        ChangeKind::Modified => t.text_soft,
    };
    let display_path = if file.path.is_empty() {
        "(unnamed file)"
    } else {
        file.path.as_str()
    };

    let mut right = row().center_y().gap(sp(2.0)).shrink();
    if let Some(attr) = entry.attribution.filter(|s| !s.is_empty()) {
        right = right.child(
            text(attr.to_owned())
                .font(text_style(Type::CAPTION))
                .color(t.dim)
                .truncate()
                .shrink(),
        );
    }
    if file.binary {
        right = right.child(
            text("binary")
                .font(text_style(Type::CAPTION))
                .color(t.dim)
                .shrink(),
        );
    } else if file.added > 0 || file.removed > 0 {
        right = right.child(change_counts(file.added, file.removed, t));
    }

    let head = row()
        .w_full()
        .min_w(0.0)
        .center_y()
        .gap(sp(2.0))
        .min_h(size::FILE_HEAD)
        .px(sp(3.0))
        .py(sp(1.0))
        .fill(t.raised)
        .border_sides([0.0, 0.0, size::LINE, 0.0], t.border)
        .child(
            text(file.kind.letter().to_string())
                .font(text_style(Type::CODE))
                .color(kind_color)
                .shrink_by(0.0),
        )
        .child(path_label(display_path, t.text_soft, t))
        .child(right);

    let meta = file.metadata_summary();
    let (body_rows, omitted) = if file.binary {
        let mut rows = Vec::new();
        if let Some(meta) = meta {
            rows.push(quiet_well_row(&meta, t));
        }
        rows.push(quiet_well_row("Binary file.", t));
        (rows, 0)
    } else if file.hunks.is_empty() {
        let label = meta.as_deref().unwrap_or("No line changes.");
        (vec![quiet_well_row(label, t)], 0)
    } else {
        let lang = Lang::of_path(&file.path);
        let (mut rows, omitted) =
            render_hunk_rows(&file.hunks, lang, budget, t);
        if let Some(meta) = meta {
            rows.insert(0, quiet_well_row(&meta, t));
        }
        (rows, omitted)
    };

    let card = col()
        .w_full()
        .min_w(0.0)
        .fill(t.well)
        .border(size::LINE, t.border)
        .radius(radius::BOX)
        .clip_rounded(radius::BOX)
        .child(head)
        .children(body_rows);
    (card, omitted)
}

fn quiet_well_row(message: &str, t: &Theme) -> El {
    row()
        .w_full()
        .min_w(0.0)
        .px(sp(3.0))
        .py(sp(2.0))
        .child(text(message).font(text_style(Type::CODE)).color(t.dim))
}

fn render_hunk_rows(
    hunks: &[Hunk],
    lang: Option<Lang>,
    budget: &mut usize,
    t: &Theme,
) -> (Vec<El>, usize) {
    let mut rows = Vec::new();
    let mut omitted = 0usize;

    for (hunk_idx, hunk) in hunks.iter().enumerate() {
        if *budget == 0 {
            omitted += hunk.lines.len();
            continue;
        }
        if !hunk.header.is_empty() {
            let top_border = if hunk_idx == 0 { 0.0 } else { size::LINE };
            rows.push(
                row()
                    .w_full()
                    .min_w(0.0)
                    .px(sp(2.5))
                    .py(sp(0.75))
                    .fill(t.card)
                    .border_sides(
                        [top_border, 0.0, size::LINE, 0.0],
                        t.hairline,
                    )
                    .child(
                        el().grow(1.0).min_w(0.0).child(
                            text(hunk.header.clone())
                                .font(text_style(Type::CODE))
                                .color(t.dim)
                                .selectable(true)
                                .wrap_anywhere()
                                .shrink(),
                        ),
                    ),
            );
        }

        let take_n = hunk.lines.len().min(*budget);
        omitted += hunk.lines.len() - take_n;
        *budget -= take_n;
        if take_n == 0 {
            continue;
        }

        let highlights = lang.map(|l| {
            let mut joined = String::new();
            for (i, line) in hunk.lines.iter().take(take_n).enumerate() {
                if i > 0 {
                    joined.push('\n');
                }
                joined.push_str(&line.text);
            }
            syntax::highlight_cached(l, &joined)
        });

        let mut offset = 0usize;
        for line in hunk.lines.iter().take(take_n) {
            let line_end = offset + line.text.len();
            let spans = highlights
                .as_deref()
                .filter(|_| !line.text.is_empty())
                .map(|hl| spans_for_slice(hl, offset..line_end, &line.text, t))
                .unwrap_or_default();
            rows.push(render_diff_line(line, spans, t));
            offset = line_end + 1;
        }
    }

    (rows, omitted)
}

fn render_diff_line(line: &HunkLine, spans: Vec<Span>, t: &Theme) -> El {
    let (wash, sign, sign_color, text_color, number) = match line.kind {
        DiffKind::Added => {
            (Some(t.added_wash), "+", t.added_text, t.text, line.new)
        }
        DiffKind::Removed => (
            Some(t.removed_wash),
            "\u{2212}",
            t.removed_text,
            t.text_soft,
            line.old,
        ),
        DiffKind::Context => (None, " ", t.dim, t.muted, line.new.or(line.old)),
    };
    let num_label = match number.filter(|&n| n > 0) {
        Some(n) => format!("{n:>4}"),
        None => "    ".to_owned(),
    };
    let code_font = text_style(Type::CODE);
    let code_el = if spans.is_empty() {
        text(line.text.clone())
            .font(code_font)
            .color(text_color)
            .selectable(true)
            .wrap_anywhere()
            .shrink()
    } else {
        rich(line.text.clone(), spans)
            .font(code_font)
            .color(text_color)
            .selectable(true)
            .wrap_anywhere()
            .shrink()
    };

    let mut line_row = row()
        .w_full()
        .min_w(0.0)
        .px(sp(2.0))
        .py(sp(0.25))
        .gap(sp(1.5))
        .items_start()
        .child(
            text(num_label)
                .font(text_style(Type::NUM))
                .color(t.dim)
                .shrink(),
        )
        .child(text(sign).font(code_font).color(sign_color).shrink())
        .child(el().grow(1.0).min_w(0.0).child(code_el));
    if let Some(bg) = wash {
        line_row = line_row.fill(bg);
    }
    line_row
}

fn omitted_lines_text(omitted: usize, t: &Theme) -> El {
    let noun = if omitted == 1 { "line" } else { "lines" };
    text(format!("+ {omitted} more {noun}"))
        .font(text_style(Type::CAPTION))
        .color(t.dim)
}

fn omitted_lines_note(omitted: usize, t: &Theme) -> El {
    row()
        .w_full()
        .min_w(0.0)
        .px(sp(2.5))
        .child(omitted_lines_text(omitted, t))
}

fn spans_for_slice(
    highlights: &[(Range<usize>, syntax::Kind)],
    slice: Range<usize>,
    line_text: &str,
    t: &Theme,
) -> Vec<Span> {
    let mut out = Vec::new();
    for (range, kind) in highlights {
        if range.end <= slice.start {
            continue;
        }
        if range.start >= slice.end {
            break;
        }
        let start = range.start.max(slice.start) - slice.start;
        let end = range.end.min(slice.end) - slice.start;
        if start < end
            && line_text.is_char_boundary(start)
            && line_text.is_char_boundary(end)
        {
            out.push(Span::new(start, end).color(t.syntax.color(*kind)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::split_display_path;

    #[test]
    fn split_display_path_preserves_basename_and_directory_prefix() {
        assert_eq!(
            split_display_path(
                "heiko-agent/crates/heiko-ai/src/retry_policy.rs"
            ),
            (Some("heiko-agent/crates/heiko-ai/src"), "retry_policy.rs")
        );
        assert_eq!(
            split_display_path("heiko-plugins/src/lib.rs"),
            (Some("heiko-plugins/src"), "lib.rs")
        );
        assert_eq!(split_display_path("Cargo.toml"), (None, "Cargo.toml"));
        assert_eq!(split_display_path(""), (None, "(unnamed file)"));
    }
}
