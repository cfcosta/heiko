//! Rich inline prose, Markdown, syntax-highlighted code blocks, unified diffs,
//! and marked search lines rendered into Rune elements.

use std::{ops::Range, rc::Rc};

use heiko_ui_data::{
    markdown::{self, Block, Span as MdSpan},
    syntax::{self, Lang},
    theme::{Palette, Type, radius, size},
};
use heiko_ui_kit_rune::{diff as kit_diff, theme::Theme};
use heiko_ui_plugin::tree::MAX_CHILDREN;
use rune::{Color, El, Link, LinkPaint, Span, col, el, rich, row, rule, text};

use crate::style::{sp, to_rune_color, to_text_style};

/// Callback invoked when a user activates an inline Markdown link.
pub type OnOpenLink<S> = Rc<dyn Fn(&mut S, &str)>;

/// Returns `true` when `url` uses a supported external scheme (`http:`, `https:`, `mailto:`).
pub fn is_supported_external_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return false;
    }
    let Some((scheme, rest)) = trimmed.split_once(':') else {
        return false;
    };
    match scheme.to_ascii_lowercase().as_str() {
        "http" | "https" => rest.starts_with("//") && rest.len() > 2,
        "mailto" => !rest.is_empty(),
        _ => false,
    }
}

/// Renders prose with inline `` `code` `` and `**bold**` markers.
pub fn draw_rich(input: &str, ty: Type, color: Color, palette: &Palette) -> El {
    let (plain, spans) = parse_rich_spans(input, palette);
    if spans.is_empty() {
        return text(plain)
            .font(to_text_style(ty))
            .color(color)
            .wrap_anywhere()
            .shrink();
    }
    rich(plain, spans)
        .font(to_text_style(ty))
        .color(color)
        .wrap_anywhere()
        .shrink()
}

/// Renders single-line prose with inline `` `code` `` and `**bold**` markers,
/// truncating with an ellipsis when it does not fit.
pub fn draw_rich_line(
    input: &str,
    ty: Type,
    color: Color,
    palette: &Palette,
) -> El {
    let (plain, spans) = parse_rich_spans(input, palette);
    if spans.is_empty() {
        return text(plain)
            .font(to_text_style(ty))
            .color(color)
            .truncate()
            .shrink();
    }
    rich(plain, spans)
        .font(to_text_style(ty))
        .color(color)
        .truncate()
        .shrink()
}

/// Parses inline `` `code` `` and `**bold**` into plain text + Rune [`Span`]s.
fn parse_rich_spans(input: &str, palette: &Palette) -> (String, Vec<Span>) {
    let mut out = String::with_capacity(input.len());
    let mut spans = Vec::new();
    let bytes = input.as_bytes();
    let mut i = 0;
    let code_color = to_rune_color(palette.roles.code);
    let code_bg = to_rune_color(palette.well);
    let bold_color = to_rune_color(palette.text);

    while i < bytes.len() {
        if bytes[i] == b'`'
            && let Some(end_rel) = input[i + 1..].find('`')
            && end_rel > 0
        {
            let start = out.len();
            let piece = &input[i + 1..i + 1 + end_rel];
            out.push_str(piece);
            let end = out.len();
            spans.push(
                Span::new(start, end)
                    .mono()
                    .color(code_color)
                    .bg(code_bg, 2.0),
            );
            i += end_rel + 2;
            continue;
        }
        if bytes[i..].starts_with(b"**")
            && let Some(end_rel) = input[i + 2..].find("**")
            && end_rel > 0
        {
            let start = out.len();
            let piece = &input[i + 2..i + 2 + end_rel];
            out.push_str(piece);
            let end = out.len();
            spans.push(Span::new(start, end).bold().color(bold_color));
            i += end_rel + 4;
            continue;
        }
        let ch = input[i..].chars().next().expect("valid utf-8 boundary");
        out.push(ch);
        i += ch.len_utf8();
    }

    (out, spans)
}

