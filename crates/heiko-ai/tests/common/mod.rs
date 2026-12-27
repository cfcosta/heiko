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
    google::{
        AccountRecord,
        DpopBinding,
        DpopKey,
        Endpoints,
        GoogleAuth,
        OAuthClientConfig,
        SCOPES,
        Store,
        Tokens,
    },
    http::Dialer,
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
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, http};
use url::Url;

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

/// Plain TCP dialer for local mock HTTP servers in tests.
#[derive(Clone, Copy)]
pub struct PlainTcp;

impl Dialer for PlainTcp {
    type Stream = TcpStream;

    async fn dial(&self, url: &Url) -> io::Result<Self::Stream> {
        let host = url.host_str().unwrap_or("127.0.0.1");
        let port = url.port_or_known_default().unwrap_or(80);
        TcpStream::connect((host, port)).await
    }
}

/// An HTTP request captured by a local mock TCP server.
#[derive(Debug, Clone)]
pub struct RecordedRequest {
    pub path: String,
    pub headers: HashMap<String, String>,
    pub body: String,
}

/// A scripted HTTP reply for [`spawn_mock_server`].
pub struct MockReply {
    pub status: u16,
    pub content_type: &'static str,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl MockReply {
    pub fn json(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            content_type: "application/json",
            headers: Vec::new(),
            body: body.into(),
        }
    }

    pub fn json_with_headers(
        status: u16,
        headers: Vec<(String, String)>,
        body: impl Into<String>,
    ) -> Self {
        Self {
            status,
            content_type: "application/json",
            headers,
            body: body.into(),
        }
    }

    pub fn sse(body: impl Into<String>) -> Self {
        Self {
            status: 200,
            content_type: "text/event-stream",
            headers: Vec::new(),
            body: body.into(),
        }
    }
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        402 => "Payment Required",
        403 => "Forbidden",
        429 => "Too Many Requests",
        _ => "Error",
    }
}

pub async fn write_http_reply(socket: &mut TcpStream, reply: &MockReply) {
    let reason = reason_phrase(reply.status);
    let mut head = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\n\
         Content-Length: {}\r\nConnection: close\r\n",
        reply.status,
        reply.content_type,
        reply.body.len()
    );
    for (k, v) in &reply.headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    socket.write_all(head.as_bytes()).await.unwrap();
    socket.write_all(reply.body.as_bytes()).await.unwrap();
    let _ = socket.shutdown().await;
}

/// Reads a single HTTP/1.1 request (headers + `Content-Length` body) from
/// `socket`.
pub async fn read_http_request(socket: &mut TcpStream) -> RecordedRequest {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end;
    loop {
        let n = socket.read(&mut chunk).await.unwrap();
        assert!(n > 0, "unexpected EOF reading HTTP request");
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
    }
    let head = String::from_utf8_lossy(&buf[..header_end - 4]);
    let mut lines = head.lines();
    let request_line = lines.next().unwrap();
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .to_owned();
    let mut headers = HashMap::new();
    let mut content_len = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_owned();
            if key == "content-length" {
                content_len = val.parse().unwrap_or(0);
            }
            headers.insert(key, val);
        }
    }
    let mut body = buf[header_end..].to_vec();
    while body.len() < content_len {
        let n = socket.read(&mut chunk).await.unwrap();
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    RecordedRequest {
        path,
        headers,
        body: String::from_utf8_lossy(&body[..content_len]).into_owned(),
    }
}

/// Spawns a local mock HTTP server answering `replies` in sequence.
pub async fn spawn_mock_server(
    replies: Vec<MockReply>,
) -> (u16, Arc<Mutex<Vec<RecordedRequest>>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let recorded_out = recorded.clone();
    tokio::spawn(async move {
        for reply in replies {
            let (mut socket, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut socket).await;
            recorded.lock().unwrap().push(req);
            write_http_reply(&mut socket, &reply).await;
        }
    });
    (port, recorded_out)
}

/// Spawns a single-request local mock HTTP server.
pub async fn spawn_one_shot_server(
    status: u16,
    content_type: &'static str,
    response_body: String,
) -> (u16, Arc<Mutex<Option<RecordedRequest>>>) {
    let reply = MockReply {
        status,
        content_type,
        headers: Vec::new(),
        body: response_body,
    };
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let recorded = Arc::new(Mutex::new(None));
    let recorded_out = recorded.clone();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let req = read_http_request(&mut socket).await;
        *recorded.lock().unwrap() = Some(req);
        write_http_reply(&mut socket, &reply).await;
    });
    (port, recorded_out)
}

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

/// Mock Google OAuth/API endpoints pointing at `127.0.0.1:{port}`.
pub fn google_mock_endpoints(port: u16) -> Endpoints {
    Endpoints {
        auth_url: Url::parse("https://accounts.google.com/o/oauth2/v2/auth")
            .unwrap(),
        token_url: Url::parse(&format!("http://127.0.0.1:{port}/token"))
            .unwrap(),
        revoke_url: Url::parse(&format!("http://127.0.0.1:{port}/revoke"))
            .unwrap(),
        api_base_url: Url::parse(&format!("http://127.0.0.1:{port}/v1beta"))
            .unwrap(),
    }
}

/// Constructs a [`GoogleAuth`] wired to `127.0.0.1:{port}` over [`PlainTcp`].
pub fn google_auth(store: Store, port: u16) -> GoogleAuth<PlainTcp> {
    GoogleAuth::with_endpoints(
        store,
        OAuthClientConfig::new("cid", "csec"),
        google_mock_endpoints(port),
        PlainTcp,
    )
}

/// Builds a DPoP-bound Google [`AccountRecord`] for mock tests.
pub fn google_account_record(
    subject: &str,
    email: Option<&str>,
    label: &str,
    access_token: &str,
    refresh_token: &str,
    expires_at_ms: i64,
    key: &DpopKey,
) -> AccountRecord {
    AccountRecord {
        subject: subject.into(),
        email: email.map(str::to_owned),
        label: label.into(),
        client_id: "cid".into(),
        tokens: Some(Tokens {
            access_token: access_token.into(),
            refresh_token: refresh_token.into(),
            expires_at_ms,
            refresh_expires_at_ms: None,
            scope: SCOPES.into(),
        }),
        dpop: Some(DpopBinding {
            pkcs8_b64: key.to_pkcs8_b64(),
            nonce: None,
        }),
    }
}
