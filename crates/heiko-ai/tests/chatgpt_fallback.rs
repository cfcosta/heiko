//! An injected dialer takes the public route to a local server. All
//! credentials, HTTP traffic and WebSocket frames are test data.

#![allow(
    clippy::disallowed_methods,
    reason = "integration tests are synchronous entry points (ADR 0028)"
)]

use std::{
    io,
    sync::{Arc, Mutex},
};

use futures_util::{SinkExt as _, StreamExt as _};
use heiko_ai::{
    chatgpt::{
        AccountId,
        ChatGpt,
        Config,
        Credentials,
        HostId,
        PLAN_USAGE_SCOPE,
        Store,
    },
    client::{HttpFallback, OpenAi, Session, SessionResponse},
    event::{Accumulator, AssistantEvent},
    history::Transcript,
    http::Dialer,
    message::Message,
    responses::{
        input::to_input,
        request::{Lineage, ReasoningEffort, ToolDefinition, Wire},
    },
    retry::{
        AttemptBudget,
        AttemptReason,
        Class,
        Delivery,
        Recovery,
        RetryPolicy,
        TransportKind,
    },
};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{accept_async, tungstenite::Message as Frame};
use url::Url;

use super::common::{
    MockReply,
    brief_settings,
    hello,
    openrouter_sse_payload,
    read_http_request,
    spawn_mock_server,
    sse_data_frame,
    user,
    write_http_reply,
};

type Dials = Arc<Mutex<Vec<String>>>;

struct Local {
    port: u16,
    dials: Dials,
}

impl Dialer for Local {
    type Stream = TcpStream;
    async fn dial(&self, url: &Url) -> io::Result<Self::Stream> {
        self.dials.lock().unwrap().push(url.scheme().to_owned());
        assert_eq!(url.host_str(), Some("api.openai.com"));
        if self.port == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "bad certificate",
            ));
        }
        TcpStream::connect(("127.0.0.1", self.port)).await
    }
}

struct Account {
    _dir: tempfile::TempDir,
    auth: ChatGpt<Local>,
    id: AccountId,
    dials: Dials,
}

impl Account {
    async fn new(port: u16) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let saved = Credentials {
            label: "demo".into(),
            email: None,
            issuer: "https://auth.openai.com".into(),
            subject: "test".into(),
            client_id: "test".into(),
            ext_agent_host_id: HostId::new_uuid(),
            id_token: None,
            access_token: Some("secret-alpha".into()),
            refresh_token: None,
            token_type: None,
            expires_in: Some(3600),
            expires_at: Some(3600),
            earliest_refresh_at: None,
            scopes: vec![PLAN_USAGE_SCOPE.into()],
            saved_at: "1970-01-01T00:00:00Z".into(),
        };
        store.save(&saved).await.unwrap();
        let dials = Dials::default();
        let auth = ChatGpt::with_dialer(
            store,
            Local {
                port,
                dials: dials.clone(),
            },
            Config {
                clock: Arc::new(|| 0),
                ..Config::default()
            },
        );
        Self {
            _dir: dir,
            auth,
            id: saved.id(),
            dials,
        }
    }
    fn client(&self, mode: HttpFallback) -> OpenAi {
        OpenAi::chatgpt_with_http_fallback(
            self.auth.clone(),
            self.id.clone(),
            mode,
        )
        .unwrap()
    }
    async fn session(&self) -> Session {
        self.client(HttpFallback::StandardOnly)
            .session(brief_settings())
            .await
            .unwrap()
    }
    async fn change_credential(&self, revoke: bool) {
        let mut saved = self.auth.store().load_async(&self.id).await.unwrap();
        if revoke {
            saved.scopes.clear();
        } else {
            saved.access_token = Some("secret-beta".into());
        }
        self.auth.store().save(&saved).await.unwrap();
    }
    fn assert_dials(&self, schemes: &[&str]) {
        assert_eq!(*self.dials.lock().unwrap(), schemes);
    }
}

fn unsupported() -> MockReply {
    MockReply::json_with_headers(
        405,
        vec![
            ("Allow".into(), "POST, OPTIONS".into()),
            ("X-Request-Id".into(), "up1".into()),
        ],
        "",
    )
}

