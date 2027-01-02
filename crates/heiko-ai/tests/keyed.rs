//! A provider with a key, from the address to the answer, and what it does
//! with a refused key.

#![allow(
    clippy::disallowed_methods,
    reason = "integration tests are synchronous entry points (ADR 0028)"
)]

use std::sync::Arc;

use futures_util::StreamExt;
use hegel::{TestCase, generators as gs};
use heiko_ai::{
    event::{Accumulator, AssistantEvent},
    keyed::{Connection, Keyed},
    llm::Llm as _,
    message::{
        AssistantBlock,
        AssistantMessage,
        InputBlock,
        Message,
        StopReason,
        ThinkingContent,
        ToolCall,
        ToolResultMessage,
    },
    providers::{self, SoldModel, WireFormat},
    responses::{
        input::{InputCache, to_input_for},
        request::{ReasoningEffort, Settings, ToolDefinition},
    },
    retry::Recovery,
};
use serde_json::{Value, json};

use crate::common::{MockReply, PlainTcp, spawn_mock_server, user_msg};

fn connection(provider: &str, url: &str) -> Connection {
    let known = providers::provider(provider).expect("in the catalog");
    Connection {
        provider: known.id.clone(),
        name: known.name.clone(),
        wire: known.wire,
        url: url.parse().unwrap(),
        key: Some("secret-key".into()),
        models: known.models.clone(),
    }
}

fn settings(model: &str) -> Settings {
    Settings {
        model: model.into(),
        instructions: Some("Be brief.".into()),
        tools: vec![ToolDefinition {
            name: "read".into(),
            description: "Reads a file.".into(),
            parameters: json!({ "type": "object", "properties": {} }),
            strict: true,
        }],
        reasoning: Some(ReasoningEffort::Medium),
        ..Settings::default()
    }
}

fn sse(frames: &[Value]) -> String {
    frames.iter().map(|f| format!("data: {f}\n\n")).collect()
}

fn reply(body: String) -> MockReply {
    MockReply {
        status: 200,
        content_type: "text/event-stream",
        headers: Vec::new(),
        body,
    }
}

async fn ask(llm: &Keyed<PlainTcp>, model: &str) -> AssistantMessage {
    let mut session = llm.open(settings(model)).await.unwrap();
    let events: Vec<AssistantEvent> =
        session.respond(&[user_msg("hi", 1)], 7).collect().await;
    let mut message = Accumulator::new();
    for event in events {
        message.push(event).expect("the grammar holds");
    }
    message.into_partial().expect("an answer")
}

#[tokio::test]
async fn groq_answers_over_chat_completions() {
    let (base, requests) =
        spawn_mock_server(vec![reply(sse(&[
            json!({ "id": "x", "choices": [{ "delta": { "content": "Hello" } }] }),
            json!({ "id": "x", "choices": [{ "delta": {}, "finish_reason": "stop" }] }),
        ]))])
        .await;
    let model = "groq:openai/gpt-oss-20b";
    let llm = Keyed::new(
        Arc::new(PlainTcp),
        connection("groq", &format!("http://127.0.0.1:{base}/openai/v1")),
    );
    let answer = ask(&llm, model).await;
    assert_eq!(answer.stop_reason, StopReason::Stop);
    assert_eq!(answer.model, model, "heiko's own name for it");
    let request = &requests.lock().unwrap()[0];
    assert_eq!(request.path, "/openai/v1/chat/completions");
    assert_eq!(request.headers["authorization"], "Bearer secret-key");
    let body: Value = serde_json::from_str(&request.body).unwrap();
    assert_eq!(body["model"], "openai/gpt-oss-20b", "the provider's name");
    assert_eq!(body["reasoning_effort"], "medium");
    assert_eq!(body["tools"][0]["function"]["name"], "read");
    assert_eq!(body["messages"][1]["content"], "hi");
}

