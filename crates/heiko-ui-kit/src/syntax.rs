//! Syntax highlighting as GPUI draws it: the parts
//! [`heiko_ui_data::syntax`] finds in a text, in the colors of the
//! theme's [`SyntaxLook`].
//!
//! A language comes from a file's extension or a fenced block's tag.
//! Text in no language this knows, or too long to be worth it, gets no
//! spans and stays plain.

use std::ops::Range;

use gpui::{Hsla, TextRun};
pub use heiko_ui_data::syntax::{
    Kind,
    Lang,
    Lines,
    MAX_BYTES,
    Spans,
    highlight,
    highlight_cached,
    highlight_lines,
};

use crate::theme::SyntaxLook;

/// `text` as an element: in its parts' colors when it has them, else
/// plainly in `plain`. It can be selected inside a
/// [`crate::select::selection_scope`].
pub fn styled(
    text: &str,
    parts: Option<&[(Range<usize>, Kind)]>,
    plain: Hsla,
    look: &SyntaxLook,
) -> gpui::AnyElement {
    use gpui::IntoElement as _;
    match parts.filter(|parts| !parts.is_empty() && !text.is_empty()) {
        Some(parts) => crate::select::selectable(
            gpui::StyledText::new(text.to_owned())
                .with_runs(runs(text, parts, plain, look)),
        )
        .into_any_element(),
        None => {
            crate::select::selectable(gpui::StyledText::new(text.to_owned()))
                .into_any_element()
        }
    }
}

/// Runs over all of `text` in the monospace face: the highlighted parts
/// in their kind's color, the rest in `plain`.
pub fn runs(
    text: &str,
    spans: &[(Range<usize>, Kind)],
    plain: Hsla,
    look: &SyntaxLook,
) -> Vec<TextRun> {
    let run = |len: usize, kind: Option<Kind>| {
        TextRun {
            len,
            // No italic comments: the bundled mono face has none.
            font: crate::theme::mono_font(),
            color: kind.map_or(plain, |kind| look.color(kind)),
            background_color: None,
            underline: None,
            strikethrough: None,
        }
    };
    let mut out = Vec::new();
    let mut at = 0;
    for (range, kind) in spans {
        let range =
            range.start.max(at).min(text.len())..range.end.min(text.len());
        if range.start >= range.end {
            continue;
        }
        if range.start > at {
            out.push(run(range.start - at, None));
        }
        out.push(run(range.len(), Some(*kind)));
        at = range.end;
    }
    if at < text.len() {
        out.push(run(text.len() - at, None));
    }
    out
}
