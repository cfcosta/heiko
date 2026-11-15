//! What an agent's `mcp` triggers keep and fire (ADR 0037): a trigger
//! watches one MCP resource, reads it each time its server says it
//! changed, and fires when what it reads differs from what it read last.
//!
//! The first read only records what is there, as a poll's first call
//! does; after that, each read that changes fires one event, its id the
//! resource and a digest of what it read, its data what it read.

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use heiko_agents::TriggerKind;

/// What heiko keeps of one `mcp` trigger across restarts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Watched {
    /// What it watches: a trigger that changes starts over.
    pub kind: TriggerKind,
    /// The digest of what it read last, once it read.
    #[serde(default)]
    pub digest: Option<String>,
    /// Why it last failed: its watch, or a read.
    #[serde(default)]
    pub error: Option<String>,
}

impl Watched {
    /// A trigger of `kind` that has not read yet.
    pub fn new(kind: TriggerKind) -> Self {
        Self {
            kind,
            digest: None,
            error: None,
        }
    }
}

/// What a `resources/read` gives an event: each content's text, as
/// JSON when its type says it is; a blob as its type and size. One
/// content is itself, more a list.
pub fn contents(read: &Value) -> Value {
    let contents: Vec<Value> = read
        .get("contents")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(content)
        .collect();
    match <[Value; 1]>::try_from(contents) {
        Ok([one]) => one,
        Err(many) => Value::Array(many),
    }
}

fn content(item: &Value) -> Value {
    let mime = item.get("mimeType").and_then(Value::as_str);
    if let Some(text) = item.get("text").and_then(Value::as_str) {
        let json = mime.is_some_and(|mime| mime.contains("json"));
        return json
            .then(|| serde_json::from_str(text).ok())
            .flatten()
            .unwrap_or_else(|| Value::String(text.to_owned()));
    }
    let bytes = item
        .get("blob")
        .and_then(Value::as_str)
        .and_then(|blob| {
            base64::engine::general_purpose::STANDARD.decode(blob).ok()
        })
        .map_or(0, |bytes| bytes.len());
    json!({ "mimeType": mime, "bytes": bytes })
}

/// The digest of `contents`: whether a read differs from the last. Keys
/// go in their sorted order, as JSON's equality has them in none.
pub fn digest(contents: &Value) -> String {
    let hash = Sha256::digest(sorted(contents).to_string().as_bytes());
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `value` with each object's keys sorted, at every depth.
fn sorted(value: &Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut fields: Vec<(&String, &Value)> = object.iter().collect();
            fields.sort_by_key(|(key, _)| *key);
            Value::Object(
                fields
                    .into_iter()
                    .map(|(key, value)| (key.clone(), sorted(value)))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
        other => other.clone(),
    }
}

/// The id of the event a read of `uri` with `digest` fires.
pub fn event_id(uri: &str, digest: &str) -> String {
    format!("{uri}:{}", &digest[..digest.len().min(12)])
}

#[cfg(test)]
mod tests {
    use hegel::generators as gs;

    use super::*;

    /// A read of one JSON content whose text is `fields`, `inner` an
    /// object within it, each in the order given.
    fn read(fields: &[(String, i64)], inner: &[(String, i64)]) -> Value {
        let object = |fields: &[(String, i64)]| {
            let body: Vec<String> = fields
                .iter()
                .map(|(key, value)| format!("{key:?}:{value}"))
                .collect();
            format!("{{{}}}", body.join(","))
        };
        let text = format!(
            "{{\"inner\":{},\"fields\":{}}}",
            object(inner),
            object(fields)
        );
        json!({ "contents": [{
            "uri": "ci://x",
            "mimeType": "application/json",
            "text": text,
        }] })
    }

    /// `{"a":1,"b":2}` read back as `{"b":2,"a":1}` is no change.
    #[test]
    fn keys_in_another_order_are_no_change() {
        let one = |text: &str| {
            contents(&json!({ "contents": [{
                "mimeType": "application/json",
                "text": text,
            }] }))
        };
        let before = one(r#"{"a":1,"b":{"c":3,"d":4}}"#);
        let after = one(r#"{"b":{"d":4,"c":3},"a":1}"#);
        assert_eq!(digest(&before), digest(&after));
        assert_ne!(digest(&before), digest(&one(r#"{"a":1,"b":2}"#)));
    }

    /// Two reads of equal JSON have equal digests, whatever order their
    /// keys come in at any depth: a server that reorders keys changes
    /// nothing, and fires no event.
    #[hegel::test(test_cases = 300)]
    fn equal_json_gives_an_equal_digest(tc: hegel::TestCase) {
        let keys = ["a", "b", "c", "d", "e"];
        let values: Vec<i64> = tc.draw(
            gs::vecs(gs::integers::<i64>().min_value(-9).max_value(9))
                .min_size(keys.len())
                .max_size(keys.len()),
        );
        let fields: Vec<(String, i64)> = keys
            .iter()
            .zip(&values)
            .map(|(key, value)| ((*key).to_owned(), *value))
            .collect();
        let first = tc.draw(gs::permutations(fields.clone()));
        let second = tc.draw(gs::permutations(fields.clone()));
        let inner = tc.draw(gs::permutations(fields.clone()));
        let before = contents(&read(&first, &fields));
        let after = contents(&read(&second, &inner));
        assert_eq!(before, after);
        assert_eq!(digest(&before), digest(&after));
    }
}
