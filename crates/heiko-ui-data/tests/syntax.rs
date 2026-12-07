//! Syntax highlighting spans (`heiko_ui_data::syntax`): every grammar
//! loads, highlighted spans sit monotonically and disjointly on UTF-8
//! character boundaries within `0..=src.len()`, cached lookups agree
//! with fresh parses, and per-line spans agree byte-for-byte with the
//! whole source.

use hegel::generators::{self as gs, Generator as _};
use heiko_ui_data::syntax::{
    Kind,
    Lang,
    MAX_BYTES,
    highlight,
    highlight_cached,
    highlight_lines,
};

/// Code that each language's grammar should color, and a part of it.
const SAMPLES: [(Lang, &str, &str, Kind); 12] = [
    (Lang::Bash, "echo \"hi\" # note", "# note", Kind::Comment),
    (Lang::Go, "func main() { return }", "func", Kind::Keyword),
    (Lang::JavaScript, "const x = 'hi';", "'hi'", Kind::String),
    (Lang::Json, "{\"a\": 12}", "12", Kind::Number),
    (
        Lang::Luau,
        "local function f(n: number) return n end",
        "function",
        Kind::Keyword,
    ),
    (Lang::Markdown, "# Title\n\ntext", "Title", Kind::Function),
    (Lang::Nix, "{ a = \"hi\"; }", "\"hi\"", Kind::String),
    (Lang::Python, "def f():\n    return 1", "def", Kind::Keyword),
    (Lang::Rust, "fn main() { let x = 1; }", "fn", Kind::Keyword),
    (
        Lang::Toml,
        "[package]\nname = \"heiko\"",
        "\"heiko\"",
        Kind::String,
    ),
    (
        Lang::Tsx,
        "const a = <div>{x}</div>;",
        "const",
        Kind::Keyword,
    ),
    (Lang::TypeScript, "let n: number = 1;", "let", Kind::Keyword),
];

/// Tokens and multibyte UTF-8 pieces (2-byte accented, combining mark,
/// 3-byte CJK and box drawing, 4-byte emoji, ZWJ) mixed into generated
/// source snippets.
const SNIPPET_TOKENS: [&str; 32] = [
    "fn ",
    "let ",
    "def ",
    "local ",
    "func ",
    "return ",
    "const ",
    "import ",
    "true",
    "42",
    "3.14",
    "x_1",
    "Type",
    "\"héllo 並行 🦀\"",
    "'caf\u{65}\u{301}'",
    "// note 並行\n",
    "# comment 👍🏽\n",
    "/* block ─ */",
    "-- luau 🇧🇷\n",
    "{ ",
    " }",
    "(",
    ")",
    "[",
    "]",
    " = ",
    ": ",
    ";\n",
    ",\n",
    "<div>",
    "</div>",
    "\n",
];

fn assert_valid_spans(src: &str, spans: &[(std::ops::Range<usize>, Kind)]) {
    let mut prev_end = 0;
    let mut prev_kind: Option<Kind> = None;
    for (range, kind) in spans {
        assert!(
            range.start < range.end,
            "empty or inverted span {range:?} in {spans:?} for {src:?}"
        );
        assert!(
            range.start >= prev_end,
            "overlapping or unsorted span {range:?} after {prev_end} in {spans:?}"
        );
        assert!(
            range.end <= src.len(),
            "span {range:?} exceeds source len {} for {src:?}",
            src.len()
        );
        assert!(
            src.is_char_boundary(range.start),
            "span start {} is not a UTF-8 char boundary in {src:?}",
            range.start
        );
        assert!(
            src.is_char_boundary(range.end),
            "span end {} is not a UTF-8 char boundary in {src:?}",
            range.end
        );
        if prev_end == range.start && range.start > 0 {
            assert_ne!(
                prev_kind,
                Some(*kind),
                "adjacent spans of identical kind {kind:?} at {} were not merged",
                range.start
            );
        }
        prev_end = range.end;
        prev_kind = Some(*kind);
    }
}

/// Each grammar's query loads and colors its sample.
#[test]
fn every_language_colors_its_sample() {
    for (lang, code, part, kind) in SAMPLES {
        let at = code.find(part).unwrap();
        let spans = highlight(lang, code);
        assert_valid_spans(code, &spans);
        assert!(
            spans
                .iter()
                .any(|(range, k)| *k == kind && range.contains(&at)),
            "{lang:?}: {part:?} is not {kind:?} in {spans:?}"
        );
    }
}

#[test]
fn languages_come_from_paths_and_tags() {
    assert_eq!(Lang::of_path("src/main.rs"), Some(Lang::Rust));
    assert_eq!(Lang::of_path("a/b/navigation.ts"), Some(Lang::TypeScript));
    assert_eq!(Lang::of_path("a/b/view.tsx"), Some(Lang::Tsx));
    assert_eq!(Lang::of_path("flake.lock"), Some(Lang::Json));
    assert_eq!(Lang::of_path("Cargo.lock"), Some(Lang::Toml));
    assert_eq!(Lang::of_path("repo/.envrc"), Some(Lang::Bash));
    assert_eq!(Lang::of_path("README"), None);
    assert_eq!(Lang::of_path("notes.md"), Some(Lang::Markdown));
    assert_eq!(Lang::of_path("notes.txt"), None);
    assert_eq!(Lang::of_name("Python"), Some(Lang::Python));
    assert_eq!(Lang::of_name("luau"), Some(Lang::Luau));
    assert_eq!(Lang::of_name("ZSH"), Some(Lang::Bash));
}

