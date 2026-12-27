//! Shared test fixtures, connectors, mock HTTP servers, and SSE/reply
//! builders used across `heiko-ai` integration test modules.

#![allow(dead_code)]

use std::{
    cell::RefCell,
    collections::HashMap,
    future::Future,
    io,
    rc::Rc,
    sync::{Arc, Mutex},
};

use hegel::TestCase;
use heiko_ai::{
    chatgpt::{
        AccountId,
        CALLBACK_PATH,
        ChatGpt,
        ChatGptError,
        RedirectUri,
        SignedIn,
    },
    client::OpenAi,
    message::{
        AssistantBlock,
        AssistantMessage,
        Message,
        StopReason,
        Timestamp,
        UserContent,
        UserMessage,
    },
    responses::{input::response_items, request::Settings},
    ws::{
        io::{connection::Connector, driver::Transport},
        proto::{continuation::Body, pool::Limits},
    },
};
use heiko_testing::{
    fake_chatgpt::{FakeChatGpt, SimDialer},
    fake_openai::{FakeOpenAi, PORT, Reply},
    openai,
};
use serde_json::{Map, Value, json};
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, http};

/// WebSocket connector for a turmoil simulated host.
#[derive(Clone, Copy)]
pub struct SimConnector {
    host: &'static str,
    port: u16,
}

impl SimConnector {
    pub const fn new(host: &'static str, port: u16) -> Self {
        Self { host, port }
    }

    pub const fn api() -> Self {
        Self::new("api", PORT)
    }
}

impl Connector for SimConnector {
    type Stream = turmoil::net::TcpStream;

    async fn connect(&self) -> io::Result<(Self::Stream, http::Request<()>)> {
        let stream =
            turmoil::net::TcpStream::connect((self.host, self.port)).await?;
        let request = format!("ws://{}/v1/responses", self.host)
            .into_client_request()
            .unwrap();
        Ok((stream, request))
    }
}

pub use heiko_testing::{
    http::{
        MockReply,
        PlainTcp,
        RecordedRequest,
        read_http_request,
        spawn_mock_server,
        spawn_one_shot_server,
        write_http_reply,
    },
    inference::{google_account_record, google_auth, google_mock_endpoints},
};

pub fn user_msg(text: &str, timestamp: Timestamp) -> Message {
    Message::User(UserMessage {
        content: UserContent::Text(text.to_owned()),
        timestamp,
    })
}

pub fn user(text: &str) -> Message {
    user_msg(text, 0)
}

pub fn hello() -> Vec<Message> {
    vec![user("hello")]
}

pub fn model_settings(model: &str) -> Settings {
    Settings {
        model: model.to_owned(),
        ..Settings::default()
    }
}

pub fn brief_settings() -> Settings {
    Settings {
        model: "gpt-5.5".into(),
        instructions: Some("Be brief.".into()),
        ..Settings::default()
    }
}

/// Minimal `response.create` [`Body`] with model `"gpt-5.5"` and `input: items`.
pub fn body_with_input(items: Value) -> Body {
    let mut body = Map::new();
    body.insert("model".into(), json!("gpt-5.5"));
    body.insert("input".into(), items);
    Body::from(body)
}

/// Model of one connection's server-side response cache: maps each completed
/// `response_id` to the full input+output items held behind it.
#[derive(Default)]
pub struct ServerCache {
    pub held: HashMap<String, Vec<Value>>,
}

impl ServerCache {
    /// Rebuilds the full input list the server sees for `body`, returning
    /// `None` if `body` names a `previous_response_id` not in the cache.
    pub fn rebuild(&self, body: &Map<String, Value>) -> Option<Vec<Value>> {
        let input = body["input"].as_array().unwrap().clone();
        match body.get("previous_response_id") {
            Some(Value::String(id)) => self.held.get(id).map(|held| {
                let mut items = held.clone();
                items.extend(input);
                items
            }),
            _ => Some(input),
        }
    }

    pub fn insert(&mut self, response_id: String, items: Vec<Value>) {
        self.held.insert(response_id, items);
    }

    pub fn clear(&mut self) {
        self.held.clear();
    }
}

/// Runs `client` in a turmoil simulation beside `fake` installed on `"api"`,
/// returning `fake`.
pub fn simulate_fake_openai<F>(fake: FakeOpenAi, client: F) -> FakeOpenAi
where
    F: Future<Output = turmoil::Result> + 'static,
{
    let mut sim = turmoil::Builder::new().build();
    fake.install(&mut sim, "api");
    sim.client("client", client);
    sim.run().unwrap();
    fake
}

/// Runs `scenario` in a turmoil simulation beside `fake` installed on `"api"`,
/// returning `(fake, value)`.
pub fn simulate_openai_result<T, F, Fut>(
    fake: FakeOpenAi,
    scenario: F,
) -> (FakeOpenAi, T)
where
    T: 'static,
    F: FnOnce() -> Fut + 'static,
    Fut: Future<Output = T> + 'static,
{
    let out: Rc<RefCell<Option<T>>> = Rc::default();
    let slot = out.clone();
    let fake = simulate_fake_openai(fake, async move {
        *slot.borrow_mut() = Some(scenario().await);
        Ok(())
    });
    let value = out.borrow_mut().take().expect("simulation completed");
    (fake, value)
}

