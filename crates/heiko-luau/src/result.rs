//! What a script leaves: its output, its calls and its writes, and the
//! result the model reads.

use std::{path::PathBuf, time::Duration};

use heiko_agent::output::{Spill, budget_items, estimate_tokens};
use heiko_ai::message::Usage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{image::Image, store::Writes};

/// The most call rows a result keeps.
pub const MAX_CALL_ROWS: usize = 256;

/// A row's `args` preview is cut at this many characters.
pub const MAX_ARGS_CHARS: usize = 2_000;

/// A row's `error` is cut at this many characters.
pub const MAX_ERROR_CHARS: usize = 500;

/// The most bytes of output a result's details keep for the card; past
/// it, items keep [`CUT_HEAD_BYTES`] of their text.
pub const MAX_OUTPUT_DETAIL_BYTES: usize = 256 * 1024;

/// How much of an item's text the details keep once past
/// [`MAX_OUTPUT_DETAIL_BYTES`].
pub const CUT_HEAD_BYTES: usize = 1024;

/// The most bytes the rows' results keep between them; past it, a row
/// keeps none and its tool's line says only what its arguments do.
pub const MAX_RESULTS_BYTES: usize = 256 * 1024;

/// What a nested call returned, as its row keeps it for the card: its
/// text and details, as its tool's plugin draws a top-level call from
/// them, and a digest of the value the script got, which tells an output
/// item that only gives that value back.
#[derive(Debug, Clone, PartialEq)]
pub struct Returned {
    /// Cut at [`heiko_ui_plugin::NESTED_TEXT_CHARS`].
    pub text: String,
    /// Kept when small ([`heiko_ui_plugin::nested_details`]).
    pub details: Option<Value>,
    /// [`digest`] of the value the script got.
    pub value: String,
}

impl Returned {
    /// What the call `text`, `details` and the script's `value` keep.
    pub fn new(text: &str, details: Option<&Value>, value: &Value) -> Self {
        Self {
            text: text
                .chars()
                .take(heiko_ui_plugin::NESTED_TEXT_CHARS)
                .collect(),
            details: heiko_ui_plugin::nested_details(details),
            value: digest(value),
        }
    }

    /// Bytes it takes in the details.
    pub fn bytes(&self) -> usize {
        self.text.len()
            + self.value.len()
            + self.details.as_ref().map_or(0, |details| {
                serde_json::to_vec(details).map_or(0, |bytes| bytes.len())
            })
    }

    pub fn to_json(&self) -> Value {
        json!({ "text": self.text, "details": self.details, "value": self.value })
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        Some(Self {
            text: value.get("text")?.as_str()?.to_owned(),
            details: value.get("details").filter(|d| !d.is_null()).cloned(),
            value: value.get("value")?.as_str()?.to_owned(),
        })
    }
}

/// A digest of `value` that does not depend on the order of its keys:
/// a table that went through Luau and back has the same.
pub fn digest(value: &Value) -> String {
    use sha2::{Digest, Sha256};
    fn sorted(value: &Value) -> Value {
        match value {
            Value::Object(fields) => {
                let mut keys: Vec<&String> = fields.keys().collect();
                keys.sort();
                Value::Object(
                    keys.into_iter()
                        .map(|key| (key.clone(), sorted(&fields[key])))
                        .collect(),
                )
            }
            Value::Array(items) => {
                Value::Array(items.iter().map(sorted).collect())
            }
            // A whole float and its integer are one number to Luau.
            Value::Number(n) => match n.as_f64() {
                Some(f) if f.fract() == 0.0 && f.abs() < 9.0e15 => {
                    json!(f as i64)
                }
                _ => value.clone(),
            },
            other => other.clone(),
        }
    }
    let hash = Sha256::digest(sorted(value).to_string().as_bytes());
    hash[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// One output item, in the order the script made it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// A string, as the script gave it.
    Text(String),
    /// Any other value, as compact JSON.
    Json(String),
    Image(Image),
}

impl Item {
    /// The text the model reads for it; none for an image.
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) | Self::Json(text) => Some(text),
            Self::Image(_) => None,
        }
    }

    /// The item for the model: a JSON value is text there.
    fn for_model(self) -> Self {
        match self {
            Self::Json(text) => Self::Text(text),
            other => other,
        }
    }
}

/// How a nested call went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallStatus {
    /// Still running; a finished script reports these as cancelled.
    Running,
    Ok,
    Error,
    /// The script ended, timed out or was cancelled first.
    Cancelled,
}

impl CallStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Ok => "ok",
            Self::Error => "error",
            Self::Cancelled => "cancelled",
        }
    }

    /// The status [`Self::as_str`] names.
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "running" => Self::Running,
            "ok" => Self::Ok,
            "error" => Self::Error,
            "cancelled" => Self::Cancelled,
            _ => return None,
        })
    }
}

