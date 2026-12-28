//! Pure NDJSON parser for `agy --output-format stream-json`.

use heiko_ai_types::message::Usage;
use serde::Deserialize;
use serde_json::Value;

/// Parsed high-level events emitted by one line of `agy --output-format stream-json`.
#[derive(Debug, Clone, PartialEq)]
pub enum AgyEvent {
    Init {
        conversation_id: String,
    },
    AgentResponse {
        step_index: u64,
        state: String,
        text_delta: Option<String>,
        thinking_delta: Option<String>,
        usage: Option<Usage>,
    },
    Tool {
        step_index: u64,
        state: String,
        tool_name: String,
        parameters: Value,
        output: Option<String>,
        error: Option<String>,
    },
    Result {
        conversation_id: Option<String>,
        status: String,
        response: String,
        error: Option<String>,
        usage: Usage,
    },
}

#[derive(Deserialize)]
#[serde(tag = "event")]
enum WireLine {
    #[serde(rename = "init")]
    Init {
        #[serde(default)]
        conversation_id: Option<String>,
    },
    #[serde(rename = "step_update")]
    StepUpdate {
        #[serde(default)]
        step_update: Option<WireStepUpdate>,
    },
    #[serde(rename = "result")]
    Result {
        #[serde(default)]
        result: Option<WireResult>,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(tag = "step_type")]
enum WireStepUpdate {
    #[serde(rename = "agent_response")]
    AgentResponse {
        #[serde(default)]
        step_index: Option<u64>,
        #[serde(default)]
        state: Option<String>,
        #[serde(default)]
        text_delta: Option<String>,
        #[serde(default)]
        thinking_delta: Option<String>,
        #[serde(default)]
        usage: Option<WireUsage>,
    },
    #[serde(rename = "tool")]
    Tool {
        #[serde(default)]
        step_index: Option<u64>,
        #[serde(default)]
        state: Option<String>,
        #[serde(default)]
        tool_name: Option<String>,
        #[serde(default)]
        tool_info: Option<WireToolInfo>,
        #[serde(default)]
        error: Option<String>,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize, Default)]
struct WireToolInfo {
    #[serde(default)]
    name: Option<String>,
    #[serde(default = "default_empty_object")]
    parameters: Value,
    #[serde(default)]
    output: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Deserialize, Default)]
struct WireResult {
    #[serde(default)]
    conversation_id: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    response: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    usage: Option<WireUsage>,
}

#[derive(Deserialize, Default)]
struct WireUsage {
    #[serde(default)]
    input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens: Option<u64>,
    #[serde(default)]
    cache_read_tokens: Option<u64>,
    #[serde(default)]
    thinking_tokens: Option<u64>,
    #[serde(default)]
    total_tokens: Option<u64>,
}

fn default_empty_object() -> Value {
    Value::Object(Default::default())
}

/// Parses one NDJSON line from `agy --output-format stream-json`.
pub fn parse_line(line: &str) -> Option<AgyEvent> {
    match serde_json::from_str::<WireLine>(line).ok()? {
        WireLine::Init { conversation_id } => Some(AgyEvent::Init {
            conversation_id: conversation_id.filter(|s| !s.is_empty())?,
        }),
        WireLine::StepUpdate {
            step_update: Some(step),
        } => parse_step_update(step),
        WireLine::Result { result: Some(res) } => Some(parse_result(res)),
        WireLine::StepUpdate { .. }
        | WireLine::Result { .. }
        | WireLine::Other => None,
    }
}

