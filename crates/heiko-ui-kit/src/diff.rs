//! A diff's lines: read from a unified diff, counted, and drawn.

use gpui::{Div, div, prelude::*, rems};
pub use heiko_ui_data::diff::{
    DiffKind,
    DiffLine,
    SQUARES,
    counts,
    line_numbers,
    parse,
    squares,
    stat,
};

use crate::{
    syntax::{self, Lang},
    theme::{Design as _, MONO, Theme, Type, sp},
};

/// How strongly unchanged lines around a change are colored.
pub const CONTEXT_OPACITY: f32 = 0.7;

/// Each diff line's highlighted parts. The old side (context and
/// removed lines) and the new side (context and added lines) are each
/// parsed as code of their own, so a line is colored as it reads in
/// its version of the file.
pub fn colors(lines: &[(DiffKind, &str)], lang: Lang) -> syntax::Lines {
    let side = |drop: DiffKind| {
        let texts: Vec<&str> = lines
            .iter()
            .filter(|(kind, _)| *kind != drop)
            .map(|(_, text)| *text)
            .collect();
        syntax::highlight_lines(lang, &texts).into_iter()
    };
    let (mut old, mut new) = (side(DiffKind::Added), side(DiffKind::Removed));
    lines
        .iter()
        .map(|(kind, _)| {
            match kind {
                DiffKind::Removed => old.next(),
                DiffKind::Added => new.next(),
                DiffKind::Context => {
                    old.next();
                    new.next()
                }
            }
            .unwrap_or_default()
        })
        .collect()
}

/// The lines, each a band across: added ones on green, removed ones on
/// red.
pub fn view(lines: &[DiffLine], lang: Option<Lang>, t: &Theme) -> Div {
    numbered(lines, None, lang, t)
}

/// [`view`], each line after its number in `numbers` ([`line_numbers`]),
/// muted.
pub fn numbered(
    lines: &[DiffLine],
    numbers: Option<&[u32]>,
    lang: Option<Lang>,
    t: &Theme,
) -> Div {
    let colors = lang.map(|lang| {
        colors(
            &lines
                .iter()
                .map(|line| (line.kind, line.text.as_str()))
                .collect::<Vec<_>>(),
            lang,
        )
    });
    let context = t.syntax.faded(CONTEXT_OPACITY);
    // The widest number's digits, so the code lines up.
    let digits = numbers
        .and_then(|numbers| numbers.iter().max())
        .map_or(0, |widest| widest.to_string().len());
    div()
        .w_full()
        .flex()
        .flex_col()
        .py(sp(2.))
        .bg(t.card)
        .font_family(MONO)
        .typeset(Type::CAPTION)
        .line_height(rems(1.25))
        .children(lines.iter().enumerate().map(|(i, line)| {
            let (color, bg) = match line.kind {
                DiffKind::Added => (t.added_text, Some(t.green.opacity(0.12))),
                DiffKind::Removed => {
                    (t.removed_text, Some(t.red.opacity(0.12)))
                }
                DiffKind::Context => (t.text_soft, None),
            };
            let number =
                numbers.and_then(|numbers| numbers.get(i)).map(|number| {
                    div()
                        .flex_shrink_0()
                        .pr(sp(3.))
                        .text_color(t.dim)
                        .child(format!("{number:>digits$}"))
                });
            div()
                .w_full()
                .px(sp(3.5))
                .text_color(color)
                .whitespace_nowrap()
                .overflow_hidden()
                .when_some(bg, |row, bg| row.bg(bg))
                .flex()
                .children(number)
                .child(syntax::styled(
                    &line.text,
                    colors.as_ref().map(|colors| colors[i].as_slice()),
                    color,
                    if line.kind == DiffKind::Context {
                        &context
                    } else {
                        &t.syntax
                    },
                ))
        }))
}