fn success(id: &str) -> MockReply {
    let mut reply = MockReply::sse(
        String::from_utf8(openrouter_sse_payload(
            id,
            &["a", "b"],
            true,
            111,
            13,
        ))
        .unwrap(),
    );
    reply.headers.push(("X-Request-Id".into(), id.into()));
    reply
}

async fn read(mut response: SessionResponse) -> Vec<AssistantEvent> {
    let mut acc = Accumulator::new();
    let mut events = Vec::new();
    while let Some(event) = response.next().await {
        acc.push(event.clone()).unwrap();
        events.push(event);
    }
    acc.finish().unwrap();
    events
}

#[tokio::test]
async fn rejected_upgrade_posts_full_history_once_then_cools_down() {
    let (port, requests) = spawn_mock_server(vec![
        unsupported(),
        success("http1"),
        success("http2"),
    ])
    .await;
    let account = Account::new(port).await;
    let client = account.client(HttpFallback::StandardOnly);
    let mut settings = brief_settings();
    settings.tools.push(ToolDefinition {
        name:"read_file".into(), description:"Read a file".into(),
        parameters:json!({"type":"object","properties":{},"additionalProperties":false}), strict:true,
    });
    settings.lineage = Some(Lineage {
        path: "branch".into(),
        parent: None,
    });
    settings.reasoning = Some(ReasoningEffort::Low);
    let mut session = client
        .session_on(settings.clone(), |_| Wire {
            lite: false,
            reasoning_model: true,
            service_tier: Some("priority".into()),
        })
        .await
        .unwrap();
    let mut input = Transcript::from(hello());
    account.assert_dials(&[]);
    let budget = AttemptBudget::default();
    let events = read(session.respond_history(&input, 99, &budget)).await;
    assert!(
        matches!(events.first(),Some(AssistantEvent::Start {model, response_id:Some(id), timestamp:99}) if id=="http1" && model=="gpt-5.5")
    );
    assert!(
        matches!(events.last(),Some(AssistantEvent::Done {usage,..}) if usage.total_tokens==124 && usage.cost.total>0.0),
        "{events:?}"
    );
    let mut acc = Accumulator::new();
    for event in events {
        acc.push(event).unwrap();
    }
    let msg = acc.finish().unwrap();
    assert_eq!(msg.text(), "ab");
    let first = to_input(&input);
    input.push(Message::Assistant(msg));
    input.push(user("continue"));
    let attempts = budget.history();
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0].request_id.as_deref(), Some("up1"));
    assert_eq!(attempts[0].delivery, Delivery::Rejected);
    assert_eq!(attempts[0].transport, Some(TransportKind::WebSocket));
    assert_eq!(attempts[1].reason, AttemptReason::HttpFallback);
    assert_eq!(attempts[1].delivery, Delivery::Completed);
    assert_eq!(attempts[1].transport, Some(TransportKind::Http));
    assert_eq!(attempts[1].request_id.as_deref(), Some("http1"));
    assert!(!format!("{client:?}{budget:?}").contains("secret-alpha"));
    let next = AttemptBudget::default();
    let mut another = client.clone().session(settings).await.unwrap();
    let events = read(another.respond_with(&input, 100, &next)).await;
    assert!(
        matches!(events.last(),Some(AssistantEvent::Done {response_id:Some(id),..}) if id=="http2")
    );
    assert_eq!(next.number(), 1);
    assert_eq!(next.history()[0].reason, AttemptReason::HttpCooldown);
    assert_eq!(client.refusal(), None);
    account.assert_dials(&["wss", "https", "https"]);
    let captured = requests.lock().unwrap();
    assert_eq!(captured.len(), 3);
    assert_eq!(captured[0].method, "GET");
    assert_eq!(captured[0].headers["upgrade"].to_lowercase(), "websocket");
    assert!(captured[0].body.is_empty());
    for req in captured.iter() {
        assert_eq!(req.path, "/v1/responses");
        assert_eq!(req.headers["authorization"], "Bearer secret-alpha");
    }
    for (i, expected) in [first, to_input(&input)].into_iter().enumerate() {
        let req = &captured[1 + i];
        assert_eq!(req.method, "POST");
        assert_eq!(req.headers["accept"], "text/event-stream");
        let body: Value = serde_json::from_str(&req.body).unwrap();
        assert_eq!(body["model"], "gpt-5.5");
        assert_eq!(body["stream"], true);
        assert_eq!(body["store"], false);
        assert_eq!(body["instructions"], "Be brief.");
        assert_eq!(body["prompt_cache_key"], "branch");
        if i == 0 {
            assert_eq!(body["service_tier"], "priority");
            assert_eq!(body["reasoning"]["effort"], "low");
        }
        for key in [
            "type",
            "stream_id",
            "previous_response_id",
            "client_metadata",
            "tools",
            "generate",
            "max_output_tokens",
        ] {
            assert!(body.get(key).is_none(), "{key} {body}");
        }
        let items = body["input"].as_array().unwrap();
        assert_eq!(
            items[0],
            json!({
                "type":"additional_tools","role":"developer","tools":[{
                    "type":"function","name":"read_file","description":"Read a file","strict":true,
                    "parameters":{"type":"object","properties":{},"additionalProperties":false}
                }]
            })
        );
        assert_eq!(items[1..], expected);
    }
}