/// One nested call: a tool call, or a decider request (`decide.predicate`, ...).
#[derive(Debug, Clone, PartialEq)]
pub struct CallRow {
    pub id: String,
    pub name: String,
    /// Compact JSON, cut at [`MAX_ARGS_CHARS`].
    pub args: String,
    pub status: CallStatus,
    pub ms: u64,
    /// Cut at [`MAX_ERROR_CHARS`].
    pub error: Option<String>,
    /// Reported US dollars for the decider or all admitted infer attempts.
    pub cost: Option<f64>,
    /// Reported cost may be partial when an inference attempt has no final usage.
    pub usage_uncertain: bool,
    /// What it returned, for the card; none past [`MAX_RESULTS_BYTES`].
    pub result: Option<Returned>,
}

impl CallRow {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "args": self.args,
            "status": self.status.as_str(),
            "ms": self.ms,
            "error": self.error,
            "cost": self.cost,
            "usage_uncertain": self.usage_uncertain,
            "result": self.result.as_ref().map(Returned::to_json),
        })
    }
}

/// Why a script failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// A Lua error, with its line where Luau gave one.
    Error(String),
    TimedOut {
        timeout_ms: u64,
    },
    Cancelled,
    /// The VM could not be set up.
    Sandbox(String),
}

impl Failure {
    /// The failure's first line in the result.
    pub fn head(&self) -> String {
        match self {
            Self::Error(message) => message.clone(),
            Self::TimedOut { timeout_ms } => format!(
                "Script timed out: it ran past its timeout_ms of {timeout_ms} \
                 ms."
            ),
            Self::Cancelled => {
                "Script cancelled: the run was cancelled before the script \
                 finished."
                    .into()
            }
            Self::Sandbox(message) => {
                format!("Script sandbox failed: {message}")
            }
        }
    }
}

/// A symbolic output artifact designated via `final_artifact(id)` (RLM
/// `FINAL_VAR`), allowing scripts to emit unbounded outputs without
/// autoregressive regeneration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FinalArtifact {
    pub handle: String,
    pub id: String,
    pub digest: String,
    pub size_bytes: u64,
}

/// A finished script.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub failure: Option<Failure>,
    pub wall: Duration,
    pub items: Vec<Item>,
    /// At most [`MAX_CALL_ROWS`], in the order calls started.
    pub calls: Vec<CallRow>,
    /// Every call the script made, rows or not.
    pub calls_total: usize,
    /// The script's store writes; `None` when it failed.
    pub store: Option<Writes>,
    /// The decider and returned inference usage for display, summed once each.
    pub usage: Usage,
    /// Optional symbolic final artifact designated by `final_artifact(id)`.
    pub final_artifact: Option<FinalArtifact>,
}

/// The result the model reads.
#[derive(Debug, Clone, PartialEq)]
pub struct Rendered {
    pub content: Vec<Item>,
    pub is_error: bool,
    pub details: Value,
}

impl Outcome {
    pub fn is_error(&self) -> bool {
        self.failure.is_some()
    }

    /// The last item of a failed script's output.
    pub fn failure_text(&self) -> Option<String> {
        let failure = self.failure.as_ref()?;
        let summary = if self.calls.is_empty() {
            "No tool calls were made.".to_owned()
        } else {
            let mut list = self
                .calls
                .iter()
                .map(|row| format!("{} ({})", row.name, row.status.as_str()))
                .collect::<Vec<_>>()
                .join(", ");
            let more = self.calls_total.saturating_sub(self.calls.len());
            if more > 0 {
                list.push_str(&format!(", and {more} more"));
            }
            format!(
                "Tool calls made before the failure (they are not undone): \
                 {list}"
            )
        };
        Some(format!("Script error:\n{}\n\n{summary}", failure.head()))
    }

    /// The details: `{ calls, complete, output, store, usage, wall_ms }`.
    pub fn details(&self) -> Value {
        json!({
            "calls": self.calls.iter().map(CallRow::to_json).collect::<Vec<_>>(),
            "complete": self.calls_total <= self.calls.len(),
            "output": output_details(&self.items),
            "store": self.store,
            "usage": self.usage,
            "wall_ms": self.wall.as_millis() as u64,
            "final_artifact": self.final_artifact,
        })
    }

    /// The result, with the text cut to `max_output_tokens`. A cut
    /// writes the full text to a file under `$TMPDIR`.
    pub fn render(&self, max_output_tokens: u64) -> Rendered {
        let header = format!(
            "{}\nWall time {:.1} seconds\nOutput:\n",
            if self.is_error() {
                "Script failed"
            } else {
                "Script completed"
            },
            self.wall.as_secs_f64()
        );
        let mut items: Vec<Item> =
            self.items.iter().cloned().map(Item::for_model).collect();
        if let Some(text) = self.failure_text() {
            items.push(Item::Text(text));
        }
        let mut content = vec![Item::Text(header)];
        content.extend(budget(items, max_output_tokens, |full| {
            Spill::temp("heiko-codemode").write(full.as_bytes(), "txt")
        }));
        Rendered {
            content,
            is_error: self.is_error(),
            details: self.details(),
        }
    }

