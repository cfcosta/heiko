//! Differential Hegel oracle comparing `plugins/heiko-memory/src/toml.luau`
//! against Rust's `toml` 1.1 crate.
//!
//! Loaded at runtime from the checkout (never `include_str!`) so built-in
//! plugins remain unembedded.

use std::path::PathBuf;

use hegel::{TestCase, generators as gs};
use mlua::{Function, Lua, StdLib, Table, Value};

fn toml_luau_path() -> PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../plugins/heiko-memory/src/toml.luau")
}

fn load_toml_module() -> (Lua, Table) {
    let source = std::fs::read_to_string(toml_luau_path())
        .expect("read plugins/heiko-memory/src/toml.luau");
    let lua = Lua::new_with(StdLib::ALL_SAFE, Default::default())
        .expect("create Luau VM");
    let module: Table = lua
        .load(&source)
        .set_name("plugins/heiko-memory/src/toml.luau")
        .eval()
        .expect("load toml.luau");
    (lua, module)
}

fn luau_node_to_toml(value: Value) -> toml::Value {
    match value {
        Value::Boolean(b) => toml::Value::Boolean(b),
        Value::Table(tbl) => {
            if let Ok(Value::String(s)) = tbl.get::<Value>("string") {
                return toml::Value::String(
                    s.to_str().expect("UTF-8 string").to_owned(),
                );
            }
            if let Ok(Value::Number(n)) = tbl.get::<Value>("integer") {
                return toml::Value::Integer(n as i64);
            }
            if let Ok(Value::Integer(n)) = tbl.get::<Value>("integer") {
                return toml::Value::Integer(n);
            }
            if let Ok(Value::String(word)) = tbl.get::<Value>("float") {
                let text = word.to_str().expect("UTF-8 float");
                let parsed: toml::Table =
                    toml::from_str(&format!("v = {text}"))
                        .expect("valid TOML float");
                return parsed.get("v").unwrap().clone();
            }
            if let Ok(Value::String(word)) = tbl.get::<Value>("datetime") {
                let text = word.to_str().expect("UTF-8 datetime");
                let parsed: toml::Table =
                    toml::from_str(&format!("v = {text}"))
                        .expect("valid TOML datetime");
                return parsed.get("v").unwrap().clone();
            }
            if let Ok(Value::Table(arr)) = tbl.get::<Value>("array") {
                let len = arr.raw_len();
                let mut out = Vec::with_capacity(len);
                for idx in 1..=len {
                    let elem: Value = arr.raw_get(idx).expect("array elem");
                    out.push(luau_node_to_toml(elem));
                }
                return toml::Value::Array(out);
            }
            if let Ok(Value::Table(inner)) = tbl.get::<Value>("table") {
                return toml::Value::Table(luau_fields_to_table(&inner));
            }
            if let Ok(Value::Table(tables)) = tbl.get::<Value>("tables") {
                let len = tables.raw_len();
                let mut out = Vec::with_capacity(len);
                for idx in 1..=len {
                    let entry: Table =
                        tables.raw_get(idx).expect("table entry");
                    out.push(toml::Value::Table(luau_fields_to_table(&entry)));
                }
                return toml::Value::Array(out);
            }
            panic!("unexpected Luau TOML AST node: {tbl:?}");
        }
        other => panic!("unexpected Luau TOML value: {other:?}"),
    }
}

fn luau_fields_to_table(holder: &Table) -> toml::Table {
    let fields: Table = holder.get("fields").expect("holder.fields");
    let mut out = toml::Table::new();
    for pair in fields.pairs::<String, Value>() {
        let (k, v) = pair.expect("field entry");
        out.insert(k, luau_node_to_toml(v));
    }
    out
}