#[tokio::test]
async fn anthropic_answers_over_messages() {
    let (base, requests) = spawn_mock_server(vec![reply(sse(&[
        json!({ "type": "message_start", "message": { "id": "x", "usage": { "input_tokens": 3 } } }),
        json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": "" } }),
        json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": "Hello" } }),
        json!({ "type": "content_block_stop", "index": 0 }),
        json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn" }, "usage": { "output_tokens": 2 } }),
        json!({ "type": "message_stop" }),
    ]))])
    .await;
    let llm = Keyed::new(
        Arc::new(PlainTcp),
        connection("anthropic", &format!("http://127.0.0.1:{base}/v1/")),
    );
    let answer = ask(&llm, "anthropic:claude-opus-5-6").await;
    assert_eq!(answer.stop_reason, StopReason::Stop, "{answer:?}");
    let request = &requests.lock().unwrap()[0];
    assert_eq!(request.path, "/v1/messages");
    assert_eq!(request.headers["x-api-key"], "secret-key");
    assert_eq!(request.headers["anthropic-version"], "2026-10-21");
    assert!(!request.headers.contains_key("authorization"));
    let body: Value = serde_json::from_str(&request.body).unwrap();
    assert_eq!(body["model"], "claude-opus-5-6");
    assert_eq!(body["system"], "Be brief.");
    assert_eq!(body["output_config"]["effort"], "medium");
    assert_eq!(body["thinking"]["type"], "adaptive");
    for gone in ["temperature", "top_p", "top_k", "tool_choice"] {
        assert!(body.get(gone).is_none(), "{gone} is refused");
    }
}

#[tokio::test]
async fn openai_answers_over_responses() {
    let (base, requests) = spawn_mock_server(vec![MockReply::json(
        401,
        json!({ "error": { "message": "Incorrect API key provided" } })
            .to_string(),
    )])
    .await;
    let llm = Keyed::new(
        Arc::new(PlainTcp),
        connection("openai", &format!("http://127.0.0.1:{base}/v1")),
    );
    let answer = ask(&llm, "openai:gpt-6.2-sol").await;
    assert_eq!(answer.stop_reason, StopReason::Error);
    let refusal = llm.last_refusal().expect("a refused key");
    assert_eq!(refusal.recovery, Recovery::SignInAgain);
    let request = &requests.lock().unwrap()[0];
    assert_eq!(request.path, "/v1/responses");
    let body: Value = serde_json::from_str(&request.body).unwrap();
    assert_eq!(body["model"], "gpt-6.2-sol");
    assert_eq!(body["store"], false);
    assert_eq!(body["stream"], true);
    assert!(body.get("type").is_none());
}