    /// Renders the result, delegating over-budget text to `spill` (e.g.
    /// `heiko-artifacts`) instead of writing a `$TMPDIR` file.
    pub fn render_with_spill(
        &self,
        max_output_tokens: u64,
        spill: impl FnOnce(&str) -> String,
    ) -> Rendered {
        let header = format!(
            "{}\nWall time {:.1} seconds\nOutput:\n",
            if self.is_error() {
                "Script failed"
            } else {
                "Script completed"
            },
            self.wall.as_secs_f64()
        );
        let mut items: Vec<Item> =
            self.items.iter().cloned().map(Item::for_model).collect();
        if let Some(text) = self.failure_text() {
            items.push(Item::Text(text));
        }
        let mut content = vec![Item::Text(header)];
        content.extend(budget_with_spill(items, max_output_tokens, spill));
        Rendered {
            content,
            is_error: self.is_error(),
            details: self.details(),
        }
    }
}

/// Like [`budget`], but when the text items exceed `max_tokens`, calls `spill`
/// with the full joined text and uses its returned string as the replacement
/// text item (preserving all image items in order after it).
pub fn budget_with_spill(
    items: Vec<Item>,
    max_tokens: u64,
    spill: impl FnOnce(&str) -> String,
) -> Vec<Item> {
    let total: u64 = items
        .iter()
        .filter_map(Item::text)
        .map(estimate_tokens)
        .sum();
    if total <= max_tokens {
        return items;
    }
    let mut texts = Vec::new();
    let mut rest = Vec::new();
    for item in items {
        match item {
            Item::Text(text) | Item::Json(text) => texts.push(text),
            image @ Item::Image(_) => rest.push(image),
        }
    }
    let full = texts.join("\n");
    if estimate_tokens(&full) <= max_tokens {
        let mut out = vec![Item::Text(full)];
        out.extend(rest);
        return out;
    }
    let mut out = vec![Item::Text(spill(&full))];
    out.extend(rest);
    out
}

/// The text items of `items`, cut to `max_tokens` if they pass it; a
/// cut merges them into one item, with the images after it. `save`
/// keeps the full text and returns where.
pub fn budget(
    items: Vec<Item>,
    max_tokens: u64,
    save: impl FnOnce(&str) -> std::io::Result<PathBuf>,
) -> Vec<Item> {
    budget_items(
        items,
        max_tokens,
        Item::text,
        |item| match item {
            Item::Text(text) | Item::Json(text) => Ok(text),
            image @ Item::Image(_) => Err(image),
        },
        Item::Text,
        save,
    )
}

/// The output as the card shows it, item by item: `{ kind: "text",
/// text }`, `{ kind: "json", value }` or `{ kind: "image", mime, bytes }`.
/// Past [`MAX_OUTPUT_DETAIL_BYTES`], a text or JSON item keeps only its
/// head as `text`, with `bytes` and `cut: true`; the model's result has
/// all of it.
pub fn output_details(items: &[Item]) -> Vec<Value> {
    let mut left = MAX_OUTPUT_DETAIL_BYTES;
    items
        .iter()
        .map(|item| {
            let (kind, text) = match item {
                Item::Text(text) => ("text", text),
                Item::Json(text) => ("json", text),
                Item::Image(image) => {
                    return json!({
                        "kind": "image",
                        "mime": image.mime_type,
                        // Base64: three bytes per four characters,
                        // less the padding.
                        "bytes": image.data.len() / 4 * 3
                            - image.data.bytes().rev().take_while(|&b| b == b'=').count(),
                    });
                }
            };
            if text.len() > left {
                left = 0;
                return json!({
                    "kind": kind,
                    "text": head(text, CUT_HEAD_BYTES),
                    "bytes": text.len(),
                    "cut": true,
                });
            }
            left -= text.len();
            match item {
                Item::Json(text) => json!({
                    "kind": "json",
                    "value": serde_json::from_str::<Value>(text)
                        .unwrap_or(Value::Null),
                }),
                _ => json!({ "kind": "text", "text": text }),
            }
        })
        .collect()
}

/// The first `max` bytes of `text`, cut back to a character boundary.
fn head(text: &str, max: usize) -> &str {
    &text[..text.floor_char_boundary(max)]
}

/// `text` cut to `max` characters, with `…` in place of the rest.
pub fn preview(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    if max == 0 {
        return String::new();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}