fn draw_tricky_string(tc: &TestCase) -> String {
    let parts = tc.draw(gs::integers::<usize>().min_value(0).max_value(12));
    let mut out = String::new();
    let atoms = [
        "a",
        "hello",
        " ",
        "\t",
        "\n",
        "\r\n",
        "\r",
        "\"",
        "''",
        "\"\"",
        "\"\"\"",
        "'''",
        "'",
        "\\",
        "\\n",
        "\\\"",
        "\x00",
        "\x07",
        "\x08",
        "\x0c",
        "\x1b",
        "\x1f",
        "\x7f",
        "é",
        "λ",
        "🚀",
        "日本語",
        "#",
        "=",
        "[",
        "]",
        "{",
        "}",
    ];
    for _ in 0..parts {
        let idx = tc.draw(
            gs::integers::<usize>()
                .min_value(0)
                .max_value(atoms.len() - 1),
        );
        out.push_str(atoms[idx]);
    }
    out
}

#[hegel::test(test_cases = 120)]
fn toml_string_matches_rust_toml_crate_roundtrip(tc: TestCase) {
    let (_lua, module) = load_toml_module();
    let toml_string: Function = module.get("string").expect("toml.string");
    let toml_parse: Function = module.get("parse").expect("toml.parse");

    let input = draw_tricky_string(&tc);
    let encoded: String =
        toml_string.call(input.as_str()).expect("toml.string call");
    let doc = format!("v = {encoded}\n");

    // 1. Rust `toml` 1.1 crate must parse what Luau wrote to the exact string.
    let rust_parsed: toml::Table = toml::from_str(&doc).unwrap_or_else(|e| {
        panic!(
            "Rust toml::from_str rejected Luau toml.string output!\n\
             input: {input:?}\nencoded: {encoded:?}\nerr: {e}"
        )
    });
    assert_eq!(
        rust_parsed.get("v"),
        Some(&toml::Value::String(input.clone())),
        "Rust decoded mismatch for input {input:?} (encoded: {encoded:?})"
    );

    // 2. Luau `toml.parse` must roundtrip its own output identically.
    let (root, err): (Option<Table>, Option<String>) =
        toml_parse.call(doc.as_str()).expect("toml.parse call");
    let root = root.unwrap_or_else(|| {
        panic!(
            "Luau toml.parse rejected its own toml.string output!\n\
             input: {input:?}\nencoded: {encoded:?}\nerr: {err:?}"
        )
    });
    let luau_table = luau_fields_to_table(&root);
    assert_eq!(
        luau_table, rust_parsed,
        "Luau and Rust disagreed on {encoded:?}"
    );
}

fn draw_key(tc: &TestCase) -> String {
    let choices = [
        "title",
        "type",
        "id",
        "stale",
        "a_b",
        "k-1",
        "a.b",
        "has space",
        "quote\"k",
        "emoji🚀",
    ];
    let idx = tc.draw(
        gs::integers::<usize>()
            .min_value(0)
            .max_value(choices.len() - 1),
    );
    choices[idx].to_owned()
}

fn draw_scalar(tc: &TestCase) -> toml::Value {
    match tc.draw(gs::integers::<u8>().min_value(0).max_value(2)) {
        0 => toml::Value::String(draw_tricky_string(tc)),
        // Stay within Luau's exact f64 integer precision ([-2^53, 2^53]).
        1 => toml::Value::Integer(
            tc.draw(
                gs::integers::<i64>()
                    .min_value(-1_000_000_000)
                    .max_value(1_000_000_000),
            ),
        ),
        _ => toml::Value::Boolean(tc.draw(gs::booleans())),
    }
}