/// Renders Markdown blocks parsed by `heiko_ui_data::markdown::blocks`.
pub fn draw_markdown(input: &str, palette: &Palette) -> El {
    let blocks = markdown::blocks(input);
    draw_blocks::<()>(
        &blocks,
        Type::SMALL,
        to_rune_color(palette.text_soft),
        palette,
        None,
    )
}

/// Renders Markdown blocks with actionable external links.
pub fn draw_markdown_with_links<S: 'static>(
    input: &str,
    palette: &Palette,
    on_open: impl Fn(&mut S, &str) + 'static,
) -> El {
    let blocks = markdown::blocks(input);
    let on_open: OnOpenLink<S> = Rc::new(on_open);
    draw_blocks(
        &blocks,
        Type::SMALL,
        to_rune_color(palette.text_soft),
        palette,
        Some(&on_open),
    )
}

/// Renders Markdown blocks at `Type::PROSE` scale for run transcripts and issue bodies.
pub fn draw_markdown_prose(input: &str, palette: &Palette) -> El {
    let blocks = markdown::blocks(input);
    draw_blocks::<()>(
        &blocks,
        Type::PROSE,
        to_rune_color(palette.text),
        palette,
        None,
    )
}

/// Renders Markdown blocks at `Type::PROSE` scale with actionable external links.
pub fn draw_markdown_prose_with_links<S: 'static>(
    input: &str,
    palette: &Palette,
    on_open: impl Fn(&mut S, &str) + 'static,
) -> El {
    let blocks = markdown::blocks(input);
    let on_open: OnOpenLink<S> = Rc::new(on_open);
    draw_blocks(
        &blocks,
        Type::PROSE,
        to_rune_color(palette.text),
        palette,
        Some(&on_open),
    )
}

fn draw_blocks<S: 'static>(
    blocks: &[Block],
    body_ty: Type,
    color: Color,
    palette: &Palette,
    on_open: Option<&OnOpenLink<S>>,
) -> El {
    let children = blocks.iter().take(MAX_CHILDREN).map(|block| match block {
        Block::Paragraph(inline) => {
            draw_inline(inline, body_ty, color, palette, on_open)
        }
        Block::Heading(level, inline) => {
            let ty = match level {
                1 => Type::HEADING,
                2 => Type::SECTION,
                3 => Type::SUBTITLE,
                _ => Type::BODY,
            };
            draw_inline(
                inline,
                ty,
                to_rune_color(palette.text),
                palette,
                on_open,
            )
        }
        Block::Code { lang, text: code } => {
            draw_code_block(lang.as_deref(), code, None, palette)
        }
        Block::List { start, items } => col()
            .w_full()
            .min_w(0.0)
            .gap(sp(1.5))
            .children(items.iter().take(MAX_CHILDREN).enumerate().map(
                |(idx, item)| {
                    let marker = match start {
                        Some(first) => format!("{}.", first + idx as u64),
                        None => "•".to_owned(),
                    };
                    row()
                        .w_full()
                        .min_w(0.0)
                        .items_start()
                        .gap(sp(2.0))
                        .child(
                            text(marker)
                                .font(to_text_style(body_ty))
                                .color(to_rune_color(palette.dim)),
                        )
                        .child(col().grow(1.0).min_w(0.0).child(draw_blocks(
                            item, body_ty, color, palette, on_open,
                        )))
                },
            )),
        Block::Quote(quoted) => row()
            .w_full()
            .min_w(0.0)
            .pl(sp(3.0))
            .border_sides(
                [0.0, 0.0, 0.0, 2.0],
                to_rune_color(palette.border_strong),
            )
            .child(draw_blocks(
                quoted,
                body_ty,
                to_rune_color(palette.muted),
                palette,
                on_open,
            )),
        Block::Table { head, rows, .. } => {
            let cols = head
                .len()
                .max(rows.iter().map(Vec::len).max().unwrap_or(0))
                .min(MAX_CHILDREN);
            if cols == 0 {
                return el();
            }
            let mut table = col().w_full().min_w(0.0);
            if !head.is_empty() {
                let head_row = row()
                    .w_full()
                    .min_w(0.0)
                    .gap(sp(2.0))
                    .py(sp(1.5))
                    .border_sides(
                        [0.0, 0.0, size::LINE, 0.0],
                        to_rune_color(palette.border_strong),
                    )
                    .children(head.iter().take(cols).map(|cell| {
                        el().grow(1.0).min_w(0.0).child(draw_inline(
                            cell,
                            Type::LABEL,
                            to_rune_color(palette.dim),
                            palette,
                            on_open,
                        ))
                    }));
                table = table.child(head_row);
            }
            for r in rows.iter().take(MAX_CHILDREN) {
                let body_row = row()
                    .w_full()
                    .min_w(0.0)
                    .gap(sp(2.0))
                    .py(sp(1.5))
                    .border_sides(
                        [0.0, 0.0, size::LINE, 0.0],
                        to_rune_color(palette.hairline),
                    )
                    .children((0..cols).map(|c| {
                        let cell_el = r.get(c).map_or_else(el, |inline| {
                            draw_inline(
                                inline,
                                Type::SMALL,
                                color,
                                palette,
                                on_open,
                            )
                        });
                        el().grow(1.0).min_w(0.0).child(cell_el)
                    }));
                table = table.child(body_row);
            }
            table
        }
        Block::Rule => {
            rule(size::LINE, to_rune_color(palette.hairline)).w_full()
        }
    });
    col().w_full().min_w(0.0).gap(sp(2.5)).children(children)
}