/// Seen live on 2027-01-02: Google and xAI say 400, not 401.
#[test]
fn a_wrong_key_is_known_by_its_wording_too() {
    let google = connection("google", "https://example.com/v1");
    let body = r#"[{"error":{"code":400,"message":"API key not valid. Please pass a valid API key.","status":"INVALID_ARGUMENT"}}]"#;
    let (_, message, refusal) = google.classify(400, body);
    assert_eq!(refusal.unwrap().recovery, Recovery::SignInAgain);
    assert!(message.starts_with("Google did not accept your API key."));
    let (_, message, refusal) = google
        .classify(400, r#"{"error":{"message":"max_tokens is too large"}}"#);
    assert!(refusal.is_none());
    assert_eq!(message, "Google: max_tokens is too large");
}

#[test]
fn the_key_is_never_printed() {
    let connection = connection("groq", "https://example.com/v1");
    assert!(!format!("{connection:?}").contains("secret-key"));
    let llm = Keyed::new(Arc::new(heiko_ai::keyed::Local), connection);
    assert!(!format!("{llm:?}").contains("secret-key"));
}

/// Gemini sends the calls of one answer all at index 0, each with a
/// signature it wants back.
#[test]
fn gemini_gets_the_signature_of_its_call_back() {
    let connection = connection("google", "https://example.com/v1");
    let extra = json!({ "google": { "thought_signature": "abc" } });
    let answer = AssistantMessage {
        content: vec![
            AssistantBlock::Thinking(ThinkingContent {
                thinking: String::new(),
                thinking_signature: Some(
                    json!({ "extra_content": extra }).to_string(),
                ),
                redacted: None,
            }),
            AssistantBlock::ToolCall(ToolCall {
                id: "c1".into(),
                name: "read".into(),
                arguments: Default::default(),
                arguments_error: None,
            }),
        ],
        model: "google:gemini-4-neon".into(),
        response_id: None,
        usage: Default::default(),
        stop_reason: StopReason::ToolUse,
        error_message: None,
        timestamp: 0,
    };
    let result = Message::ToolResult(ToolResultMessage {
        tool_call_id: "c1".into(),
        tool_name: "read".into(),
        content: vec![InputBlock::text("x")],
        details: None,
        meter: None,
        is_error: false,
        timestamp: 0,
    });
    let body = connection.body(
        &settings("google:gemini-4-neon"),
        &[user_msg("hi", 1), Message::Assistant(answer), result],
    );
    assert_eq!(body["messages"][2]["tool_calls"][0]["extra_content"], extra);
}

/// Reasoning is encrypted for the one who sold the model. Another seller
/// refuses the whole request over it.
#[hegel::test(test_cases = 100)]
fn reasoning_goes_back_only_to_who_wrote_it(tc: TestCase) {
    let models = || {
        gs::sampled_from(vec![
            "gpt-6.2-sol",
            "openai:gpt-6.2-sol",
            "azure:gpt-6.2-sol",
            "openai/gpt-6.3-astra",
        ])
    };
    let (writer, reader) = (tc.draw(models()), tc.draw(models()));
    let reasoning = json!({
        "type": "reasoning", "id": "rs_1", "summary": [],
        "encrypted_content": "x",
    });
    let transcript = [
        user_msg("hi", 1),
        Message::Assistant(AssistantMessage {
            content: vec![
                AssistantBlock::Thinking(ThinkingContent {
                    thinking: String::new(),
                    thinking_signature: Some(reasoning.to_string()),
                    redacted: None,
                }),
                AssistantBlock::ToolCall(ToolCall {
                    id: "call_1|fc_1".into(),
                    name: "read".into(),
                    arguments: Default::default(),
                    arguments_error: None,
                }),
            ],
            model: writer.into(),
            response_id: None,
            usage: Default::default(),
            stop_reason: StopReason::ToolUse,
            error_message: None,
            timestamp: 0,
        }),
        Message::ToolResult(ToolResultMessage {
            tool_call_id: "call_1|fc_1".into(),
            tool_name: "read".into(),
            content: vec![InputBlock::text("x")],
            details: None,
            meter: None,
            is_error: false,
            timestamp: 0,
        }),
    ];
    let input = to_input_for(reader, &transcript);
    let same = providers::seller(writer) == providers::seller(reader);
    assert_eq!(input.contains(&reasoning), same);
    let call = input
        .iter()
        .find(|item| item["type"] == "function_call")
        .expect("the call stays");
    assert_eq!(call["call_id"], "call_1");
    assert_eq!(call.get("id").is_some_and(|id| !id.is_null()), same);
    let cached = InputCache::for_model(reader).input(&transcript);
    assert!(cached.iter().map(AsRef::as_ref).eq(input.iter()));
}

#[test]
fn a_server_without_a_key_is_sent_none() {
    let local = Connection {
        provider: "ollama".into(),
        name: "Ollama".into(),
        wire: WireFormat::Chat,
        url: "http://127.0.0.1:11434/v1".parse().unwrap(),
        key: None,
        models: vec![SoldModel::unknown("qwen")],
    };
    assert_eq!(local.model("ollama:qwen").id, "qwen");
    assert_eq!(local.model("ollama:hf.co/a/b:Q4").id, "hf.co/a/b:Q4");
}
