//! An agent's streams (ADR 0037), against real servers on 127.0.0.1:
//! server-sent events that drop and come back with `Last-Event-ID`, a
//! websocket, a `parse` that fails without stopping its stream, repeats
//! that fire once, a secret header that never shows, and a stream that a
//! new version drops.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
#![allow(
    clippy::result_large_err,
    reason = "tungstenite's handshake callback answers with its own error type"
)]

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use heiko_agents::{Agents, Trigger, clock::FakeClock};
use heiko_net::secrets::SecretStore;
use heiko_vcs::{Checkout, CheckoutRepo, Identity};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use tokio_tungstenite::tungstenite::Message as WsMessage;

use crate::common::{self, MONDAY_EIGHT, SimpleHost};

/// The secret the streams' headers name, and its value.
const SECRET: &str = "ci";
const VALUE: &str = "s3cr3t-stream-token";

struct Fixture {
    home: tempfile::TempDir,
    host: Arc<SimpleHost>,
    agents: Agents,
}

impl Fixture {
    /// The agent `watch` with `source` as its `src/agent.luau`, its secret
    /// in the store.
    async fn new(source: &str) -> Self {
        let home = tempfile::tempdir().unwrap();
        common::init_agent_repo(home.path(), "watch", source);
        let config_dir = home.path().join("config");
        SecretStore::of_agent(&config_dir, "watch")
            .set(SECRET, VALUE)
            .await
            .unwrap();
        let host = SimpleHost::immediate(&config_dir);
        let agents = Agents::at(
            home.path().join("agents"),
            home.path().join("state"),
            host.clone(),
            Arc::new(FakeClock::new(MONDAY_EIGHT, 0)),
        )
        .with_stream_waits(
            Duration::from_millis(20),
            Duration::from_millis(100),
        );
        agents.registry().scan().await;
        Self { home, host, agents }
    }

    /// The events every turn heard so far, by id.
    fn heard(&self) -> Vec<(String, String)> {
        self.host.conversation.heard_ids()
    }

    async fn trigger(&self, name: &str) -> Option<Trigger> {
        common::find_trigger(&self.agents, name).await
    }

    /// Ticks until `done` holds, for at most ten seconds.
    async fn until<F: Future<Output = bool>>(
        &self,
        what: &str,
        done: impl FnMut() -> F,
    ) {
        common::tick_until(&self.agents, &self.host.conversation, what, done)
            .await;
    }
}

/// An agent with one stream at `stream`, whose `parse` reads each frame's
/// data as `{ "n": ... }`, gives `n:<n>` as its id, and fails on what is
/// not JSON.
fn agent(stream: &str) -> String {
    format!(
        r#"
local heiko = require("heiko")
return heiko.agent {{
  triggers = {{
    feed = {{
      stream = {{ {stream}, headers = {{ authorization = "Bearer " .. heiko.secret("ci") }} }},
      parse = function(frame, state)
        if frame.event == "ping" then return nil end
        local n = json.decode(frame.data).n
        state.frames = (state.frames or 0) + 1
        return {{ id = "n:" .. n, data = {{ n = n, frames = state.frames }} }}
      end,
    }},
  }},
}}
"#
    )
}

