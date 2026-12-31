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
use rune::{Color, El, Link, LinkPaint, Span, col, el, rule};

use crate::style::{
    bottom_rule,
    full_col,
    full_row,
    rich_or_text,
    sp,
    text_styled,
    to_rune_color,
};

/// Callback invoked when a user activates an inline Markdown link.
pub type OnOpenLink<S> = Rc<dyn Fn(&mut S, &str)>;

/// Returns `true` when `url` uses a supported external scheme (`http:`, `https:`, `mailto:`).
/// Desktop links carried by a rendered span. A pull request accepts only
/// the Web variant. Keep the original href for accessibility and copying.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkTarget<'a> {
    Web(&'a str),
    Mail(&'a str),
}

impl<'a> LinkTarget<'a> {
    pub fn parse(href: &'a str) -> Option<Self> {
        if href.len() > 2048
            || href
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        {
            return None;
        }
        let (_, rest) = href.split_once(':')?;
        let url = url::Url::parse(href).ok()?;
        match url.scheme() {
            "https" | "http" => {
                let authority = rest.strip_prefix("//")?;
                if authority.starts_with(['/', '?', '#'])
                    || url.host_str()?.starts_with('.')
                {
                    return None;
                }
                Some(Self::Web(href))
            }
            "mailto" if !url.path().is_empty() && !rest.starts_with('/') => {
                Some(Self::Mail(href))
            }
            _ => None,
        }
    }

    fn href(self) -> &'a str {
        match self {
            Self::Web(href) | Self::Mail(href) => href,
        }
    }
}

/// Renders prose with inline `` `code` `` and `**bold**` markers.
pub fn draw_rich(input: &str, ty: Type, color: Color, palette: &Palette) -> El {
    let (plain, spans) = parse_rich_spans(input, ty, palette);
    rich_or_text(plain, spans, ty, color)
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
    let (plain, spans) = parse_rich_spans(input, ty, palette);
    rich_or_text(plain, spans, ty, color).truncate().shrink()
}

/// The monospace face looks larger than the text around it.
const CODE_SCALE: f32 = 0.92;

/// Parses inline `` `code` `` and `**bold**` into plain text + Rune [`Span`]s.
fn parse_rich_spans(
    input: &str,
    ty: Type,
    palette: &Palette,
) -> (String, Vec<Span>) {
    let mut out = String::with_capacity(input.len());
    let mut spans = Vec::new();
    let bytes = input.as_bytes();
    let mut i = 0;
    let code_color = to_rune_color(palette.roles.code);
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
                    .size(ty.size * CODE_SCALE)
                    .color(code_color),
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
        Block::List { start, items } => full_col().gap(sp(1.5)).children(
            items
                .iter()
                .take(MAX_CHILDREN)
                .enumerate()
                .map(|(idx, item)| {
                    let marker = match start {
                        Some(first) => format!("{}.", first + idx as u64),
                        None => "•".to_owned(),
                    };
                    full_row()
                        .items_start()
                        .gap(sp(2.0))
                        .child(text_styled(
                            marker,
                            body_ty,
                            to_rune_color(palette.dim),
                        ))
                        .child(col().grow(1.0).min_w(0.0).child(draw_blocks(
                            item, body_ty, color, palette, on_open,
                        )))
                }),
        ),
        Block::Quote(quoted) => full_row()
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
            let table_row = |border, cells: Vec<El>| {
                bottom_rule(full_row().gap(sp(2.0)).py(sp(1.5)), border)
                    .children(
                        cells
                            .into_iter()
                            .map(|cell| el().grow(1.0).min_w(0.0).child(cell)),
                    )
            };
            let mut table = full_col();
            if !head.is_empty() {
                let cells = head
                    .iter()
                    .take(cols)
                    .map(|cell| {
                        draw_inline(
                            cell,
                            Type::LABEL,
                            to_rune_color(palette.dim),
                            palette,
                            on_open,
                        )
                    })
                    .collect();
                table = table.child(table_row(palette.border_strong, cells));
            }
            for r in rows.iter().take(MAX_CHILDREN) {
                let cells = (0..cols)
                    .map(|c| {
                        r.get(c).map_or_else(el, |inline| {
                            draw_inline(
                                inline,
                                Type::SMALL,
                                color,
                                palette,
                                on_open,
                            )
                        })
                    })
                    .collect();
                table = table.child(table_row(palette.hairline, cells));
            }
            table
        }
        Block::Rule => {
            rule(size::LINE, to_rune_color(palette.hairline)).w_full()
        }
    });
    full_col().gap(sp(2.5)).children(children)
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
            .and_then(LinkTarget::parse)
            .map(|target| target.href().to_owned());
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
                span = span.mono().size(ty.size * CODE_SCALE).color(code_color);
            }
            if part.link.is_some() {
                span = span.color(link_color).underline(link_color);
            }
            spans.push(span);
        }
    }

    let mut out = rich_or_text(content, spans, ty, color)
        .wrap_anywhere()
        .selectable(true)
        .shrink();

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

    let code_el = |text_slice: &str, spans: Vec<Span>| {
        rich_or_text(text_slice, spans, Type::CODE, base_color)
            .wrap_anywhere()
            .selectable(true)
            .shrink()
    };

    let body = if let Some(start_line) = first_line {
        let mut rows = Vec::new();
        let mut offset = 0usize;
        for (idx, line) in code.split('\n').take(MAX_CHILDREN).enumerate() {
            let line_end = offset + line.len();
            let line_spans =
                spans_for_slice(&highlights, offset..line_end, palette);
            let num = start_line.saturating_add(idx as u32);
            rows.push(
                full_row()
                    .gap(sp(2.0))
                    .items_start()
                    .child(text_styled(
                        format!("{num:>4}"),
                        Type::NUM,
                        to_rune_color(palette.dim),
                    ))
                    .child(
                        el().grow(1.0)
                            .min_w(0.0)
                            .child(code_el(line, line_spans)),
                    ),
            );
            offset = line_end + 1;
        }
        full_col().gap(sp(0.5)).children(rows)
    } else {
        let spans = spans_for_slice(&highlights, 0..code.len(), palette);
        code_el(code, spans)
    };

    full_col()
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
    rich_or_text(line, spans, Type::CODE, to_rune_color(palette.text_soft))
        .wrap_anywhere()
        .shrink()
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