#[tokio::test]
async fn no_change_of_route_for_other_failures_or_an_exhausted_budget() {
    let mut cases: Vec<_> = [400, 401, 403, 404, 426, 429, 500, 503]
        .into_iter()
        .map(|status| {
            MockReply::json_with_headers(
                status,
                vec![("Allow".into(), "POST".into())],
                "",
            )
        })
        .collect();
    for (key, value) in [
        ("Retry-After", "0"),
        ("WWW-Authenticate", "Bearer"),
        ("Retry-After-Ms", "1000"),
    ] {
        let mut reply = unsupported();
        reply.headers.push((key.into(), value.into()));
        cases.push(reply);
    }
    cases.push(MockReply::json(405, ""));
    let mut quota = unsupported();
    quota.body =
        r#"{"error":{"code":"subscription_sharing_usage_limit_exceeded"}}"#
            .into();
    cases.push(quota);
    for reply in cases {
        let (port, _) = spawn_mock_server(vec![reply]).await;
        let account = Account::new(port).await;
        let mut session = account.session().await;
        let budget = AttemptBudget::default();
        let events = read(session.respond_with(&hello(), 1, &budget)).await;
        assert!(matches!(events.last(), Some(AssistantEvent::Error { .. })));
        assert_eq!(budget.number(), 1);
        assert_eq!(budget.history()[0].upgrade_generation, None);
        account.assert_dials(&["wss"]);
    }

    for budget in [
        AttemptBudget::default().observed(),
        AttemptBudget::new(RetryPolicy {
            max_attempts: 1,
            ..RetryPolicy::default()
        }),
    ] {
        let (port, _) = spawn_mock_server(vec![unsupported()]).await;
        let account = Account::new(port).await;
        let mut session = account.session().await;
        let events = read(session.respond_with(&hello(), 1, &budget)).await;
        assert!(matches!(
            events.last(),
            Some(AssistantEvent::Error {
                class: Class::Fatal,
                ..
            })
        ));
        assert!(budget.history()[0].upgrade_generation.is_some());
        assert_eq!(budget.number(), 1);
        account.assert_dials(&["wss"]);
    }
    let account = Account::new(0).await;
    let mut session = account.session().await;
    let events = read(session.respond(&hello(), 2)).await;
    assert!(matches!(
        events.last(),
        Some(AssistantEvent::Error {
            class: Class::Fatal,
            ..
        })
    ));
    account.assert_dials(&["wss"]);
}

