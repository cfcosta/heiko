//! Pure NDJSON parser for `claude -p --output-format stream-json --verbose
//! --include-partial-messages`.

use heiko_ai::message::{Usage, UsageCost};
use serde_json::Value;

/// Parsed high-level events emitted by one line of Claude Code `stream-json`.
#[derive(Debug, Clone, PartialEq)]
pub enum ClaudeEvent {
    Init {
        session_id: String,
    },
    TextDelta(String),
    ThinkingDelta(String),
    AssistantText(String),
    AssistantThinking(String),
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    ToolResult {
        tool_use_id: String,
        text: String,
        details: Option<Value>,
        is_error: bool,
    },
    Result {
        session_id: Option<String>,
        text: String,
        is_error: bool,
        usage: Usage,
    },
}

/// Parses one NDJSON line from Claude Code's `stream-json` stdout into zero
/// or more [`ClaudeEvent`]s. Unrecognized or non-JSON lines are ignored.
pub fn parse_line(line: &str) -> Vec<ClaudeEvent> {
    let Ok(val) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    let Some(kind) = val.get("type").and_then(Value::as_str) else {
        return Vec::new();
    };
    match kind {
        "system" => parse_system(&val),
        "stream_event" => parse_stream_event(&val),
        "assistant" => parse_assistant(&val),
        "user" => parse_user(&val),
        "result" => parse_result(&val),
        _ => Vec::new(),
    }
}

fn parse_system(val: &Value) -> Vec<ClaudeEvent> {
    if val.get("subtype").and_then(Value::as_str) == Some("init")
        && let Some(sid) = val.get("session_id").and_then(Value::as_str)
        && !sid.is_empty()
    {
        return vec![ClaudeEvent::Init {
            session_id: sid.to_owned(),
        }];
    }
    Vec::new()
}

fn parse_stream_event(val: &Value) -> Vec<ClaudeEvent> {
    let Some(ev) = val.get("event") else {
        return Vec::new();
    };
    if ev.get("type").and_then(Value::as_str) != Some("content_block_delta") {
        return Vec::new();
    }
    let Some(delta) = ev.get("delta") else {
        return Vec::new();
    };
    match delta.get("type").and_then(Value::as_str) {
        Some("text_delta") => delta
            .get("text")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| ClaudeEvent::TextDelta(s.to_owned()))
            .into_iter()
            .collect(),
        Some("thinking_delta") => delta
            .get("thinking")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| ClaudeEvent::ThinkingDelta(s.to_owned()))
            .into_iter()
            .collect(),
        _ => Vec::new(),
    }
}

fn parse_assistant(val: &Value) -> Vec<ClaudeEvent> {
    let Some(content) = val
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for block in content {
        match block.get("type").and_then(Value::as_str) {
            Some("tool_use") => {
                let id = block
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let name = block
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("tool")
                    .to_owned();
                let input = block
                    .get("input")
                    .cloned()
                    .unwrap_or_else(|| Value::Object(Default::default()));
                if !id.is_empty() {
                    out.push(ClaudeEvent::ToolUse { id, name, input });
                }
            }
            Some("text") => {
                if let Some(text) = block
                    .get("text")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    out.push(ClaudeEvent::AssistantText(text.to_owned()));
                }
            }
            Some("thinking") => {
                if let Some(thinking) = block
                    .get("thinking")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    out.push(ClaudeEvent::AssistantThinking(
                        thinking.to_owned(),
                    ));
                }
            }
            _ => {}
        }
    }
    out
}

fn parse_user(val: &Value) -> Vec<ClaudeEvent> {
    let Some(content) = val
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let details = val.get("tool_use_result").cloned();
    let mut out = Vec::new();
    for block in content {
        if block.get("type").and_then(Value::as_str) != Some("tool_result") {
            continue;
        }
        let Some(id) = block.get("tool_use_id").and_then(Value::as_str) else {
            continue;
        };
        let is_error = block
            .get("is_error")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let text = extract_tool_result_text(block.get("content"));
        out.push(ClaudeEvent::ToolResult {
            tool_use_id: id.to_owned(),
            text,
            details: details.clone(),
            is_error,
        });
    }
    out
}

fn extract_tool_result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| {
                if item.get("type").and_then(Value::as_str) == Some("text") {
                    item.get("text").and_then(Value::as_str)
                } else {
                    item.as_str()
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Some(other) if !other.is_null() => other.to_string(),
        _ => String::new(),
    }
}

fn parse_result(val: &Value) -> Vec<ClaudeEvent> {
    let session_id = val
        .get("session_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let is_error = val
        .get("is_error")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let text = val
        .get("result")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let usage = parse_usage(val);
    vec![ClaudeEvent::Result {
        session_id,
        text,
        is_error,
        usage,
    }]
}

fn parse_usage(val: &Value) -> Usage {
    let u = val.get("usage");
    let input = u
        .and_then(|u| u.get("input_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let output = u
        .and_then(|u| u.get("output_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_read = u
        .and_then(|u| u.get("cache_read_input_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_write = u
        .and_then(|u| u.get("cache_creation_input_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let reasoning = u
        .and_then(|u| u.pointer("/output_tokens_details/thinking_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let total_cost = val
        .get("total_cost_usd")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    Usage {
        input,
        output,
        cache_read,
        cache_write,
        reasoning: (reasoning > 0).then_some(reasoning),
        total_tokens: input + output + cache_read + cache_write,
        cost: UsageCost {
            total: total_cost,
            ..UsageCost::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn parses_claude_stream_json_events() {
        let init = parse_line(
            r#"{"type":"system","subtype":"init","session_id":"sid-1"}"#,
        );
        assert_eq!(
            init,
            vec![ClaudeEvent::Init {
                session_id: "sid-1".into()
            }]
        );

        let delta = parse_line(
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hi"}}}"#,
        );
        assert_eq!(delta, vec![ClaudeEvent::TextDelta("hi".into())]);

        let tool_use = parse_line(
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tu_1","name":"Read","input":{"file_path":"a.txt"}}]}}"#,
        );
        assert_eq!(
            tool_use,
            vec![ClaudeEvent::ToolUse {
                id: "tu_1".into(),
                name: "Read".into(),
                input: json!({ "file_path": "a.txt" }),
            }]
        );

        let tool_res = parse_line(
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tu_1","content":"hello"}]},"tool_use_result":{"file":{"numLines":1}}}"#,
        );
        assert_eq!(
            tool_res,
            vec![ClaudeEvent::ToolResult {
                tool_use_id: "tu_1".into(),
                text: "hello".into(),
                details: Some(json!({ "file": { "numLines": 1 } })),
                is_error: false,
            }]
        );

        let res = parse_line(
            r#"{"type":"result","session_id":"sid-1","is_error":false,"result":"done","total_cost_usd":0.05,"usage":{"input_tokens":10,"output_tokens":20,"cache_read_input_tokens":5,"cache_creation_input_tokens":2}}"#,
        );
        assert_eq!(res.len(), 1);
        match &res[0] {
            ClaudeEvent::Result {
                session_id,
                text,
                is_error,
                usage,
            } => {
                assert_eq!(session_id.as_deref(), Some("sid-1"));
                assert_eq!(text, "done");
                assert!(!is_error);
                assert_eq!(usage.input, 10);
                assert_eq!(usage.output, 20);
                assert_eq!(usage.cache_read, 5);
                assert_eq!(usage.cache_write, 2);
                assert!((usage.cost.total - 0.05).abs() < 1e-9);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }
}
