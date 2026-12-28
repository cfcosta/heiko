//! Inputs to tools preserve the values the caller supplied.

use hegel::{TestCase, generators as gs};
use heiko_agent::validation::ArgumentSchema;
use heiko_testing::generators;
use serde_json::{Value, json};

fn compile(schema: &Value) -> ArgumentSchema {
    ArgumentSchema::new(schema).unwrap()
}

#[hegel::test(test_cases = 300)]
fn valid_arguments_reach_the_tool_unchanged(tc: TestCase) {
    let schema = tc.draw(generators::arg_schema(3));
    let value = tc.draw(generators::arg_value_for_schema(schema.clone()));
    let compiled = compile(&schema);
    compiled.check_value(&value).unwrap();
    assert_eq!(compiled.parse_model(value.clone()).unwrap(), value);
}

#[test]
fn only_model_supplied_nulls_for_missing_strict_fields_are_removed() {
    let schema = compile(&json!({
        "type":"object",
        "properties":{"rows":{"type":"array","items":{"$ref":"#/$defs/row"}}},
        "required":["rows"],
        "$defs":{"row":{"type":"object","properties":{
            "limit":{"type":"integer"},
            "flag":{"type":"boolean"},
            "title":{"type":["string","null"]}
        }, "required":["limit"]}}
    }));
    let input = json!({"rows":[{"limit":2,"flag":null,"title":null}]});
    assert!(schema.check_value(&input).is_err());
    assert_eq!(
        schema.parse_model(input).unwrap(),
        json!({"rows":[{"limit":2,"title":null}]})
    );
    assert!(
        schema
            .parse_model(json!({"rows":[{"limit":null}]}))
            .is_err()
    );

    let plain = compile(
        &json!({"type":"object","properties":{"limit":{"type":"integer"}},"additionalProperties":true}),
    );
    assert!(plain.parse_model(json!({"limit":null})).is_err());
}

#[test]
fn optional_fields_inside_an_object_variant_keep_explicit_nulls() {
    let schema = compile(&json!({
        "type":"object",
        "properties":{"action":{"anyOf":[
            {"type":"null"},
            {"type":"object","properties":{
                "checkout":{"type":"string"},
                "target":{"type":["string","null"]}},
                "required":["target"]}
        ]}},
        "required":["action"]
    }));
    let decoded = schema
        .parse_model(json!({"action":{"checkout":null,"target":null}}))
        .unwrap();
    assert_eq!(decoded, json!({"action":{"target":null}}));
    assert!(
        schema
            .parse_model(json!({"action":{"checkout":false,"target":null}}))
            .is_err()
    );
}

#[test]
fn ambiguous_nulls_do_not_pick_a_variant_by_position() {
    let schema = compile(&json!({
        "type":"object",
        "properties":{"action":{"anyOf":[
            {"type":"object","properties":{"a":{"type":"string"},"b":{"type":"null"}},"required":["b"]},
            {"type":"object","properties":{"a":{"type":"null"},"b":{"type":"string"}},"required":["a"]}
        ]}},
        "required":["action"]
    }));
    assert!(
        schema
            .parse_model(json!({"action":{"a":null,"b":null}}))
            .is_err()
    );
}

#[test]
fn invalid_values_cannot_turn_into_actions() {
    for (ty, wrong, right) in [
        ("integer", json!("7"), json!(7)),
        ("number", json!(false), json!(0.0)),
        ("boolean", json!("false"), json!(false)),
        ("boolean", json!(1), json!(true)),
        ("array", json!({"a":1}), json!([{"a":1}])),
        ("string", json!(42), json!("42")),
        ("null", json!(""), Value::Null),
    ] {
        let schema = compile(
            &json!({"type":"object","properties":{"arg":{"type":ty}},"required":["arg"]}),
        );
        for value in [wrong, Value::Null] {
            if ty == "null" && value.is_null() {
                continue;
            }
            let input = json!({"arg": value});
            let error = schema.parse_model(input.clone()).unwrap_err();
            assert!(error.to_string().contains("arg:"), "{error}");
            assert!(schema.check_value(&input).is_err());
        }
        let input = json!({"arg":right});
        assert_eq!(schema.parse_model(input.clone()).unwrap(), input);
    }
}