#[tokio::test]
async fn credentials_rotated_or_revoked_between_transports_prevent_the_post() {
    for revoke in [true, false] {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let account = Account::new(listener.local_addr().unwrap().port()).await;
        let client = account.client(HttpFallback::StandardOnly);
        let mut session = client.session(brief_settings()).await.unwrap();
        let budget = AttemptBudget::default();
        let response = session.respond_with(&hello(), 3, &budget);
        let server = async {
            let (mut socket, _) = listener.accept().await.unwrap();
            let got = read_http_request(&mut socket).await;
            assert_eq!(got.headers["authorization"], "Bearer secret-alpha");
            account.change_credential(revoke).await;
            write_http_reply(&mut socket, &unsupported()).await;
        };
        let (events, ()) = tokio::join!(read(response), server);
        assert!(matches!(
            events.last(),
            Some(AssistantEvent::Error {
                class: Class::Fatal,
                ..
            })
        ));
        if revoke {
            assert_eq!(
                client.refusal().unwrap().recovery,
                Recovery::EnablePlanUsage
            );
        } else {
            assert!(
                matches!(events.last(),Some(AssistantEvent::Error{message,..}) if message.contains("credentials changed"))
            );
        }
        assert_eq!(budget.history()[1].delivery, Delivery::Rejected);
        assert_eq!(budget.history()[1].status, None);
        account.assert_dials(&["wss"]);
    }
}

