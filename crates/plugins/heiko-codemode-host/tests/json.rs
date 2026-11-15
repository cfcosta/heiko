//! Properties: JSON text → Luau → JSON, and JSON → Luau → JSON directly,
//! agree with a double-normalized serde_json oracle, empty arrays, objects
//! and nulls drawn on purpose. Trees
//! and Unicode strings are valid by construction and shrink structurally.
//! Integer literals decode iff a double holds them, drawn at the 2^53
//! boundary; text limits have boundary examples. Hegel profiles are
//! inherited from the workspace; no provider or wall-clock randomness.

use std::sync::Arc;

use common::{FakeHost, error, script, texts};
use hegel::{
    TestCase,
    generators::{self as gs, Generator as _},
};
use mlua::Lua;
use serde_json::{Map, Value, json};
use heiko_codemode_host::{json as codec, value};
use heiko_testing::block_on;

use crate::common;

/// The oracle applies documented double semantics, not the codec itself.
fn doubles(value: &Value) -> Value {
    match value {
        Value::Number(n) => {
            let n = n.as_f64().unwrap();
            if n.fract() == 0.0 && n.abs() <= (1_u64 << 53) as f64 {
                json!(n as i64)
            } else {
                json!(n)
            }
        }
        Value::Array(items) => {
            Value::Array(items.iter().map(doubles).collect())
        }
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, value)| (key.clone(), doubles(value)))
                .collect::<Map<_, _>>(),
        ),
        other => other.clone(),
    }
}

/// Restrict integer literals by construction, without filtering trees.
fn exact_integers(value: Value) -> Value {
    match value {
        Value::Number(n) if n.is_i64() || n.is_u64() => {
            json!(
                n.as_f64()
                    .unwrap()
                    .clamp(-9_007_199_254_740_992.0, 9_007_199_254_740_992.0)
                    as i64
            )
        }
        Value::Array(items) => {
            Value::Array(items.into_iter().map(exact_integers).collect())
        }
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(key, value)| (key, exact_integers(value)))
                .collect(),
        ),
        other => other,
    }
}

/// Any JSON value, with the shapes a Lua table cannot tell apart by
/// itself (empty arrays, empty objects, nulls) drawn on purpose, and
/// integers around 2^53, where a double stops holding every integer.
#[hegel::composite]
fn json_value(tc: &TestCase) -> Value {
    const EXACT: i64 = 1 << 53;
    tc.draw(hegel::one_of!(
        gs::sampled_from(vec![
            json!([]),
            json!({}),
            json!(null),
            json!([null, [], {}]),
            json!({ "a": null }),
        ]),
        gs::integers::<i64>()
            .min_value(EXACT - 2)
            .max_value(EXACT + 2)
            .map(|n| json!([n, -n])),
        gs::integers::<i64>()
            .min_value(-(EXACT << 2))
            .max_value(EXACT << 2)
            .map(|n| json!({ "n": n })),
        hegel::extras::serde_json::values(),
    ))
}

/// JSON text decoded, handed to Luau and encoded again is the value with
/// its numbers as doubles; a value handed to Luau directly, integers past
/// 2^53 included, comes back the same way.
#[hegel::test]
fn json_text_round_trip_matches_double_semantics(tc: TestCase) {
    let raw = tc.draw(json_value());
    let lua = Lua::new();
    let direct =
        value::from_lua(&lua, &value::to_lua(&lua, &raw).unwrap()).unwrap();
    assert_eq!(direct, doubles(&raw));

    let input = exact_integers(raw);
    let decoded = codec::decode(input.to_string().as_bytes()).unwrap();
    let encoded =
        codec::encode(&lua, &value::to_lua(&lua, &decoded).unwrap()).unwrap();
    let actual: Value = serde_json::from_str(&encoded).unwrap();
    assert_eq!(actual, doubles(&input));
}

