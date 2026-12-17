//! Pure NDJSON parser for `agy --output-format stream-json`.

use heiko_ai::message::Usage;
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

/// Parses one NDJSON line from `agy --output-format stream-json`.
pub fn parse_line(line: &str) -> Option<AgyEvent> {
    let val = serde_json::from_str::<Value>(line).ok()?;
    let event = val.get("event").and_then(Value::as_str)?;
    match event {
        "init" => {
            let cid = val
                .get("conversation_id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())?
                .to_owned();
            Some(AgyEvent::Init {
                conversation_id: cid,
            })
        }
        "step_update" => parse_step_update(val.get("step_update")?),
        "result" => parse_result(val.get("result")?),
        _ => None,
    }
}

fn parse_step_update(step: &Value) -> Option<AgyEvent> {
    let step_index =
        step.get("step_index").and_then(Value::as_u64).unwrap_or(0);
    let state = step
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let step_type = step.get("step_type").and_then(Value::as_str)?;
    match step_type {
        "agent_response" => {
            let text_delta = step
                .get("text_delta")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let thinking_delta = step
                .get("thinking_delta")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let usage = step.get("usage").map(parse_usage);
            Some(AgyEvent::AgentResponse {
                step_index,
                state,
                text_delta,
                thinking_delta,
                usage,
            })
        }
        "tool" => {
            let tool_info = step.get("tool_info");
            let tool_name = step
                .get("tool_name")
                .and_then(Value::as_str)
                .or_else(|| {
                    tool_info
                        .and_then(|ti| ti.get("name"))
                        .and_then(Value::as_str)
                })
                .unwrap_or("tool")
                .to_owned();
            let parameters = tool_info
                .and_then(|ti| ti.get("parameters"))
                .cloned()
                .unwrap_or_else(|| Value::Object(Default::default()));
            let output = tool_info
                .and_then(|ti| ti.get("output"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let error = tool_info
                .and_then(|ti| ti.get("error"))
                .and_then(Value::as_str)
                .or_else(|| step.get("error").and_then(Value::as_str))
                .map(str::to_owned);
            Some(AgyEvent::Tool {
                step_index,
                state,
                tool_name,
                parameters,
                output,
                error,
            })
        }
        _ => None,
    }
}

fn parse_result(res: &Value) -> Option<AgyEvent> {
    let conversation_id = res
        .get("conversation_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let status = res
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("SUCCESS")
        .to_owned();
    let response = res
        .get("response")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let error = res
        .get("error")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let usage = res.get("usage").map(parse_usage).unwrap_or_default();
    Some(AgyEvent::Result {
        conversation_id,
        status,
        response,
        error,
        usage,
    })
}

fn parse_usage(u: &Value) -> Usage {
    let input = u.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
    let output = u.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
    let cache_read = u
        .get("cache_read_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let reasoning = u
        .get("thinking_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let total_tokens = u
        .get("total_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(input + output + cache_read);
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
