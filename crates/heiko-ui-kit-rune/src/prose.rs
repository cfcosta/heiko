//! Markdown and inline-markup prose rendering for Rune.
//!
//! Renders [`heiko_ui_data::markdown`] blocks (paragraphs, headings, fenced
//! code with tree-sitter syntax highlighting via [`heiko_ui_data::syntax`],
//! GFM tables, lists, blockquotes, rules) into selectable Rune [`El`] trees.

use heiko_ui_data::markdown::{self, Block, Inline};
use rune::{Color, El, Link, Span, Tx, col, rich};

use crate::{
    components::{code_block, list_item, md_heading, quote, rule, table},
    theme::{Theme, Type, Weight, sp, text_style},
};

/// Renders full GFM markdown into a vertical stack of selectable Rune elements.
pub fn markdown(text: &str, color: Color, t: &Theme) -> El {
    let parsed = markdown::blocks(text);
    markdown_blocks(&parsed, color, t)
}

/// Renders pre-parsed [`Block`]s into a vertical stack of selectable Rune elements.
pub fn markdown_blocks(blocks: &[Block], color: Color, t: &Theme) -> El {
    col()
        .w_full()
        .min_w(0.0)
        .gap(sp(3.0))
        .children(draw_blocks(blocks, color, t, None))
}

/// Renders full GFM markdown with a link click callback `on_link`.
pub fn markdown_with_on_link<S: 'static>(
    text: &str,
    color: Color,
    t: &Theme,
    on_link: impl Fn(&mut S, &str, &mut Tx) + Clone + 'static,
) -> El {
    let parsed = markdown::blocks(text);
    let handler: LinkAttach = Box::new(move |el| {
        let cb = on_link.clone();
        el.on_link(move |s: &mut S, url, tx| cb(s, url, tx))
    });
    col().w_full().min_w(0.0).gap(sp(3.0)).children(draw_blocks(
        &parsed,
        color,
        t,
        Some(&handler),
    ))
}

type LinkAttach = Box<dyn Fn(El) -> El>;

fn draw_blocks(
    blocks: &[Block],
    color: Color,
    t: &Theme,
    attach_link: Option<&LinkAttach>,
) -> Vec<El> {
    blocks
        .iter()
        .map(|block| match block {
            Block::Paragraph(inline) => {
                inline_el(inline, Type::PROSE, color, t, attach_link)
            }
            Block::Heading(level, inline) => {
                let heading_ty = match level {
                    1 => Type {
                        weight: Some(Weight::SEMIBOLD),
                        ..Type::HEADING
                    },
                    2 => Type {
                        weight: Some(Weight::SEMIBOLD),
                        ..Type::SUBTITLE
                    },
                    _ => Type {
                        weight: Some(Weight::SEMIBOLD),
                        ..Type::BODY
                    },
                };
                md_heading(
                    *level,
                    inline_el(inline, heading_ty, t.text, t, attach_link),
                    t,
                )
            }
            Block::Code { lang, text } => code_block(lang.as_deref(), text, t),
            Block::List { start, items } => {
                col().w_full().min_w(0.0).gap(sp(1.5)).children(
                    items.iter().enumerate().map(|(k, item)| {
                        let marker = match start {
                            Some(first) => format!("{}.", first + k as u64),
                            None => "\u{2022}".to_owned(),
                        };
                        list_item(
                            marker,
                            draw_blocks(item, color, t, attach_link),
                            t,
                        )
                    }),
                )
            }
            Block::Quote(quoted) => {
                quote(draw_blocks(quoted, t.muted, t, attach_link), t)
            }
            Block::Table { align, head, rows } => {
                let head_cells = head
                    .iter()
                    .map(|cell| {
                        inline_el(cell, Type::LABEL, t.dim, t, attach_link)
                    })
                    .collect();
                let body_rows = rows
                    .iter()
                    .map(|r| {
                        r.iter()
                            .map(|cell| {
                                inline_el(
                                    cell,
                                    Type::SMALL,
                                    color,
                                    t,
                                    attach_link,
                                )
                            })
                            .collect()
                    })
                    .collect();
                table(align, head_cells, body_rows, t)
            }
            Block::Rule => rule(t),
        })
        .collect()
}