fn parse_step_update(step: WireStepUpdate) -> Option<AgyEvent> {
    match step {
        WireStepUpdate::AgentResponse {
            step_index,
            state,
            text_delta,
            thinking_delta,
            usage,
        } => Some(AgyEvent::AgentResponse {
            step_index: step_index.unwrap_or(0),
            state: state.unwrap_or_default(),
            text_delta: text_delta.filter(|s| !s.is_empty()),
            thinking_delta: thinking_delta.filter(|s| !s.is_empty()),
            usage: usage.map(WireUsage::into_usage),
        }),
        WireStepUpdate::Tool {
            step_index,
            state,
            tool_name,
            tool_info,
            error,
        } => {
            let (info_name, parameters, output, info_error) = match tool_info {
                Some(info) => {
                    (info.name, info.parameters, info.output, info.error)
                }
                None => (None, default_empty_object(), None, None),
            };
            Some(AgyEvent::Tool {
                step_index: step_index.unwrap_or(0),
                state: state.unwrap_or_default(),
                tool_name: tool_name
                    .or(info_name)
                    .unwrap_or_else(|| "tool".to_owned()),
                parameters,
                output,
                error: info_error.or(error),
            })
        }
        WireStepUpdate::Other => None,
    }
}

fn parse_result(res: WireResult) -> AgyEvent {
    AgyEvent::Result {
        conversation_id: res.conversation_id.filter(|s| !s.is_empty()),
        status: res.status.unwrap_or_else(|| "SUCCESS".to_owned()),
        response: res.response.unwrap_or_default(),
        error: res.error.filter(|s| !s.is_empty()),
        usage: res.usage.map(WireUsage::into_usage).unwrap_or_default(),
    }
}

impl WireUsage {
    fn into_usage(self) -> Usage {
        let input = self.input_tokens.unwrap_or(0);
        let output = self.output_tokens.unwrap_or(0);
        let cache_read = self.cache_read_tokens.unwrap_or(0);
        let reasoning = self.thinking_tokens.unwrap_or(0);
        let total_tokens =
            self.total_tokens.unwrap_or(input + output + cache_read);
        Usage {
            input,
            output,
            cache_read,
            cache_write: 0,
            reasoning: (reasoning > 0).then_some(reasoning),
            total_tokens,
            cost: Default::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn parses_real_agy_stream_json_events() {
        let init = parse_line(
            r#"{"event":"init","conversation_id":"conv-1","init":{"cwd":"/tmp","tools":["read_file"]}}"#,
        );
        assert_eq!(
            init,
            Some(AgyEvent::Init {
                conversation_id: "conv-1".into()
            })
        );

        let tool_active = parse_line(
            r#"{"event":"step_update","step_update":{"conversation_id":"conv-1","step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"read_file","tool_info":{"name":"read_file","parameters":{"Path":"/tmp/sample.txt"}}}}"#,
        );
        assert_eq!(
            tool_active,
            Some(AgyEvent::Tool {
                step_index: 2,
                state: "ACTIVE".into(),
                tool_name: "read_file".into(),
                parameters: json!({ "Path": "/tmp/sample.txt" }),
                output: None,
                error: None,
            })
        );

        let tool_done = parse_line(
            r#"{"event":"step_update","step_update":{"conversation_id":"conv-1","step_index":2,"state":"DONE","step_type":"tool","tool_name":"read_file","tool_info":{"name":"read_file","parameters":{"Path":"/tmp/sample.txt"},"output":"1 lines, 12 bytes"}}}"#,
        );
        assert_eq!(
            tool_done,
            Some(AgyEvent::Tool {
                step_index: 2,
                state: "DONE".into(),
                tool_name: "read_file".into(),
                parameters: json!({ "Path": "/tmp/sample.txt" }),
                output: Some("1 lines, 12 bytes".into()),
                error: None,
            })
        );

        let res = parse_line(
            r#"{"event":"result","result":{"conversation_id":"conv-1","status":"SUCCESS","response":"hello world\n","usage":{"input_tokens":100,"output_tokens":20,"thinking_tokens":10,"cache_read_tokens":50,"total_tokens":120}}}"#,
        );
        match res {
            Some(AgyEvent::Result {
                conversation_id,
                status,
                response,
                error,
                usage,
            }) => {
                assert_eq!(conversation_id.as_deref(), Some("conv-1"));
                assert_eq!(status, "SUCCESS");
                assert_eq!(response, "hello world\n");
                assert!(error.is_none());
                assert_eq!(usage.input, 100);
                assert_eq!(usage.output, 20);
                assert_eq!(usage.cache_read, 50);
                assert_eq!(usage.reasoning, Some(10));
            }
            other => panic!("unexpected: {other:?}"),
        }
    }
}
