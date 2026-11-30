//! A reply's markdown read into blocks (`markdown.rs`): the blocks come
//! out in normal form, and a tree printed as markdown reads back as
//! itself.

use hegel::generators::{self as gs, Generator as _};
use heiko_ui_kit::markdown::{Align, Block, Inline, Span, blocks};

/// Whether `blocks`, and every block in them, are in normal form: no
/// span is empty, no two neighbouring spans share a style, and a
/// table's head, alignments and rows are all as wide.
fn assert_normal(blocks: &[Block], text: &str) {
    let inline = |inline: &Inline| {
        assert!(
            inline.iter().all(|span| !span.text.is_empty()),
            "an empty span in {inline:?} of {text:?}"
        );
        assert!(
            inline
                .windows(2)
                .all(|pair| !same_style(&pair[0], &pair[1])),
            "two spans of one style in {inline:?} of {text:?}"
        );
    };
    for block in blocks {
        match block {
            Block::Paragraph(spans) | Block::Heading(_, spans) => inline(spans),
            Block::List { items, .. } => {
                items.iter().for_each(|item| assert_normal(item, text))
            }
            Block::Quote(quoted) => assert_normal(quoted, text),
            Block::Table { align, head, rows } => {
                assert_eq!(head.len(), align.len(), "{block:?} of {text:?}");
                for row in rows {
                    assert_eq!(row.len(), align.len(), "{block:?} of {text:?}");
                }
                head.iter().chain(rows.iter().flatten()).for_each(inline);
            }
            Block::Code { .. } | Block::Rule => {}
        }
    }
}

fn same_style(a: &Span, b: &Span) -> bool {
    (a.bold, a.italic, a.code, a.strike, &a.link)
        == (b.bold, b.italic, b.code, b.strike, &b.link)
}

/// Pieces of markdown that start, end or cut through its constructs:
/// marks left open, tables whose rows are wider or narrower than their
/// head, empty code spans and links, HTML, list markers and quotes.
const PIECES: [&str; 26] = [
    "a",
    "b c",
    " ",
    "\n",
    "\n\n",
    "**",
    "*",
    "_",
    "~~",
    "`",
    "``",
    "[a](u)",
    "[](u)",
    "![a](i)",
    "<b>",
    "</b>",
    "- ",
    "1. ",
    "> ",
    "# ",
    "---",
    "| a | b |\n|---|:-:|\n",
    "| c |\n",
    "| d | e | f |\n",
    "|",
    "  \n",
];

/// Markdown blocks come out in normal form, with rectangular tables:
/// whatever the text, no span is empty or could merge with the one
/// beside it, and a table's head, its alignments and each of its rows
/// have one width.
#[hegel::test(test_cases = 1000)]
fn markdown_blocks_come_out_in_normal_form(tc: hegel::TestCase) {
    let pieces: Vec<&str> =
        tc.draw(gs::vecs(gs::sampled_from(PIECES.to_vec())).max_size(16));
    let text = pieces.concat();
    assert_normal(&blocks(&text), &text);
}

/// The styles a generated span takes, each printed by its marks.
const STYLES: [(&str, &str); 6] = [
    ("", ""),
    ("**", "**"),
    ("*", "*"),
    ("***", "***"),
    ("~~", "~~"),
    ("`", "`"),
];

fn styled(text: &str, style: usize, link: Option<&str>) -> Span {
    Span {
        text: text.to_owned(),
        bold: matches!(style, 1 | 3),
        italic: matches!(style, 2 | 3),
        code: style == 5,
        strike: style == 4,
        link: link.map(str::to_owned),
    }
}

/// Adds `span` to `inline`, merged into the last span when they share a
/// style: the normal form the reader keeps.
fn push(inline: &mut Inline, span: Span) {
    match inline.last_mut() {
        Some(last) if same_style(last, &span) => last.text.push_str(&span.text),
        _ => inline.push(span),
    }
}

/// A line of words, some styled or linked, a space between each, as
/// spans in normal form and as the markdown that writes them.
fn line(min: usize) -> impl hegel::PrintableGenerator<(Inline, String)> {
    // Spans are heiko's own type, so drawn lines print through Debug.
    line_unprinted(min).print_as_debug()
}

#[hegel::composite]
fn line_unprinted(tc: &hegel::TestCase, min: usize) -> (Inline, String) {
    let words: Vec<(String, usize, bool)> = tc.draw(
        gs::vecs(gs::tuples!(
            gs::text().alphabet("abcxyz").min_size(1).max_size(4),
            gs::integers::<usize>().max_value(STYLES.len() - 1),
            gs::booleans(),
        ))
        .min_size(min)
        .max_size(5),
    );
    let mut inline = Inline::new();
    let mut text = Vec::new();
    for (n, (word, style, linked)) in words.into_iter().enumerate() {
        if n > 0 {
            push(&mut inline, Span::plain(" "));
        }
        let (open, close) = STYLES[style];
        let link = (linked && style != 5).then_some("u");
        push(&mut inline, styled(&word, style, link));
        text.push(match link {
            Some(link) => format!("[{open}{word}{close}]({link})"),
            None => format!("{open}{word}{close}"),
        });
    }
    (inline, text.join(" "))
}