/// Luau's names are colored by where they stand: a name is plain, its
/// annotation a type, a field a property; only capitalized names are
/// types and only shouting ones constants.
#[test]
fn luau_colors_names_by_place() {
    let code = "local x = y\n\
                local MAX: number = 1\n\
                local low: Kind = 1\n\
                local p = Point.new(a.b)\n\
                local function f(n: Shape, m: count): Res return n :: Res end";
    let spans = highlight(Lang::Luau, code);
    let kind_at = |part: &str| {
        let at = code.find(part).unwrap();
        spans
            .iter()
            .find(|(range, _)| range.contains(&at))
            .map(|(_, kind)| *kind)
    };
    let cases = [
        ("x =", None),
        ("y\n", None),
        ("MAX", Some(Kind::Constant)),
        ("number", Some(Kind::Type)),
        ("low", None),
        ("Kind =", Some(Kind::Type)),
        ("Point", Some(Kind::Type)),
        ("new", Some(Kind::Function)),
        ("b)", Some(Kind::Property)),
        ("f(", Some(Kind::Function)),
        ("n:", Some(Kind::Property)),
        ("count", Some(Kind::Type)),
        ("Res return", Some(Kind::Type)),
        ("Res end", Some(Kind::Type)),
        ("function", Some(Kind::Keyword)),
    ];
    for (part, kind) in cases {
        assert_eq!(kind_at(part), kind, "{part:?} in {spans:?}");
    }
}

#[test]
fn multibyte_utf8_comments_and_strings_land_on_char_boundaries_in_every_lang() {
    let tricky = "fn café() { let s = \"並行 🦀 e\u{301} 👩\u{200d}👩\u{200d}👧\"; } // ─ comment\n\
                  # heading 🇧🇷\n[tbl]\nk = 'é'\n";
    for lang in Lang::ALL {
        let spans = highlight(lang, tricky);
        assert_valid_spans(tricky, &spans);
        assert_eq!(highlight_cached(lang, tricky).as_slice(), spans.as_slice());
    }
}

#[test]
fn sources_over_max_bytes_stay_plain() {
    let over = "let x = 1;\n".repeat(MAX_BYTES / 11 + 2);
    assert!(over.len() > MAX_BYTES);
    assert!(highlight(Lang::Rust, &over).is_empty());
}

fn generated_snippet() -> impl hegel::PrintableGenerator<String> {
    hegel::one_of!(
        gs::vecs(gs::sampled_from(SNIPPET_TOKENS.to_vec()))
            .max_size(24)
            .map(|parts| parts.concat()),
        gs::text()
            .alphabet("fnletdefimport{}()[]\"'#/*\\ \n=;:.,<>é並🦀\u{301}1x")
            .max_size(96),
    )
}

/// Across generated snippets (including multibyte UTF-8) and every
/// `Lang`, highlighted spans are monotonically ordered, non-overlapping,
/// non-empty, merged across equal neighbours, strictly on
/// `str::is_char_boundary`, within `0..=src.len()`, and identical through
/// `highlight_cached`.
#[hegel::test(test_cases = 400)]
fn spans_are_ordered_disjoint_in_bounds_and_on_char_boundaries(
    tc: hegel::TestCase,
) {
    let lang = Lang::ALL
        [tc.draw(gs::integers::<usize>().max_value(Lang::ALL.len() - 1))];
    let src = tc.draw(generated_snippet());
    let spans = highlight(lang, &src);
    assert_valid_spans(&src, &spans);
    assert_eq!(highlight_cached(lang, &src).as_slice(), spans.as_slice());
}

/// Line by line, the parts are the whole source's spans cut at line ends,
/// with every per-line span valid within its own line.
#[hegel::test(test_cases = 300)]
fn highlight_lines_agrees_byte_for_byte_with_whole_source(tc: hegel::TestCase) {
    let lang = Lang::ALL
        [tc.draw(gs::integers::<usize>().max_value(Lang::ALL.len() - 1))];
    let src = tc.draw(generated_snippet());
    let lines: Vec<&str> = src.split('\n').collect();
    let per_line = highlight_lines(lang, &lines);
    assert_eq!(per_line.len(), lines.len());

    let mut kinds_by_line = vec![None; src.len()];
    let mut start = 0;
    for (line, parts) in lines.iter().zip(&per_line) {
        assert_valid_spans(line, parts);
        for (range, kind) in parts {
            for i in range.clone() {
                kinds_by_line[start + i] = Some(*kind);
            }
        }
        start += line.len() + 1;
    }

    let mut kinds = vec![None; src.len()];
    for (range, kind) in highlight(lang, &src) {
        for i in range {
            // The newline itself belongs to no line.
            if src.as_bytes()[i] != b'\n' {
                kinds[i] = Some(kind);
            }
        }
    }
    assert_eq!(kinds_by_line, kinds);
}