fn draw_inline<S: 'static>(
    inline: &[MdSpan],
    ty: Type,
    color: Color,
    palette: &Palette,
    on_open: Option<&OnOpenLink<S>>,
) -> El {
    let mut content = String::new();
    let mut spans = Vec::new();
    let mut links: Vec<(Range<usize>, String)> = Vec::new();
    let code_color = to_rune_color(palette.roles.code);
    let code_bg = to_rune_color(palette.well);
    let link_color = to_rune_color(palette.roles.link);

    for part in inline {
        if part.text.is_empty() {
            continue;
        }
        let start = content.len();
        content.push_str(&part.text);
        let end = content.len();

        let supported_link = part
            .link
            .as_deref()
            .filter(|url| is_supported_external_url(url))
            .map(|url| url.trim().to_owned());
        if let Some(url) = supported_link {
            if let Some((prev_range, prev_url)) = links.last_mut()
                && prev_range.end == start
                && *prev_url == url
            {
                prev_range.end = end;
            } else {
                links.push((start..end, url));
            }
        }

        let styled =
            part.bold || part.italic || part.code || part.link.is_some();
        if styled {
            let mut span = Span::new(start, end);
            if part.bold {
                span = span.bold();
            }
            if part.italic {
                span = span.italic();
            }
            if part.code {
                span = span.mono().color(code_color).bg(code_bg, 2.0);
            }
            if part.link.is_some() {
                span = span.color(link_color).underline(link_color);
            }
            spans.push(span);
        }
    }

    let mut out = if spans.is_empty() {
        text(content)
            .font(to_text_style(ty))
            .color(color)
            .wrap_anywhere()
            .selectable(true)
            .shrink()
    } else {
        rich(content, spans)
            .font(to_text_style(ty))
            .color(color)
            .wrap_anywhere()
            .selectable(true)
            .shrink()
    };

    if let Some(on_open) = on_open
        && !links.is_empty()
    {
        for (range, url) in links {
            out = out.link(
                Link::new(range, url.clone())
                    .href(url)
                    .hover(LinkPaint::new().underline(link_color)),
            );
        }
        let on_open = Rc::clone(on_open);
        out = out.on_link::<S>(move |state, url, _tx| {
            on_open(state, url);
        });
    }

    out
}