fn align() -> impl hegel::PrintableGenerator<Align> {
    gs::sampled_from(vec![Align::Left, Align::Center, Align::Right])
        .print_as_debug()
}

/// A tree of blocks, as the reader gives it, and markdown that prints
/// it. Blocks sit a blank line apart; neighbouring lists take different
/// markers, so that they stay two lists.
fn tree(depth: u8) -> impl hegel::PrintableGenerator<(Vec<Block>, String)> {
    tree_unprinted(depth).print_as_debug()
}

#[hegel::composite]
fn tree_unprinted(tc: &hegel::TestCase, depth: u8) -> (Vec<Block>, String) {
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
    let mut read = Vec::new();
    let mut texts = Vec::new();
    for n in 0..count {
        let kind = tc.draw(gs::integers::<u8>().max_value(if depth == 0 {
            5
        } else {
            6
        }));
        let (block, text) = match kind {
            0 => {
                let (inline, text) = tc.draw(line(1));
                (Block::Paragraph(inline), text)
            }
            1 => {
                let level =
                    tc.draw(gs::integers::<u8>().min_value(1).max_value(6));
                let (inline, text) = tc.draw(line(0));
                let marks = "#".repeat(usize::from(level));
                (Block::Heading(level, inline), format!("{marks} {text}"))
            }
            2 => {
                let lang: Option<String> = tc.draw(gs::optional(
                    gs::text().alphabet("rs").min_size(1).max_size(2),
                ));
                let lines: Vec<String> = tc.draw(
                    gs::vecs(gs::text().alphabet("ab *#|-").max_size(4))
                        .max_size(3),
                );
                let code = lines.join("\n");
                let body = if lines.is_empty() {
                    String::new()
                } else {
                    format!("{code}\n")
                };
                let fence =
                    format!("```{}\n{body}```", lang.as_deref().unwrap_or(""));
                (Block::Code { lang, text: code }, fence)
            }
            3 => {
                let start: Option<u64> =
                    tc.draw(gs::optional(gs::integers::<u64>().max_value(999)));
                let items: Vec<(Inline, String)> =
                    tc.draw(gs::vecs(line(1)).min_size(1).max_size(3));
                let text = items
                    .iter()
                    .enumerate()
                    .map(|(i, (_, text))| match start {
                        Some(start) => {
                            let sep = if n % 2 == 0 { '.' } else { ')' };
                            format!("{}{sep} {text}", start + i as u64)
                        }
                        None => {
                            let bullet = if n % 2 == 0 { '-' } else { '+' };
                            format!("{bullet} {text}")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let items = items
                    .into_iter()
                    .map(|(inline, _)| vec![Block::Paragraph(inline)])
                    .collect();
                (Block::List { start, items }, text)
            }
            4 => {
                let width =
                    tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
                let align: Vec<Align> =
                    tc.draw(gs::vecs(align()).min_size(width).max_size(width));
                let row = |tc: &hegel::TestCase| -> (Vec<Inline>, String) {
                    let cells: Vec<(Inline, String)> = tc.draw(
                        gs::vecs(line(0)).min_size(width).max_size(width),
                    );
                    let text = cells
                        .iter()
                        .map(|(_, text)| format!(" {text} |"))
                        .collect::<String>();
                    let cells = cells.into_iter().map(|(cell, _)| cell);
                    (cells.collect(), format!("|{text}"))
                };
                let (head, head_text) = row(tc);
                let rows: Vec<(Vec<Inline>, String)> = (0..tc
                    .draw(gs::integers::<usize>().max_value(3)))
                    .map(|_| row(tc))
                    .collect();
                let delimiter: String = align
                    .iter()
                    .map(|align| match align {
                        Align::Left => " --- |",
                        Align::Center => " :-: |",
                        Align::Right => " --: |",
                    })
                    .collect();
                let mut lines = vec![head_text, format!("|{delimiter}")];
                lines.extend(rows.iter().map(|(_, text)| text.clone()));
                let rows = rows.into_iter().map(|(row, _)| row).collect();
                (Block::Table { align, head, rows }, lines.join("\n"))
            }
            5 => (Block::Rule, "---".to_owned()),
            _ => {
                let (quoted, text) = tc.draw(tree(depth - 1));
                let text = text
                    .lines()
                    .map(|line| format!("> {line}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                (Block::Quote(quoted), text)
            }
        };
        read.push(block);
        texts.push(text);
    }
    (read, texts.join("\n\n"))
}

/// A tree of blocks printed as markdown reads back as itself: headings,
/// code, lists, tables, rules and quotes of them, holding words that
/// are bold, italic, both, struck, code or linked.
#[hegel::test(test_cases = 500)]
fn printed_blocks_read_back_as_themselves(tc: hegel::TestCase) {
    let (tree, text) = tc.draw(tree(2));
    let read = blocks(&text);
    assert_eq!(read, tree, "{text}");
    assert_normal(&read, &text);
}
