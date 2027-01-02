//! Checking a key and looking at a model server, against local ones.

#![allow(
    clippy::disallowed_methods,
    reason = "integration tests are synchronous entry points (ADR 0028)"
)]

use std::time::Duration;

use hegel::{TestCase, generators as gs};
use heiko_ai::{
    keyed::{
        Connection,
        server::{self, ServerKind, ServerTrouble, address, look},
    },
    providers,
};
use serde_json::{Value, json};

use crate::common::{MockReply, PlainTcp, spawn_mock_server};

const SOON: Duration = Duration::from_secs(5);

async fn check(replies: Vec<MockReply>) -> (Result<(), String>, usize) {
    let groq = providers::provider("groq").unwrap();
    let (port, requests) = spawn_mock_server(replies).await;
    let connection = Connection {
        provider: groq.id.clone(),
        name: groq.name.clone(),
        wire: groq.wire,
        url: format!("http://127.0.0.1:{port}").parse().unwrap(),
        key: Some("gsk_secret".into()),
        models: groq.models.clone(),
    };
    let checked = connection.check_over(&PlainTcp).await;
    let asked = requests.lock().unwrap().len();
    (checked, asked)
}

fn refused(status: u16, message: &str) -> MockReply {
    let body = json!({ "error": { "message": message } });
    MockReply::json(status, body.to_string())
}

#[tokio::test]
async fn a_key_is_good_when_a_model_answers() {
    assert_eq!(
        check(vec![MockReply::sse("data: {}\n\n")]).await,
        (Ok(()), 1)
    );
    // The account lacks the first model only.
    let replies = vec![
        refused(404, "no such model"),
        MockReply::sse("data: {}\n\n"),
    ];
    assert_eq!(check(replies).await, (Ok(()), 2));
    // Whoever is told to slow down was let in.
    assert_eq!(check(vec![refused(429, "slow down")]).await, (Ok(()), 1));
}

#[tokio::test]
async fn a_bad_key_says_so_after_one_request_and_never_repeats_it() {
    let (checked, asked) =
        check(vec![refused(401, "Wrong key gsk_secret")]).await;
    assert_eq!(asked, 1);
    assert_eq!(checked.unwrap_err(), "Groq did not accept this key.");

    let broke = MockReply::json(
        429,
        json!({ "error": {
            "message": "gsk_secret is out of credit",
            "code": "insufficient_quota",
        } })
        .to_string(),
    );
    let (checked, asked) = check(vec![broke]).await;
    assert_eq!(asked, 1);
    assert_eq!(checked.unwrap_err(), "Groq: … is out of credit");
}

async fn look_at(
    replies: Vec<(u16, Value)>,
    path: &str,
) -> (Result<server::Server, ServerTrouble>, Vec<String>) {
    let replies = replies
        .into_iter()
        .map(|(status, body)| MockReply::json(status, body.to_string()))
        .collect();
    let (port, requests) = spawn_mock_server(replies).await;
    let url = address(&format!("127.0.0.1:{port}{path}")).unwrap();
    let found = look(&PlainTcp, &url, None, SOON).await;
    let asked = requests.lock().unwrap();
    (found, asked.iter().map(|r| r.path.clone()).collect())
}

#[tokio::test]
async fn ollama_offers_the_models_that_use_tools() {
    let (found, _) = look_at(
        vec![
            (
                200,
                json!({ "models": [{ "name": "a:8b" }, { "name": "b" }] }),
            ),
            (
                200,
                json!({
                    "capabilities": ["completion", "tools", "thinking"],
                    "model_info": { "qwen3.context_length": 40_960 },
                }),
            ),
            (200, json!({ "capabilities": ["embedding"] })),
        ],
        "/v1/",
    )
    .await;
    let found = found.unwrap();
    assert_eq!(found.kind, ServerKind::Ollama);
    assert_eq!(found.url.path(), "/v1");
    let [model] = found.models.as_slice() else {
        panic!("{:?}", found.models)
    };
    assert_eq!((model.id.as_str(), model.context), ("a:8b", 40_960));
    assert!(model.reasoning && !model.images);
}

