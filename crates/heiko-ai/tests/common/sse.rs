use serde_json::{Value, json};

/// Formats a JSON value as a single SSE `data:` event frame.
pub fn sse_data_frame(value: &Value) -> String {
    format!("data: {value}\n\n")
}

/// Builds a sample OpenRouter Responses SSE payload.
pub fn openrouter_sse_payload(
    response_id: &str,
    deltas: &[&str],
    crlf_after_added: bool,
    input_tokens: u64,
    output_tokens: u64,
) -> Vec<u8> {
    let full_text: String = deltas.concat();
    let added_sep = if crlf_after_added { "\r\n\r\n" } else { "\n\n" };
    let mut frames = vec![
        ": OPENROUTER PROCESSING\n\n".to_owned(),
        sse_data_frame(&json!({
            "type": "response.created",
            "response": { "id": response_id, "status": "in_progress" }
        })),
        format!(
            "data: {}{added_sep}",
            json!({
                "type": "response.output_item.added",
                "output_index": 0,
                "item": { "type": "message", "id": "msg_1", "role": "assistant", "content": [] }
            })
        ),
    ];
    for delta in deltas {
        frames.push(sse_data_frame(&json!({
            "type": "response.output_text.delta",
            "output_index": 0,
            "content_index": 0,
            "delta": delta
        })));
    }
    frames.push(sse_data_frame(&json!({
        "type": "response.output_item.done",
        "output_index": 0,
        "item": {
            "type": "message",
            "id": "msg_1",
            "role": "assistant",
            "content": [{ "type": "output_text", "text": full_text }]
        }
    })));
    frames.push(sse_data_frame(&json!({
        "type": "response.completed",
        "response": {
            "id": response_id,
            "status": "completed",
            "usage": {
                "input_tokens": input_tokens,
                "output_tokens": output_tokens,
                "total_tokens": input_tokens + output_tokens
            }
        }
    })));
    frames.push("data: [DONE]\n\n".to_owned());
    frames.concat().into_bytes()
}
