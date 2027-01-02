//! Stateless plan requests use full Responses input, even after a
//! WebSocket continuation. No socket-only fields or hosted tools.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use url::Url;

use super::policy::Policy;
use crate::{
    chatgpt::{AccountId, ApiError, ChatGpt},
    http::{self, Dialer, Request},
    llm::EventStream,
    message::Timestamp,
    refusal::Refusal,
    responses::sse::SseResponsesParser,
    retry::Class,
    sse::{BuildError, Payload, Reservation, SseTurn, drive_sse_with_client},
    ws::proto::continuation::Body,
};

pub(super) trait Endpoint: Send + Sync {
    fn stream(
        &self,
        generation: u64,
        model: String,
        timestamp: Timestamp,
        full: Body,
        reservation: Reservation,
    ) -> EventStream;
}

pub(super) struct Plan<D: Dialer> {
    pub auth: ChatGpt<D>,
    pub account: AccountId,
    pub client: http::Client<D>,
    pub refusal: Arc<Mutex<Option<Refusal>>>,
    pub policy: Policy,
}

impl<D: Dialer> Endpoint for Plan<D> {
    fn stream(
        &self,
        generation: u64,
        model: String,
        timestamp: Timestamp,
        full: Body,
        reservation: Reservation,
    ) -> EventStream {
        let auth = self.auth.clone();
        let account = self.account.clone();
        let policy = self.policy.clone();
        let parser = SseResponsesParser::openai(model.clone(), timestamp);
        let turn = SseTurn::new(model, timestamp, parser, classify)
            .with_reservation(reservation);
        let limit = self.client.max_request_bytes();
        drive_sse_with_client(
            self.client.clone(),
            self.refusal.clone(),
            turn,
            "OpenAI",
            move || async move {
                let token =
                    auth.inference_token(&account).await.map_err(|error| {
                        let refusal = Refusal::from_chatgpt(&error);
                        (error.to_string(), Class::Fatal, refusal)
                    })?;
                if !policy.allows(generation, &token) {
                    return Err((
                        "ChatGPT credentials changed after the WebSocket upgrade. Start a new request.".into(),
                        Class::Fatal,
                        None,
                    ));
                }
                Ok(request(full, limit)?.bearer(&token))
            },
        )
    }
}

fn classify(status: u16, body: &str) -> (Class, String, Option<Refusal>) {
    let error = ApiError::new(status, None, body.as_bytes());
    let refusal = Refusal::from_api(&error);
    (refusal.class(), refusal.message.clone(), Some(refusal))
}

fn request(full: Body, limit: usize) -> Result<Request, BuildError> {
    debug_assert!(full.previous_response_id.is_none());
    debug_assert!(!full.fields.contains_key("generate"));
    let mut fields = Arc::unwrap_or_clone(full.fields);
    fields.remove("type");
    fields.remove("client_metadata");
    if let Some(Value::Object(reasoning)) = fields.get_mut("reasoning") {
        reasoning.remove("context");
        if reasoning.is_empty() {
            fields.remove("reasoning");
        }
    }
    fields.insert("stream".into(), Value::Bool(true));
    // A developer input item keeps tool names and strictness unchanged
    // across the transition, including calls already in the transcript.
    let tools = fields.remove("tools").map(|tools| {
        json!({
            "type": "additional_tools", "role": "developer", "tools": tools
        })
    });
    let input: Vec<_> = tools
        .iter()
        .chain(full.input.iter().map(Arc::as_ref))
        .collect();
    let url = Url::parse("https://api.openai.com/v1/responses")
        .expect("public plan endpoint");
    Ok(Payload {
        fields,
        at: "input",
        input,
    }
    .request(url, limit)?
    .header("Accept", "text/event-stream"))
}
