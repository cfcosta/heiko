//! What a script printed (`text(...)`), as its card shows it behind
//! "Show what it printed": plain output lines, as a command's are. The
//! items come from the result's details
//! ([`crate::result::output_details`]). An item that only gives back
//! what one of the script's calls returned is not printed: that call's
//! own row shows it, as its tool draws it.

use serde_json::Value;

use crate::result::{digest, preview};

/// The printed lines of a result's `details`, and which of them are
/// not the script's own (what the card left out of a long item, an
/// image's size): drawn quiet. `returned` are the digests of what the
/// calls returned ([`crate::result::Returned::value`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Printed {
    pub lines: Vec<String>,
    pub quiet: Vec<usize>,
}

impl Printed {
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

/// The most characters a line of a JSON value takes.
const JSON_LINE: usize = 400;

/// What the script printed past what its calls returned.
pub fn printed(details: &Value, returned: &[&str]) -> Printed {
    let mut out = Printed::default();
    let Some(output) = details.get("output").and_then(Value::as_array) else {
        return out;
    };
    let given_back = |value: &Value| returned.contains(&digest(value).as_str());
    for item in output {
        let text = item.get("text").and_then(Value::as_str);
        let bytes = item.get("bytes").and_then(Value::as_u64).unwrap_or(0);
        match item.get("kind").and_then(Value::as_str) {
            _ if item.get("cut").and_then(Value::as_bool) == Some(true) => {
                out.lines.extend(
                    text.unwrap_or_default().lines().map(str::to_owned),
                );
                out.quiet.push(out.lines.len());
                out.lines.push(format!(
                    "[the card keeps the head of {}]",
                    size(bytes as usize)
                ));
            }
            Some("text") => {
                let Some(text) = text else { continue };
                if given_back(&Value::String(text.to_owned())) {
                    continue;
                }
                out.lines.extend(text.lines().map(str::to_owned));
            }
            Some("json") => {
                let Some(value) = item.get("value") else {
                    continue;
                };
                if given_back(value) {
                    continue;
                }
                out.lines.push(preview(&value.to_string(), JSON_LINE));
            }
            Some("image") => {
                let mime = item.get("mime").and_then(Value::as_str);
                out.quiet.push(out.lines.len());
                out.lines.push(format!(
                    "[image · {} · {}]",
                    mime.unwrap_or("image"),
                    size(bytes as usize)
                ));
            }
            _ => {}
        }
    }
    out
}

/// `bytes` for a person: `512 B`, `7.5 KB`, `1.2 MB`.
pub fn size(bytes: usize) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}