#[tokio::test]
async fn even_a_matching_status_after_upgrade_never_sends_an_http_request() {
    for accepted in [false, true] {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let account = Account::new(listener.local_addr().unwrap().port()).await;
        let mut session = account.session().await;
        let budget = AttemptBudget::default();
        let response = session.respond_with(&hello(), 3, &budget);
        let server = async {
            let (socket, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(socket).await.unwrap();
            let request =
                ws.next().await.unwrap().unwrap().into_text().unwrap();
            let request: Value = serde_json::from_str(&request).unwrap();
            assert_eq!(request["input"], Value::Array(to_input(&hello())));
            if accepted {
                for frame in [
                    json!({"type":"response.created","response":{"id":"accepted"}}),
                    json!({"type":"response.output_text.delta","output_index":0,"delta":"abc"}),
                ] {
                    ws.send(Frame::text(frame.to_string())).await.unwrap();
                }
            }
            ws.send(Frame::text(
                r#"{"type":"error","status":405,"message":"POST required"}"#,
            ))
            .await
            .unwrap();
        };
        let (events, ()) = tokio::join!(read(response), server);
        assert!(matches!(
            events.last(),
            Some(AssistantEvent::Error {
                class: Class::Fatal,
                ..
            })
        ));
        let attempts = budget.history();
        assert_eq!(attempts.len(), 1);
        assert_eq!(attempts[0].upgrade_generation, None);
        assert_eq!(
            attempts[0].delivery,
            if accepted {
                Delivery::Accepted
            } else {
                Delivery::Rejected
            }
        );
        assert_eq!(attempts[0].status, Some(405));
        account.assert_dials(&["wss"]);
    }
}

#[tokio::test]
async fn warmup_standard_only_lite_and_the_default_client_cannot_switch() {
    for turn in ["warmup", "lite", "default"] {
        let (port, _) = spawn_mock_server(vec![unsupported()]).await;
        let account = Account::new(port).await;
        let client = if turn == "default" {
            OpenAi::chatgpt(account.auth.clone(), account.id.clone())
        } else {
            account.client(HttpFallback::StandardOnly)
        };
        let mut session = client
            .session_on(brief_settings(), |_| Wire {
                lite: turn == "lite",
                ..Wire::default()
            })
            .await
            .unwrap();
        let events = if turn == "warmup" {
            read(session.warm_up(4)).await
        } else {
            read(session.respond(&hello(), 4)).await
        };
        assert!(
            matches!(events.last(), Some(AssistantEvent::Error { .. })),
            "{turn}"
        );
        account.assert_dials(&["wss"]);
    }
}

#[tokio::test]
async fn lite_requires_explicit_local_cancellation_and_keeps_parallel_calls_off()
 {
    let mut upgrade = MockReply::json(426, "");
    upgrade.headers = vec![
        ("Upgrade".into(), "websocket".into()),
        ("Sec-WebSocket-Version".into(), "8".into()),
    ];
    let (port, requests) =
        spawn_mock_server(vec![upgrade, success("http")]).await;
    let account = Account::new(port).await;
    let client = account.client(HttpFallback::AllowLocalCancellation);
    let mut settings = brief_settings();
    settings.max_output_tokens = Some(32);
    assert!(
        client
            .session(settings)
            .await
            .unwrap_err()
            .to_string()
            .contains("output token limit")
    );
    account.assert_dials(&[]);
    let mut session = client
        .session_on(brief_settings(), |_| Wire {
            lite: true,
            reasoning_model: true,
            ..Wire::default()
        })
        .await
        .unwrap();
    let events = read(session.respond(&hello(), 4)).await;
    assert!(matches!(events.last(), Some(AssistantEvent::Done { .. })));
    account.assert_dials(&["wss", "https"]);
    let captured = requests.lock().unwrap();
    let body: Value = serde_json::from_str(&captured[1].body).unwrap();
    assert_eq!(body["input"], Value::Array(to_input(&hello())));
    assert_eq!(body["parallel_tool_calls"], false);
    assert!(body.get("reasoning").is_none());
    assert!(body.get("client_metadata").is_none());
    assert_eq!(body["include"], json!(["reasoning.encrypted_content"]));
}

#[tokio::test]
async fn new_clients_validate_endpoints_and_do_not_share_cooldowns() {
    let (port, _) = spawn_mock_server(vec![
        unsupported(),
        success("ok"),
        unsupported(),
        success("ok2"),
    ])
    .await;
    let account = Account::new(port).await;
    for _ in 0..2 {
        let mut session = account.session().await;
        let events = read(session.respond(&hello(), 2)).await;
        assert!(matches!(events.last(), Some(AssistantEvent::Done { .. })));
    }
    for custom in [
        Config {
            websocket_url: "wss://api.openai.com/else".into(),
            ..Config::default()
        },
        Config {
            api_base: Url::parse("https://example.org/v1/").unwrap(),
            ..Config::default()
        },
    ] {
        let auth = ChatGpt::with_dialer(
            Store::at(account._dir.path()),
            Local {
                port,
                dials: account.dials.clone(),
            },
            custom,
        );
        assert!(
            OpenAi::chatgpt_with_http_fallback(
                auth,
                account.id.clone(),
                HttpFallback::StandardOnly
            )
            .is_err()
        );
    }
    account.assert_dials(&["wss", "https", "wss", "https"]);
}

#[tokio::test]
async fn both_http_and_in_band_plan_denials_keep_their_details_and_do_not_start_cooldown()
 {
    let code = "subscription_sharing_usage_limit_exceeded";
    let error = json!({"message":"limit","code":code});
    let status = MockReply::json_with_headers(
        429,
        vec![("x-request-id".into(), "limited".into())],
        json!({"error":error}).to_string(),
    );
    let mut failed = MockReply::sse(sse_data_frame(&json!({
        "type":"response.failed","response":{"id":"billed","error":error,"usage":{"input_tokens":13,"output_tokens":4}}
    })));
    failed
        .headers
        .push(("x-request-id".into(), "billed".into()));
    let (port, _) =
        spawn_mock_server(vec![unsupported(), status, unsupported(), failed])
            .await;
    let account = Account::new(port).await;
    let client = account.client(HttpFallback::StandardOnly);
    let mut session = client.session(brief_settings()).await.unwrap();
    for id in ["limited", "billed"] {
        let budget = AttemptBudget::default();
        let events = read(session.respond_with(&hello(), 2, &budget)).await;
        let Some(AssistantEvent::Error {
            class: Class::Fatal,
            usage,
            ..
        }) = events.last()
        else {
            panic!("{events:?}")
        };
        let refusal = client.refusal().unwrap();
        assert_eq!(refusal.recovery, Recovery::UsageLimit);
        assert_eq!(refusal.code.as_deref(), Some(code));
        assert_eq!(refusal.request_id.as_deref(), Some(id));
        assert_eq!(budget.number(), 2);
        let attempt = &budget.history()[1];
        assert_eq!(attempt.code.as_deref(), Some(code));
        assert_eq!(attempt.transport, Some(TransportKind::Http));
        assert!(budget.retry(Class::Retryable, 0.0).is_none());
        if id == "billed" {
            assert_eq!(attempt.delivery, Delivery::Accepted);
            assert_eq!(usage.input, 13);
            assert!(usage.cost.total > 0.0);
        } else {
            assert_eq!(attempt.delivery, Delivery::Rejected);
            assert_eq!(attempt.status, Some(429));
        }
    }
    account.assert_dials(&["wss", "https", "wss", "https"]);
}

#[tokio::test]
async fn a_healthy_socket_continues_normally_with_the_http_option_enabled() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let account = Account::new(listener.local_addr().unwrap().port()).await;
    let mut session = account.session().await;
    let server = async {
        let (socket, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(socket).await.unwrap();
        for id in ["one", "two"] {
            let message =
                ws.next().await.unwrap().unwrap().into_text().unwrap();
            let request: Value = serde_json::from_str(&message).unwrap();
            if id == "one" {
                assert_eq!(request["input"], Value::Array(to_input(&hello())));
                assert!(request.get("previous_response_id").is_none());
            } else {
                assert_eq!(
                    request["input"],
                    Value::Array(to_input(&[user("again")]))
                );
                assert_eq!(request["previous_response_id"], "one");
            }
            for frame in [
                json!({"type":"response.created","response":{"id":id}}),
                json!({"type":"response.completed","response":{"id":id,"status":"completed"}}),
            ] {
                ws.send(Frame::text(frame.to_string())).await.unwrap();
            }
        }
    };
    let turns = async {
        let mut transcript = hello();
        for id in ["one", "two"] {
            let budget = AttemptBudget::default();
            let events =
                read(session.respond_with(&transcript, 3, &budget)).await;
            assert!(
                matches!(events.last(),Some(AssistantEvent::Done{response_id:Some(got),..}) if got==id),
                "{events:?}"
            );
            assert_eq!(budget.number(), 1);
            assert_eq!(budget.history()[0].delivery, Delivery::Completed);
            transcript.push(user("again"));
        }
    };
    tokio::join!(server, turns);
    account.assert_dials(&["wss"]);
}

#[tokio::test]
async fn changing_credentials_during_cooldown_requires_a_new_upgrade() {
    let (port, requests) = spawn_mock_server(vec![
        unsupported(),
        success("a"),
        unsupported(),
        success("b"),
    ])
    .await;
    let account = Account::new(port).await;
    let mut session = account.session().await;
    let events = read(session.respond(&hello(), 1)).await;
    assert!(matches!(events.last(), Some(AssistantEvent::Done { .. })));
    account.change_credential(false).await;
    let blocked = read(session.respond(&hello(), 2)).await;
    assert!(matches!(
        blocked.last(),
        Some(AssistantEvent::Error {
            class: Class::Fatal,
            ..
        })
    ));
    account.assert_dials(&["wss", "https"]);
    let events = read(session.respond(&hello(), 3)).await;
    assert!(matches!(events.last(), Some(AssistantEvent::Done { .. })));
    account.assert_dials(&["wss", "https", "wss", "https"]);
    for (i, req) in requests.lock().unwrap().iter().enumerate() {
        assert_eq!(
            req.headers["authorization"],
            if i < 2 {
                "Bearer secret-alpha"
            } else {
                "Bearer secret-beta"
            }
        );
    }
}

#[tokio::test]
async fn another_lane_cannot_claim_the_original_upgrade_refusal() {
    let (port, requests) =
        spawn_mock_server(vec![unsupported(), success("own")]).await;
    let account = Account::new(port).await;
    let client = account.client(HttpFallback::StandardOnly);
    let mut a = client.session(brief_settings()).await.unwrap();
    let mut b = client.session(brief_settings()).await.unwrap();
    let budget = AttemptBudget::default();
    let original = a.respond_with(&[user("original")], 1, &budget);
    // Leave the refusal queued. Only its original recipient has the right
    // to change routes, even if the other stream is read first.
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while budget.history()[0].upgrade_generation.is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let duplicate = read(b.respond_with(&[user("another")], 2, &budget)).await;
    assert!(
        matches!(duplicate.last(),Some(AssistantEvent::Error{class:Class::Fatal,message,..}) if message.contains("budget")),
        "{duplicate:?}"
    );
    assert_eq!(budget.number(), 1);
    let result = read(original).await;
    assert!(
        matches!(result.last(), Some(AssistantEvent::Done { .. })),
        "{result:?}"
    );
    assert_eq!(budget.number(), 2);
    account.assert_dials(&["wss", "https"]);
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    let body = &requests[1].body;
    assert!(body.contains("original") && !body.contains("another"));
}

async fn socket_failure(
    frames: &[Value],
) -> (Vec<AssistantEvent>, AttemptBudget) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let account = Account::new(listener.local_addr().unwrap().port()).await;
    let mut session = account.session().await;
    let budget = AttemptBudget::default();
    let serve = async {
        let (socket, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(socket).await.unwrap();
        let request: Value = serde_json::from_str(
            &ws.next().await.unwrap().unwrap().into_text().unwrap(),
        )
        .unwrap();
        assert_eq!(request["input"], Value::Array(to_input(&hello())));
        for frame in frames {
            ws.send(Frame::text(frame.to_string())).await.unwrap();
        }
    };
    let (events, ()) =
        tokio::join!(read(session.respond_with(&hello(), 3, &budget)), serve);
    assert_eq!(budget.number(), 1);
    account.assert_dials(&["wss"]);
    (events, budget)
}

async fn http_failure(
    frames: &[Value],
) -> (Vec<AssistantEvent>, AttemptBudget) {
    let body = frames.iter().map(sse_data_frame).collect::<String>();
    let (port, requests) =
        spawn_mock_server(vec![unsupported(), MockReply::sse(body)]).await;
    let account = Account::new(port).await;
    let mut session = account.session().await;
    let budget = AttemptBudget::default();
    let events = read(session.respond_with(&hello(), 3, &budget)).await;
    assert_eq!(requests.lock().unwrap().len(), 2);
    assert_eq!(budget.number(), 2);
    assert_eq!(budget.history()[1].reason, AttemptReason::HttpFallback);
    (events, budget)
}

#[tokio::test]
async fn identical_responses_failures_have_the_same_delivery_and_retry_rights()
{
    for (failure, before_ack, retryable) in [
        (
            json!({"type":"error","status":405,"message":"POST required"}),
            Delivery::Rejected,
            false,
        ),
        (
            json!({"type":"error","error":{"code":"invalid_api_key","type":"invalid_request_error","message":"bad key"}}),
            Delivery::Rejected,
            false,
        ),
        (
            json!({"type":"error","error":{"code":"subscription_sharing_usage_limit_exceeded","message":"limit"}}),
            Delivery::Rejected,
            false,
        ),
        (
            json!({"type":"error","error":{"code":"rate_limit_exceeded","message":"busy"}}),
            Delivery::Rejected,
            true,
        ),
        (
            json!({"type":"response.failed","response":{"id":"r1","error":{"code":"server_error","message":"stopped"},"usage":{"input_tokens":8,"output_tokens":4,"total_tokens":12}}}),
            Delivery::Accepted,
            false,
        ),
        (
            json!({"type":"response.function_call_arguments.delta","delta":"{"}),
            Delivery::Ambiguous,
            false,
        ),
    ] {
        for ack in [false, true] {
            let mut frames = Vec::new();
            if ack {
                frames.push(
                    json!({"type":"response.created","response":{"id":"r1"}}),
                );
            }
            frames.push(failure.clone());
            let (events, socket) = socket_failure(&frames).await;
            let (http_events, http) = http_failure(&frames).await;
            assert_eq!(events, http_events, "{frames:?}");
            let Some(AssistantEvent::Error { class, usage, .. }) =
                events.last()
            else {
                panic!("missing terminal error for {frames:?}");
            };
            if failure["response"]["usage"].is_object() {
                assert_eq!(usage.total_tokens, 12);
            }
            let expected = if ack { Delivery::Accepted } else { before_ack };
            for budget in [socket, http] {
                budget.wait_for_idle().await;
                let record = budget.history().pop().unwrap();
                assert_eq!(record.delivery, expected, "{frames:?} {record:?}");
                assert_eq!(record.class, Some(*class));
                assert_eq!(
                    budget.retry(*class, 0.).is_some(),
                    !ack && retryable,
                    "{frames:?} {record:?}"
                );
            }
        }
    }
}