/// Runs `scenario` with an [`OpenAi`] client wired to `fake` on `"api"`,
/// returning `(fake, value)`.
pub fn run_openai_client<T, F, Fut>(
    fake: FakeOpenAi,
    scenario: F,
) -> (FakeOpenAi, T)
where
    T: 'static,
    F: FnOnce(OpenAi) -> Fut + 'static,
    Fut: Future<Output = T> + 'static,
{
    simulate_openai_result(fake, move || async move {
        let client =
            OpenAi::with_connector(SimConnector::api(), Limits::default());
        scenario(client).await
    })
}

/// Runs `scenario` with a [`Transport`] wired to a [`FakeOpenAi`] answering
/// `replies` on `"api"`, returning `(fake, value)`.
pub fn run_transport<T, F, Fut>(
    replies: Vec<Reply>,
    limits: Limits,
    scenario: F,
) -> (FakeOpenAi, T)
where
    T: 'static,
    F: FnOnce(Transport) -> Fut + 'static,
    Fut: Future<Output = T> + 'static,
{
    simulate_openai_result(FakeOpenAi::new(replies), move || async move {
        let transport = Transport::start(SimConnector::api(), limits);
        scenario(transport).await
    })
}

/// Completes one ChatGPT browser sign-in round trip against `fake`.
pub async fn chatgpt_sign_in(
    chatgpt: &ChatGpt<SimDialer>,
    fake: &FakeChatGpt,
    account: Option<&AccountId>,
) -> Result<SignedIn, ChatGptError> {
    let sign_in = chatgpt
        .start_sign_in(account, RedirectUri::new(1455, CALLBACK_PATH), false)
        .await?;
    let returned = fake.approve(sign_in.url());
    let callback = sign_in.callback(&returned)?;
    chatgpt.finish_sign_in(&sign_in, &callback).await
}

/// Draws a wire-realistic text-only assistant message with `StopReason::Stop`
/// and the given `response_id`.
pub fn draw_text_assistant_message(
    tc: &TestCase,
    response_id: &str,
) -> AssistantMessage {
    let mut message = tc.draw(openai::wire_assistant_message());
    message.stop_reason = StopReason::Stop;
    message.error_message = None;
    message
        .content
        .retain(|b| !matches!(b, AssistantBlock::ToolCall(_)));
    message.response_id = Some(response_id.to_owned());
    message
}

/// Builds a [`Reply::Respond`] for `message`.
pub fn reply_for(tc: &TestCase, message: &AssistantMessage) -> Reply {
    Reply::Respond {
        frames: openai::draw_response_frames(tc, message),
        response_id: message
            .response_id
            .clone()
            .unwrap_or_else(|| "resp_1".into()),
        output_items: response_items(message),
    }
}

pub mod https;
mod sse;

pub use sse::{openrouter_sse_payload, sse_data_frame};

/// Exercise the actual session wire path across appends, full rewrites,
/// reasoning changes and an unrelated borrowed slice. A response from
/// the previous request must never change the next request's input.
pub async fn check_http_history(
    provider: &dyn heiko_ai::llm::Llm,
    settings: Settings,
    recorded: Arc<Mutex<Vec<RecordedRequest>>>,
    stateless: fn(&Settings, &[Message]) -> Value,
) {
    use futures_util::StreamExt;
    use heiko_ai::{
        event::AssistantEvent,
        history::Transcript,
        llm::ReasoningEffort,
        message::{
            InputBlock,
            TextContent,
            ToolCall,
            ToolResultMessage,
            Usage,
        },
        retry::{AttemptBudget, Delivery},
    };
    let mut session = provider.open(settings).await.unwrap();
    let mut history = Transcript::default();
    history.extend((0..130).map(|i| user(&format!("message {i}"))));
    let call = Message::Assistant(AssistantMessage {
        content: vec![AssistantBlock::ToolCall(ToolCall {
            id: "call|fc".into(),
            name: "test".into(),
            arguments: Map::new(),
            arguments_error: None,
        })],
        model: session.settings().model.clone(),
        usage: Usage::default(),
        stop_reason: StopReason::ToolUse,
        response_id: Some("resp".into()),
        error_message: None,
        timestamp: 1,
    });
    let result = Message::ToolResult(ToolResultMessage {
        tool_call_id: "call|fc".into(),
        tool_name: "test".into(),
        content: vec![InputBlock::Text(TextContent {
            text: "ok".into(),
            text_signature: None,
        })],
        details: None,
        meter: Some("meter".into()),
        is_error: false,
        timestamp: 2,
    });
    for step in 0..6 {
        match step {
            0 => history.push(call.clone()),
            1 => history.push(result.clone()),
            2 => session.set_reasoning(Some(ReasoningEffort::Low)),
            3 => {
                history.replace(vec![
                    user("rewritten"),
                    call.clone(),
                    result.clone(),
                ]);
            }
            4 => {}
            _ => history.push(user("new tail")),
        }
        let other = [user("slice input")];
        let budget = AttemptBudget::default();
        let (events, expected) = if step == 4 {
            (
                session.respond_with(&other, 0, &budget),
                stateless(session.settings(), &other),
            )
        } else {
            (
                session.respond_history(&history, 0, &budget),
                stateless(session.settings(), &history),
            )
        };
        let events = events.collect::<Vec<_>>().await;
        assert!(
            matches!(events.last(), Some(AssistantEvent::Done { .. })),
            "{events:?}"
        );
        assert_eq!(budget.history()[0].delivery, Delivery::Completed);
        let requests = recorded.lock().unwrap();
        assert_eq!(requests.len(), step + 1);
        let actual: Value = serde_json::from_str(&requests[step].body).unwrap();
        assert_eq!(actual, expected, "request {step}");
    }
}