/// Renders a syntax-highlighted code block in a well, with optional line numbers.
pub fn draw_code_block(
    lang: Option<&str>,
    code: &str,
    first_line: Option<u32>,
    palette: &Palette,
) -> El {
    let syntax_lang = lang.and_then(Lang::of_name);
    let highlights = syntax_lang
        .map(|l| syntax::highlight(l, code))
        .unwrap_or_default();
    let base_color = to_rune_color(palette.text_soft);

    let body = if let Some(start_line) = first_line {
        let mut rows = Vec::new();
        let mut offset = 0usize;
        for (idx, line) in code.split('\n').take(MAX_CHILDREN).enumerate() {
            let line_end = offset + line.len();
            let line_spans =
                spans_for_slice(&highlights, offset..line_end, palette);
            let num = start_line.saturating_add(idx as u32);
            let code_el = if line_spans.is_empty() {
                text(line)
                    .font(to_text_style(Type::CODE))
                    .color(base_color)
                    .wrap_anywhere()
                    .selectable(true)
                    .shrink()
            } else {
                rich(line, line_spans)
                    .font(to_text_style(Type::CODE))
                    .color(base_color)
                    .wrap_anywhere()
                    .selectable(true)
                    .shrink()
            };
            rows.push(
                row()
                    .w_full()
                    .min_w(0.0)
                    .gap(sp(2.0))
                    .items_start()
                    .child(
                        text(format!("{num:>4}"))
                            .font(to_text_style(Type::NUM))
                            .color(to_rune_color(palette.dim)),
                    )
                    .child(el().grow(1.0).min_w(0.0).child(code_el)),
            );
            offset = line_end + 1;
        }
        col().w_full().min_w(0.0).gap(sp(0.5)).children(rows)
    } else {
        let spans = spans_for_slice(&highlights, 0..code.len(), palette);
        if spans.is_empty() {
            text(code)
                .font(to_text_style(Type::CODE))
                .color(base_color)
                .wrap_anywhere()
                .selectable(true)
                .shrink()
        } else {
            rich(code, spans)
                .font(to_text_style(Type::CODE))
                .color(base_color)
                .wrap_anywhere()
                .selectable(true)
                .shrink()
        }
    };

    col()
        .w_full()
        .min_w(0.0)
        .px(sp(3.0))
        .py(sp(2.5))
        .fill(to_rune_color(palette.well))
        .border(size::LINE, to_rune_color(palette.border))
        .radius(radius::BOX)
        .clip_soft(0.0)
        .child(body)
}

/// Renders a unified diff with line numbers, +/- gutters, washes, and optional syntax color.
pub fn draw_diff(diff_text: &str, path: Option<&str>, palette: &Palette) -> El {
    let theme = Theme::from_palette(palette);
    kit_diff::unified_diff(diff_text, path, &theme)
}

/// Renders one line of code with 1-based inclusive byte spans highlighted.
pub fn draw_marked(
    line: &str,
    raw_spans: &[(u32, u32)],
    palette: &Palette,
) -> El {
    let wash = to_rune_color(palette.match_wash);
    let text_color = to_rune_color(palette.text);
    let len = line.len();
    let spans: Vec<Span> = raw_spans
        .iter()
        .take(MAX_CHILDREN)
        .filter_map(|&(from, to)| {
            let start =
                clamp_char_boundary(line, from.saturating_sub(1) as usize);
            let end = clamp_char_boundary(line, (to as usize).min(len));
            (start < end)
                .then(|| Span::new(start, end).bg(wash, 1.5).color(text_color))
        })
        .collect();
    if spans.is_empty() {
        text(line)
            .font(to_text_style(Type::CODE))
            .color(to_rune_color(palette.text_soft))
            .wrap_anywhere()
            .shrink()
    } else {
        rich(line, spans)
            .font(to_text_style(Type::CODE))
            .color(to_rune_color(palette.text_soft))
            .wrap_anywhere()
            .shrink()
    }
}

fn clamp_char_boundary(s: &str, mut index: usize) -> usize {
    index = index.min(s.len());
    while index > 0 && !s.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn spans_for_slice(
    highlights: &[(Range<usize>, syntax::Kind)],
    slice: Range<usize>,
    palette: &Palette,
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
        if start < end {
            let color = to_rune_color(palette.syntax.color(*kind));
            out.push(Span::new(start, end).color(color));
        }
    }
    out
}