/// Renders an [`Inline`] slice as one selectable, wrapping Rune [`rich`] element.
pub fn inline_el(
    inline: &Inline,
    ty: Type,
    color: Color,
    t: &Theme,
    attach_link: Option<&LinkAttach>,
) -> El {
    let mut content = String::new();
    let mut spans = Vec::new();
    let mut links: Vec<(std::ops::Range<usize>, String)> = Vec::new();

    for span in inline {
        let start = content.len();
        content.push_str(&span.text);
        let end = content.len();
        if start == end {
            continue;
        }
        let mut s = Span::new(start, end);
        if span.bold {
            s = s.weight(Weight::SEMIBOLD.0);
        }
        if span.italic {
            s = s.italic();
        }
        if span.code {
            s = s.mono();
        }
        let tint = if span.link.is_some() {
            t.roles.link
        } else if span.code {
            t.roles.code
        } else if span.bold {
            t.text
        } else {
            color
        };
        s = s.color(tint);
        if span.link.is_some() {
            s = s.underline(t.blue);
        }
        spans.push(s);
        if let Some(url) = &span.link {
            links.push((start..end, url.clone()));
        }
    }

    let mut el = rich(content, spans)
        .font(text_style(ty))
        .color(color)
        .selectable(true)
        .w_full()
        .min_w(0.0);

    let has_links = !links.is_empty();
    for (range, url) in links {
        el = el.link(Link::new(range, url));
    }
    if has_links && let Some(attach) = attach_link {
        el = attach(el);
    }
    el
}

/// Prose with inline `` `code` `` (in mono cyan) and `**bold**` spans.
pub fn rich_prose(text: &str, color: Color, t: &Theme) -> El {
    marked_prose(text, color, true, t)
}

/// Prose where `` `code` `` keeps the surrounding ink in mono (paths/names in a sentence).
pub fn prose(text: &str, color: Color, t: &Theme) -> El {
    marked_prose(text, color, false, t)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    Plain,
    Bold,
    Code,
}

fn split_marks(text: &str) -> Vec<(String, Mark)> {
    let mut out = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    loop {
        let code = rest.find('`');
        let bold = rest.find("**");
        let (at, mark, close) = match (code, bold) {
            (Some(c), Some(b)) if b < c => (b, Mark::Bold, "**"),
            (Some(c), _) => (c, Mark::Code, "`"),
            (None, Some(b)) => (b, Mark::Bold, "**"),
            (None, None) => break,
        };
        let inner = &rest[at + close.len()..];
        let Some(end) = inner.find(close) else {
            plain.push_str(&rest[..at + close.len()]);
            rest = inner;
            continue;
        };
        plain.push_str(&rest[..at]);
        if !plain.is_empty() {
            out.push((std::mem::take(&mut plain), Mark::Plain));
        }
        out.push((inner[..end].to_owned(), mark));
        rest = &inner[end + close.len()..];
    }
    plain.push_str(rest);
    if !plain.is_empty() {
        out.push((plain, Mark::Plain));
    }
    out
}

fn marked_prose(text: &str, color: Color, tint_code: bool, t: &Theme) -> El {
    let parts = split_marks(text);
    let mut content = String::new();
    let mut spans = Vec::new();
    for (body, mark) in parts {
        let start = content.len();
        content.push_str(&body);
        let end = content.len();
        if start == end {
            continue;
        }
        match mark {
            Mark::Plain => {}
            Mark::Bold => {
                spans.push(
                    Span::new(start, end)
                        .weight(Weight::SEMIBOLD.0)
                        .color(t.text),
                );
            }
            Mark::Code => {
                let mut s = Span::new(start, end).mono();
                if tint_code {
                    s = s.color(t.roles.code);
                }
                spans.push(s);
            }
        }
    }
    rich(content, spans)
        .font(text_style(Type::PROSE))
        .color(color)
        .selectable(true)
        .w_full()
        .min_w(0.0)
}