/// A request's head, as it came.
async fn read_head(stream: &mut tokio::net::TcpStream) -> String {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).await.unwrap() == 0 {
            break;
        }
        head.push(byte[0]);
    }
    String::from_utf8_lossy(&head).to_lowercase()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn server_sent_events_come_back_from_the_last_id_and_fire_once() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let heads = Arc::new(Mutex::new(Vec::new()));
    let (seen, server_heads) =
        (Arc::new(tokio::sync::Notify::new()), heads.clone());
    let closed = seen.clone();
    tokio::spawn(async move {
        let mut connection = 0;
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let head = read_head(&mut stream).await;
            server_heads.lock().unwrap().push(head);
            connection += 1;
            let body: &[u8] = match connection {
                // A comment, an event, a ping, then one `parse` cannot
                // read; then it drops.
                1 => b": hello\n\nid: 1\ndata: {\"n\":1}\n\nevent: ping\ndata: x\n\nid: 2\ndata: not json\n\n",
                // From the last id: one it had, then a new one; it stays.
                _ => b"id: 3\ndata: {\"n\":1}\n\nid: 4\ndata: {\"n\":3}\n\n",
            };
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
                      connection: close\r\n\r\n",
                )
                .await
                .unwrap();
            stream.write_all(body).await.unwrap();
            stream.flush().await.unwrap();
            if connection == 1 {
                drop(stream);
            } else {
                // Held open until the client goes.
                let closed = closed.clone();
                tokio::spawn(async move {
                    let mut buffer = [0u8; 64];
                    while stream.read(&mut buffer).await.unwrap_or(0) > 0 {}
                    closed.notify_one();
                });
            }
        }
    });
    let f = Fixture::new(&agent(&format!("sse = \"http://{address}/events\"")))
        .await;
    f.until("both events are heard", || async { f.heard().len() >= 2 })
        .await;
    assert_eq!(
        f.heard(),
        [
            ("n:1".to_owned(), "{\"frames\":1,\"n\":1}".to_owned()),
            // The state `parse` keeps carried on across the drop: the
            // ping and the frame it could not read made no event, and
            // the repeat of n:1 fired nothing.
            ("n:3".to_owned(), "{\"frames\":3,\"n\":3}".to_owned()),
        ]
    );
    let heads = heads.lock().unwrap().clone();
    assert!(
        heads[0].contains("accept: text/event-stream"),
        "{}",
        heads[0]
    );
    assert!(heads[0].contains(&format!("authorization: bearer {VALUE}")));
    assert!(!heads[0].contains("last-event-id"), "{}", heads[0]);
    assert!(heads[1].contains("last-event-id: 2"), "{}", heads[1]);
    // Open now, and the `parse` failure is behind it.
    f.until("the stream shows open", || async {
        f.trigger("feed").await.unwrap().live == Some(true)
    })
    .await;
    assert_eq!(f.trigger("feed").await.unwrap().error, None);

    // A new version without the stream closes it.
    let next = CheckoutRepo::init(
        f.home.path().join("next"),
        Identity::default(),
        &heiko_agents::package(
            "watch",
            "local heiko = require(\"heiko\")\n\
             return heiko.agent { triggers = { hourly = { every = \"1h\" } } }\n",
        ),
    )
    .unwrap();
    let trunk = next.trunk().unwrap();
    let repo =
        heiko_vcs::JjRepository::new(Checkout::from(next), Identity::default());
    f.agents.registry().reload("watch", &repo, &trunk).await;
    f.agents.tick().await;
    tokio::time::timeout(Duration::from_secs(10), seen.notified())
        .await
        .expect("the server saw the stream close");
    assert_eq!(f.trigger("feed").await, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failing_stream_says_why_without_its_secret_and_tries_again() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let tries = Arc::new(Mutex::new(0));
    let counted = tries.clone();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            read_head(&mut stream).await;
            *counted.lock().unwrap() += 1;
            // It refuses, and says the token back.
            let body = format!("bad token {VALUE}");
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 401 Unauthorized\r\ncontent-length: {}\r\n\
                         connection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        }
    });
    let f = Fixture::new(&agent(&format!("sse = \"http://{address}/events\"")))
        .await;
    f.until("it tried three times", || async {
        *tries.lock().unwrap() >= 3
    })
    .await;
    let trigger = f.trigger("feed").await.unwrap();
    assert_eq!(trigger.live, Some(false));
    let error = trigger.error.unwrap();
    assert!(error.contains("401"), "{error}");
    assert!(!error.contains(VALUE), "{error}");
    assert!(f.heard().is_empty());
    f.agents.close_streams().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_websockets_messages_are_frames_and_it_opens_again() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let authorizations = Arc::new(Mutex::new(Vec::new()));
    let seen = authorizations.clone();
    tokio::spawn(async move {
        let mut connection = 0;
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            connection += 1;
            let seen = seen.clone();
            let mut socket = tokio_tungstenite::accept_hdr_async(
                stream,
                move |request: &tokio_tungstenite::tungstenite::handshake::server::Request,
                      response| {
                    seen.lock().unwrap().push(
                        request
                            .headers()
                            .get("authorization")
                            .map(|value| value.to_str().unwrap().to_owned()),
                    );
                    Ok(response)
                },
            )
            .await
            .unwrap();
            if connection == 1 {
                socket.send(WsMessage::text("{\"n\":1}")).await.unwrap();
                socket.send(WsMessage::text("not json")).await.unwrap();
                socket.close(None).await.unwrap();
            } else {
                socket.send(WsMessage::text("{\"n\":2}")).await.unwrap();
                // Held open.
                while socket.next().await.is_some() {}
            }
        }
    });
    let source = agent(&format!("websocket = \"ws://{address}/ticks\""))
        .replace("frame.event == \"ping\"", "false");
    let f = Fixture::new(&source).await;
    f.until("both messages are heard", || async { f.heard().len() >= 2 })
        .await;
    let ids: Vec<String> = f.heard().into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids, ["n:1", "n:2"]);
    let authorizations = authorizations.lock().unwrap().clone();
    assert_eq!(authorizations[0], Some(format!("Bearer {VALUE}")));
    assert!(authorizations.len() >= 2);
    f.agents.close_streams().await;
}

/// A busy stream writes its agent's file about once a second, not once a
/// frame, and what it keeps is written all the same. Each turn the frames
/// start writes once of its own, and the ticks here start one whenever a
/// frame waits, so those writes are not the stream's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_busy_stream_writes_its_agent_s_file_seldom() {
    const FRAMES: usize = 60;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        read_head(&mut stream).await;
        let mut body = String::from(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n",
        );
        for n in 0..FRAMES {
            body.push_str(&format!("id: {n}\ndata: {{\"n\":{n}}}\n\n"));
        }
        stream.write_all(body.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();
        // Held open until the client goes.
        let mut buffer = [0u8; 64];
        while stream.read(&mut buffer).await.unwrap_or(0) > 0 {}
    });
    let f = Fixture::new(&agent(&format!("sse = \"http://{address}/events\"")))
        .await;
    let before = f.agents.kept_writes();
    f.until("every frame is heard", || async {
        f.heard().len() >= FRAMES
    })
    .await;
    let turns = f.host.conversation.turns.lock().unwrap().len() as u64;
    let writes = f.agents.kept_writes() - before - turns;
    assert!(
        writes < FRAMES as u64 / 2,
        "{writes} writes for {FRAMES} frames, besides {turns} turns"
    );
    // What it keeps is written within a second, or at once when asked.
    f.agents.flush().await.unwrap();
    let kept = std::fs::read_to_string(
        f.home
            .path()
            .join("state")
            .join("agents")
            .join("watch.json"),
    )
    .unwrap();
    assert!(
        kept.contains(&format!("\"last_id\":\"{}\"", FRAMES - 1)),
        "{kept}"
    );
}