#[tokio::test]
async fn lm_studio_says_what_each_model_can_do() {
    let row = |id: &str, kind: &str, can: &[&str]| {
        json!({
            "id": id, "type": kind, "capabilities": can,
            "max_context_length": 32_768,
        })
    };
    let (found, _) = look_at(
        vec![
            (404, json!({ "error": "Unexpected endpoint" })),
            (
                200,
                json!({ "data": [
                row("a", "vlm", &["tool_use"]),
                row("b", "llm", &[]),
                row("c", "embeddings", &["tool_use"]),
            ] }),
            ),
        ],
        "",
    )
    .await;
    let found = found.unwrap();
    assert_eq!(found.kind, ServerKind::LmStudio);
    assert_eq!(found.models.len(), 1);
    assert!(found.models[0].images);
}

#[tokio::test]
async fn another_server_is_found_with_or_without_v1() {
    let list = json!({ "data": [{ "id": "m", "max_model_len": 8_000 }] });
    let missing = || (404, json!({}));
    let (found, asked) =
        look_at(vec![missing(), missing(), missing(), (200, list)], "").await;
    let found = found.unwrap();
    assert_eq!(found.kind, ServerKind::Other);
    assert_eq!(found.url.path(), "/v1");
    assert_eq!(found.models[0].context, 8_000);
    assert_eq!(asked.last().unwrap(), "/v1/models");

    let (found, _) =
        look_at(vec![missing(), missing(), (401, json!({}))], "/v1").await;
    assert_eq!(found, Err(ServerTrouble::Key));
    let (found, _) =
        look_at(vec![missing(), missing(), missing()], "/v1").await;
    assert_eq!(found, Err(ServerTrouble::NoList));
}

#[tokio::test]
async fn nobody_home_is_said_plainly() {
    // A port that was free a moment ago.
    let port = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let url = address(&format!("127.0.0.1:{port}")).unwrap();
    assert_eq!(
        look(&PlainTcp, &url, None, SOON).await,
        Err(ServerTrouble::Unreachable)
    );
}

#[test]
fn an_address_is_read_as_people_write_it() {
    for (written, expected) in [
        ("localhost:8000", "http://localhost:8000/"),
        (" 192.168.1.5:1234/v1/ ", "http://192.168.1.5:1234/v1"),
        ("box.tail1.ts.net", "http://box.tail1.ts.net/"),
        ("[::1]:80/v1", "http://[::1]/v1"),
        ("llm.example.com/v1", "https://llm.example.com/v1"),
        (
            "https://llm.example.com/v1/chat/completions",
            "https://llm.example.com/v1",
        ),
    ] {
        assert_eq!(address(written).unwrap().as_str(), expected);
    }
    for wrong in ["", "ftp://a", "https://me:pw@a.com", "http://", "a b"] {
        assert_eq!(address(wrong), Err(ServerTrouble::Address), "{wrong}");
    }
}

/// The key goes in a header of every request: never in the clear to a
/// stranger.
#[hegel::test]
fn plain_http_only_goes_to_a_server_nearby(tc: TestCase) {
    let part = || gs::integers::<u8>();
    let ip: [u8; 4] = [
        tc.draw(part()),
        tc.draw(part()),
        tc.draw(part()),
        tc.draw(part()),
    ];
    let ip = std::net::Ipv4Addr::from(ip);
    let own = ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || (ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64);
    let http = address(&format!("http://{ip}/v1"));
    if own {
        assert_eq!(http.unwrap().scheme(), "http");
    } else {
        assert_eq!(http, Err(ServerTrouble::Exposed));
        assert_eq!(address(&ip.to_string()).unwrap().scheme(), "https");
    }
}

#[test]
fn a_name_on_the_internet_needs_https() {
    for name in ["api.example.com", "local.example.com", "notlocal.com"] {
        assert_eq!(
            address(&format!("http://{name}")),
            Err(ServerTrouble::Exposed)
        );
    }
}