/// An integer literal decodes exactly when a Luau double holds it
/// exactly, i.e. `|n| <= 2^53`, wherever it sits in the document.
#[hegel::test(test_cases = 300)]
fn integer_literals_decode_iff_a_double_holds_them(tc: TestCase) {
    const EXACT: i128 = 1 << 53;
    let n = tc.draw(hegel::one_of!(
        gs::integers::<i128>()
            .min_value(-(1 << 70))
            .max_value(1 << 70),
        gs::integers::<i128>()
            .min_value(EXACT - 3)
            .max_value(EXACT + 3),
        gs::integers::<i128>()
            .min_value(-EXACT - 3)
            .max_value(-EXACT + 3),
    ));
    let text = tc.draw(gs::sampled_from(vec![
        format!("{n}"),
        format!("[{n}]"),
        format!(r#"{{"k":[1,{{"n":{n}}}]}}"#),
    ]));
    let decoded = codec::decode(text.as_bytes());
    if n.abs() <= EXACT {
        let value = decoded.unwrap_or_else(|e| panic!("{text}: {e}"));
        assert_eq!(value, serde_json::from_str::<Value>(&text).unwrap());
    } else {
        assert!(
            decoded.unwrap_err().contains("exact range"),
            "{text} was not refused"
        );
    }
}

/// A Luau table key: an integer, a fractional number, or a string that
/// may read as one of those, or lossily as another string.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Key {
    Integer(i64),
    Number(f64),
    Bytes(&'static [u8]),
}
hegel::pretty_print_as_debug!(Key);

/// A table that encodes keeps every pair it holds: a table becomes an
/// object with one key per pair, or an array with one item per pair,
/// or it is refused. Generator: keys that become the same JSON key
/// (`1` and `"1"`, `1.5` and `"1.5"`, a byte that is not UTF-8 and
/// U+FFFD), with values that tell the pairs apart.
#[hegel::test(test_cases = 300)]
fn a_table_that_encodes_keeps_every_pair(tc: TestCase) {
    let keys: Vec<Key> = tc.draw(
        gs::vecs(gs::sampled_from(vec![
            Key::Integer(1),
            Key::Integer(2),
            Key::Number(1.5),
            Key::Bytes(b"1"),
            Key::Bytes(b"2"),
            Key::Bytes(b"1.5"),
            Key::Bytes(b"a"),
            Key::Bytes(b"\xff"),
            Key::Bytes("\u{fffd}".as_bytes()),
        ]))
        .max_size(6),
    );
    let lua = Lua::new();
    let table = lua.create_table().unwrap();
    for (n, key) in keys.iter().enumerate() {
        let key = match *key {
            Key::Integer(i) => mlua::Value::Integer(i),
            Key::Number(x) => mlua::Value::Number(x),
            Key::Bytes(bytes) => {
                mlua::Value::String(lua.create_string(bytes).unwrap())
            }
        };
        table.raw_set(key, n as i64).unwrap();
    }
    let pairs = table.pairs::<mlua::Value, mlua::Value>().count();
    match value::from_lua(&lua, &mlua::Value::Table(table)) {
        Ok(Value::Object(fields)) => assert_eq!(fields.len(), pairs),
        Ok(Value::Array(items)) => assert_eq!(items.len(), pairs),
        Ok(other) => panic!("a table encoded as {other}"),
        Err(error) => assert!(error.contains("key"), "{error}"),
    }
}

/// Shrunk from `a_table_that_encodes_keeps_every_pair`: `{[1] = 0,
/// ["1"] = 1}` is no sequence, and both of its keys are `"1"` in JSON,
/// so it is refused instead of losing one.
#[test]
fn keys_that_are_one_json_key_are_refused() {
    let lua = Lua::new();
    let table: mlua::Value =
        lua.load(r#"return { [1] = 0, ["1"] = 1 }"#).eval().unwrap();
    let error = value::from_lua(&lua, &table).unwrap_err();
    assert!(error.contains(r#""1""#), "{error}");
}

#[test]
fn text_limits_apply_before_decode_and_during_encode() {
    let lua = Lua::new();
    let fits = "x".repeat(codec::MAX_BYTES - 2);
    let value = mlua::Value::String(lua.create_string(&fits).unwrap());
    let text = codec::encode(&lua, &value).unwrap();
    assert_eq!(text.len(), codec::MAX_BYTES);
    assert_eq!(codec::decode(text.as_bytes()).unwrap(), json!(fits));
    let too_large = mlua::Value::String(
        lua.create_string("x".repeat(codec::MAX_BYTES - 1)).unwrap(),
    );
    assert!(
        codec::encode(&lua, &too_large)
            .unwrap_err()
            .contains("byte limit")
    );
    assert!(
        codec::decode(&vec![b' '; codec::MAX_BYTES + 1])
            .unwrap_err()
            .contains("byte limit")
    );
}

#[test]
fn globals_preserve_shapes_and_raise_catchable_errors() {
    block_on(async {
        let host = Arc::new(FakeHost::default());
        let result = script(
            &host,
            r#"local value = json.decode('{"a":null,"b":[],"c":{}}')
               assert(value.a == json.null and #value.b == 0)
               local ok, err = pcall(function() json.decode('{') end)
               assert(not ok and type(err) == 'string')
               return json.encode(value)"#,
        )
        .await;
        assert!(!result.is_error(), "{:?}", result.failure);
        assert_eq!(texts(&result), [r#"{"a":null,"b":[],"c":{}}"#]);
        for code in [
            "json.decode(1)",
            "json.encode(function() end)",
            "local t = {}; t.self = t; json.encode(t)",
            "json.decode(string.char(255))",
        ] {
            let result = script(&host, code).await;
            assert!(result.is_error(), "{code}");
            assert!(error(&result).contains("json."), "{}", error(&result));
        }
    });
}