#[hegel::test(test_cases = 80)]
fn toml_parse_agrees_with_rust_toml_on_frontmatter_documents(tc: TestCase) {
    let (_lua, module) = load_toml_module();
    let toml_parse: Function = module.get("parse").expect("toml.parse");

    let mut table = toml::Table::new();

    // Top-level scalars and arrays of strings/scalars.
    let n_fields = tc.draw(gs::integers::<usize>().min_value(1).max_value(6));
    for _ in 0..n_fields {
        let key = draw_key(&tc);
        let val = match tc.draw(gs::integers::<u8>().min_value(0).max_value(3))
        {
            0 | 1 => draw_scalar(&tc),
            2 => {
                let len =
                    tc.draw(gs::integers::<usize>().min_value(0).max_value(4));
                let mut arr = Vec::with_capacity(len);
                for _ in 0..len {
                    arr.push(draw_scalar(&tc));
                }
                toml::Value::Array(arr)
            }
            _ => {
                let mut sub = toml::Table::new();
                let sub_len =
                    tc.draw(gs::integers::<usize>().min_value(0).max_value(3));
                for _ in 0..sub_len {
                    sub.insert(draw_key(&tc), draw_scalar(&tc));
                }
                toml::Value::Table(sub)
            }
        };
        table.insert(key, val);
    }

    // Optional array of tables (`[[links]]`, `[[attempts]]`), as in memory notes.
    if tc.draw(gs::booleans()) {
        let n_links =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
        let mut links = Vec::with_capacity(n_links);
        for _ in 0..n_links {
            let mut link = toml::Table::new();
            link.insert(
                "to".into(),
                toml::Value::String(draw_tricky_string(&tc)),
            );
            link.insert("type".into(), toml::Value::String("about".into()));
            if tc.draw(gs::booleans()) {
                link.insert(
                    "weight".into(),
                    toml::Value::Integer(tc.draw(
                        gs::integers::<i64>().min_value(0).max_value(100),
                    )),
                );
            }
            links.push(toml::Value::Table(link));
        }
        table.insert("links".into(), toml::Value::Array(links));
    }

    let mut doc = toml::to_string(&table).expect("Rust toml::to_string");
    if tc.draw(gs::booleans()) {
        doc = format!("# frontmatter comment\n{doc}# trailing comment\n");
    }
    if tc.draw(gs::booleans()) {
        doc = doc.replace('\n', "\r\n");
    }

    let rust_parsed: toml::Table =
        toml::from_str(&doc).expect("Rust parses its own output");
    let (root, err): (Option<Table>, Option<String>) =
        toml_parse.call(doc.as_str()).expect("toml.parse call");
    let root = root.unwrap_or_else(|| {
        panic!(
            "Luau toml.parse failed on valid TOML produced by Rust toml::to_string!\n\
             err: {err:?}\ndoc:\n{doc}"
        )
    });
    let luau_table = luau_fields_to_table(&root);
    assert_eq!(
        luau_table, rust_parsed,
        "Luau and Rust AST differed for doc:\n{doc}"
    );
}

#[hegel::test(test_cases = 80)]
fn toml_parse_never_throws_unhandled_error_on_arbitrary_input(tc: TestCase) {
    let (_lua, module) = load_toml_module();
    let toml_parse: Function = module.get("parse").expect("toml.parse");

    let tokens = [
        "a",
        "=",
        "\"",
        "'",
        "\"\"\"",
        "'''",
        "\\",
        "\\n",
        "\\u0041",
        "\\uD800",
        "\\x41",
        "[",
        "]",
        "[[",
        "]]",
        "{",
        "}",
        ",",
        ".",
        "#",
        "\n",
        "\r\n",
        " ",
        "\t",
        "true",
        "false",
        "123",
        "0x1f",
        "01",
        "1__2",
        "2026-01-05",
        "inf",
        "nan",
        "\x00",
        "\x7f",
    ];
    let len = tc.draw(gs::integers::<usize>().min_value(0).max_value(25));
    let mut doc = String::new();
    for _ in 0..len {
        let idx = tc.draw(
            gs::integers::<usize>()
                .min_value(0)
                .max_value(tokens.len() - 1),
        );
        doc.push_str(tokens[idx]);
    }

    // Must return `(table, nil)` or `(nil, reason)` — never raise an unhandled Lua error.
    let (root, err): (Option<Table>, Option<String>) =
        toml_parse.call(doc.as_str()).unwrap_or_else(|e| {
            panic!("toml.parse raised raw Lua error on {doc:?}: {e}")
        });
    assert!(
        root.is_some() ^ err.is_some(),
        "expected exactly one of (root, err) for {doc:?}"
    );
}
