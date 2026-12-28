//! Pure NDJSON parser for `claude -p --output-format stream-json --verbose
//! --include-partial-messages`.

use heiko_ai_types::message::{Usage, UsageCost};
use serde::{Deserialize, de::IgnoredAny};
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

#[derive(Deserialize)]
#[serde(tag = "type")]
enum WireLine {
    #[serde(rename = "system")]
    System {
        #[serde(default)]
        subtype: Option<String>,
        #[serde(default)]
        session_id: Option<String>,
    },
    #[serde(rename = "stream_event")]
    StreamEvent {
        #[serde(default)]
        event: Option<WireStreamEvent>,
    },
    #[serde(rename = "assistant")]
    Assistant {
        #[serde(default)]
        message: Option<WireAssistantMessage>,
    },
    #[serde(rename = "user")]
    User {
        #[serde(default)]
        message: Option<WireUserMessage>,
        #[serde(default)]
        tool_use_result: Option<Value>,
    },
    #[serde(rename = "result")]
    Result {
        #[serde(default)]
        session_id: Option<String>,
        #[serde(default)]
        is_error: Option<bool>,
        #[serde(default)]
        result: Option<String>,
        #[serde(default)]
        total_cost_usd: Option<f64>,
        #[serde(default)]
        usage: Option<WireUsage>,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum WireStreamEvent {
    #[serde(rename = "content_block_delta")]
    ContentBlockDelta {
        #[serde(default)]
        delta: Option<WireStreamDelta>,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum WireStreamDelta {
    #[serde(rename = "text_delta")]
    TextDelta {
        #[serde(default)]
        text: Option<String>,
    },
    #[serde(rename = "thinking_delta")]
    ThinkingDelta {
        #[serde(default)]
        thinking: Option<String>,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize, Default)]
struct WireAssistantMessage {
    #[serde(default)]
    content: Vec<WireAssistantBlock>,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum WireAssistantBlock {
    #[serde(rename = "tool_use")]
    ToolUse {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        name: Option<String>,
        #[serde(default = "default_empty_object")]
        input: Value,
    },
    #[serde(rename = "text")]
    Text {
        #[serde(default)]
        text: Option<String>,
    },
    #[serde(rename = "thinking")]
    Thinking {
        #[serde(default)]
        thinking: Option<String>,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize, Default)]
struct WireUserMessage {
    #[serde(default)]
    content: Vec<WireUserBlock>,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum WireUserBlock {
    #[serde(rename = "tool_result")]
    ToolResult {
        #[serde(default)]
        tool_use_id: Option<String>,
        #[serde(default)]
        is_error: Option<bool>,
        #[serde(default)]
        content: Option<WireToolResultContent>,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum WireToolResultContent {
    Text(String),
    Parts(Vec<WireToolResultPart>),
    Other(Value),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum WireToolResultPart {
    Text(String),
    Block(WireToolResultBlock),
    #[allow(dead_code)]
    Other(IgnoredAny),
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum WireToolResultBlock {
    #[serde(rename = "text")]
    Text {
        #[serde(default)]
        text: Option<String>,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize, Default)]
struct WireUsage {
    #[serde(default)]
    input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens: Option<u64>,
    #[serde(default)]
    cache_read_input_tokens: Option<u64>,
    #[serde(default)]
    cache_creation_input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens_details: Option<WireOutputTokensDetails>,
}

#[derive(Deserialize, Default)]
struct WireOutputTokensDetails {
    #[serde(default)]
    thinking_tokens: Option<u64>,
}

fn default_empty_object() -> Value {
    Value::Object(Default::default())
}

/// Parses one NDJSON line from Claude Code's `stream-json` stdout into zero
/// or more [`ClaudeEvent`]s. Unrecognized or non-JSON lines are ignored.
pub fn parse_line(line: &str) -> Vec<ClaudeEvent> {
    let Ok(wire) = serde_json::from_str::<WireLine>(line) else {
        return Vec::new();
    };
    match wire {
        WireLine::System {
            subtype,
            session_id,
        } => {
            if subtype.as_deref() == Some("init")
                && let Some(session_id) = session_id.filter(|s| !s.is_empty())
            {
                vec![ClaudeEvent::Init { session_id }]
            } else {
                Vec::new()
            }
        }
        WireLine::StreamEvent {
            event:
                Some(WireStreamEvent::ContentBlockDelta { delta: Some(delta) }),
        } => match delta {
            WireStreamDelta::TextDelta { text: Some(text) }
                if !text.is_empty() =>
            {
                vec![ClaudeEvent::TextDelta(text)]
            }
            WireStreamDelta::ThinkingDelta {
                thinking: Some(thinking),
            } if !thinking.is_empty() => {
                vec![ClaudeEvent::ThinkingDelta(thinking)]
            }
            _ => Vec::new(),
        },
        WireLine::Assistant {
            message: Some(message),
        } => parse_assistant(message),
        WireLine::User {
            message: Some(message),
            tool_use_result,
        } => parse_user(message, tool_use_result),
        WireLine::Result {
            session_id,
            is_error,
            result,
            total_cost_usd,
            usage,
        } => vec![ClaudeEvent::Result {
            session_id: session_id.filter(|s| !s.is_empty()),
            text: result.unwrap_or_default(),
            is_error: is_error.unwrap_or(false),
            usage: usage
                .unwrap_or_default()
                .into_usage(total_cost_usd.unwrap_or(0.0)),
        }],
        WireLine::StreamEvent { .. }
        | WireLine::Assistant { .. }
        | WireLine::User { .. }
        | WireLine::Other => Vec::new(),
    }
}

fn parse_assistant(message: WireAssistantMessage) -> Vec<ClaudeEvent> {
    let mut out = Vec::new();
    for block in message.content {
        match block {
            WireAssistantBlock::ToolUse { id, name, input } => {
                if let Some(id) = id.filter(|s| !s.is_empty()) {
                    out.push(ClaudeEvent::ToolUse {
                        id,
                        name: name.unwrap_or_else(|| "tool".to_owned()),
                        input,
                    });
                }
            }
            WireAssistantBlock::Text { text: Some(text) }
                if !text.is_empty() =>
            {
                out.push(ClaudeEvent::AssistantText(text));
            }
            WireAssistantBlock::Thinking {
                thinking: Some(thinking),
            } if !thinking.is_empty() => {
                out.push(ClaudeEvent::AssistantThinking(thinking));
            }
            _ => {}
        }
    }
    out
}

fn parse_user(
    message: WireUserMessage,
    details: Option<Value>,
) -> Vec<ClaudeEvent> {
    let mut out = Vec::new();
    for block in message.content {
        let WireUserBlock::ToolResult {
            tool_use_id: Some(tool_use_id),
            is_error,
            content,
        } = block
        else {
            continue;
        };
        out.push(ClaudeEvent::ToolResult {
            tool_use_id,
            text: extract_tool_result_text(content),
            details: details.clone(),
            is_error: is_error.unwrap_or(false),
        });
    }
    out
}

fn extract_tool_result_text(content: Option<WireToolResultContent>) -> String {
    match content {
        Some(WireToolResultContent::Text(s)) => s,
        Some(WireToolResultContent::Parts(items)) => items
            .into_iter()
            .filter_map(|item| match item {
                WireToolResultPart::Text(s) => Some(s),
                WireToolResultPart::Block(WireToolResultBlock::Text {
                    text,
                }) => text,
                WireToolResultPart::Block(WireToolResultBlock::Other)
                | WireToolResultPart::Other(_) => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Some(WireToolResultContent::Other(other)) if !other.is_null() => {
            other.to_string()
        }
        _ => String::new(),
    }
}

impl WireUsage {
    fn into_usage(self, total_cost: f64) -> Usage {
        let input = self.input_tokens.unwrap_or(0);
        let output = self.output_tokens.unwrap_or(0);
        let cache_read = self.cache_read_input_tokens.unwrap_or(0);
        let cache_write = self.cache_creation_input_tokens.unwrap_or(0);
        let reasoning = self
            .output_tokens_details
            .and_then(|d| d.thinking_tokens)
            .unwrap_or(0);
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