/// The objects in `value` (valid under `schema`) that hold a required
/// property, found by walking both together through properties and
/// array items: each as the JSON pointer to the object, its path as a
/// validation error spells it, and the required key. Values under an
/// `anyOf` are skipped, since which branch they satisfy is not known.
fn required_slots(
    schema: &Value,
    value: &Value,
    pointer: &str,
    path: &str,
    out: &mut Vec<(String, String, String)>,
) {
    if schema.get("anyOf").is_some() {
        return;
    }
    let join = |segment: &str| {
        if path.is_empty() {
            segment.to_owned()
        } else {
            format!("{path}.{segment}")
        }
    };
    match value {
        Value::Object(entries) => {
            let required = schema
                .get("required")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for key in required.iter().filter_map(Value::as_str) {
                if entries.contains_key(key) {
                    out.push((
                        pointer.to_owned(),
                        path.to_owned(),
                        key.to_owned(),
                    ));
                }
            }
            let properties =
                schema.get("properties").and_then(Value::as_object);
            for (key, entry) in entries {
                if let Some(property) = properties.and_then(|p| p.get(key)) {
                    required_slots(
                        property,
                        entry,
                        &format!("{pointer}/{key}"),
                        &join(key),
                        out,
                    );
                }
            }
        }
        Value::Array(items) => {
            if let Some(item_schema) = schema.get("items") {
                for (i, item) in items.iter().enumerate() {
                    required_slots(
                        item_schema,
                        item,
                        &format!("{pointer}/{i}"),
                        &join(&i.to_string()),
                        out,
                    );
                }
            }
        }
        _ => {}
    }
}

/// An object missing a required property fails validation, and the one
/// error line names that property by its full field path, however deep
/// (pi's `formatValidationPath` special-cases a `required` violation to
/// name the missing property itself, not just its parent).
#[hegel::test(test_cases = 300)]
fn missing_required_property_is_rejected_with_its_path(tc: TestCase) {
    // Two levels of required objects, then whatever `arg_schema` draws.
    let schema = json!({
        "type": "object",
        "properties": {"field": {
            "type": "object",
            "properties": {
                "p0": tc.draw(generators::arg_schema(2)),
                "p1": tc.draw(generators::arg_schema(2)),
            },
            "required": ["p0", "p1"],
        }},
        "required": ["field"],
    });
    let valid = tc.draw(generators::arg_value_for_schema(schema.clone()));
    let compiled = compile(&schema);
    assert!(compiled.check_value(&valid).is_ok());

    let mut slots = Vec::new();
    required_slots(&schema, &valid, "", "", &mut slots);
    // The root's `field` is always a slot; lean toward the deeper ones.
    if slots.len() > 1 && tc.draw(gs::weighted_booleans(0.8)) {
        slots.remove(0);
    }
    let (pointer, path, key) = tc.draw(gs::sampled_from(slots));
    let mut broken = valid.clone();
    broken
        .pointer_mut(&pointer)
        .and_then(Value::as_object_mut)
        .expect("the slot is an object")
        .remove(&key);
    tc.event(if path.is_empty() {
        "top level"
    } else {
        "nested"
    });
    let missing = if path.is_empty() {
        key.clone()
    } else {
        format!("{path}.{key}")
    };
    let error = compiled
        .check_value(&broken)
        .expect_err("a required property was dropped");
    let want = format!(
        "Validation failed:\n  - {missing}: \"{key}\" is a required property\n\nReceived arguments:\n"
    );
    assert!(
        error.to_string().starts_with(&want),
        "want {want:?}, got: {error}"
    );
}

#[test]
fn error_message_names_the_path_and_shows_original_arguments() {
    let schema = json!({
        "type": "object",
        "properties": {"count": {"type": "integer"}},
        "required": ["count"],
    });
    let compiled = compile(&schema);
    let args = json!({"count": "not-a-number"});
    let error = compiled.check_value(&args).unwrap_err();
    let message = error.to_string();
    assert!(
        message.starts_with("Validation failed:\n  - count: "),
        "message: {message}"
    );
    assert!(
        message.ends_with(
            "\n\nReceived arguments:\n{\n  \"count\": \"not-a-number\"\n}"
        ),
        "message: {message}"
    );
}

/// A schema `jsonschema` cannot compile — here, a `$ref` to a document
/// this crate never provides a resolver for (`jsonschema` is built with
/// `default-features = false`: no `resolve-http`/`resolve-file`, so even
/// a reachable URL cannot be fetched) — is a
/// [`heiko_agent::validation::SchemaError`], not a panic.
#[test]
fn incompatible_schema_is_a_schema_error_not_a_panic() {
    let unresolvable =
        json!({"$ref": "https://heiko-agent.invalid/does-not-exist.json"});
    let error = ArgumentSchema::new(&unresolvable)
        .expect_err("an unresolvable $ref must not compile");
    assert!(!error.to_string().is_empty());
}
