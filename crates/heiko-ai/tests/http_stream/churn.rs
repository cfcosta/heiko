//! Keep responses unread across sibling turns. A refused third call must
//! consume no socket, while cancelling a reader must release both local
//! capacity and the peer's stream credit.

use std::{io, time::Duration};

use futures_util::StreamExt;
use heiko_ai::{
    event::Accumulator,
    http::{Client, Limits, Request},
    message::StopReason,
    openrouter::{SseResponsesParser, classify_http_error},
    retry::{AttemptBudget, Delivery},
    sse::{SseTurn, drive_sse_with_client},
};
use serde_json::json;
use tokio::time::timeout;

use crate::common::{
    https::{LocalTls, Peer},
    openrouter_sse_payload,
};

#[test]
fn cancelling_readers_releases_capacity_and_closes_retired_connections() {
    churn(8);
}

#[test]
#[ignore = "nightly"]
fn cancelling_readers_releases_capacity_nightly() {
    // Longer local soaks use the same assertions as the nightly run.
    let rounds = std::env::var("HEIKO_HTTP_SOAK_ROUNDS")
        .map_or(256, |n| n.parse::<usize>().expect("number of rounds"));
    churn(rounds.max(256));
}

fn churn(rounds: usize) {
    heiko_testing::block_on_io(async {
        for h2 in [false, true] {
            let protocol = if h2 { "http2" } else { "http1" };
            println!("begin {protocol} rounds={rounds}");
            let response =
                openrouter_sse_payload("answer", &["o", "k"], true, 7, 5);
            let peer = Peer::start(h2, 2, "{}".into(), response.into()).await;
            let client = Client::new(
                peer.tls.clone(),
                Limits {
                    max_active: 2,
                    max_waiting: 0,
                    max_idle_per_host: 1,
                    prefer_http2: h2,
                    ..Limits::default()
                },
            );
            let large = || {
                Request::post_json(peer.url.join("/large").unwrap(), &json!({}))
            };
            for round in 0..rounds {
                timeout(Duration::from_secs(10), async {
                    let mut paused = client.open(large()).await.unwrap();
                    if round % 2 == 1 {
                        let chunk = paused.bytes().await.unwrap().unwrap();
                        assert!(
                            !chunk.is_empty() && chunk.len() < 2 * 1024 * 1024
                        );
                        assert!(chunk.iter().all(|b| *b == 1));
                    }
                    let other = client.open(large()).await.unwrap();
                    assert_eq!(
                        client.open(large()).await.unwrap_err().kind(),
                        io::ErrorKind::WouldBlock
                    );
                    assert_eq!(peer.counts().2, round * 3 + 2);
                    drop(other);
                    sibling(&client, &peer).await;
                    drop(paused);
                    // Only one idle socket may stay after each burst.
                    settled(&peer, 1).await;
                })
                .await
                .unwrap_or_else(|_| {
                    panic!(
                        "stalled at round {round}, HTTP/2={h2}, active={}",
                        peer.active()
                    )
                });
            }
            drop(client);
            timeout(Duration::from_secs(5), settled(&peer, 0))
                .await
                .unwrap();
            let (handshakes, negotiated, calls) = peer.counts();
            assert_eq!(calls, rounds * 3);
            println!(
                "end {protocol} requests={calls} handshakes={handshakes} used={} active={}",
                peer.used(),
                peer.active()
            );
            if h2 {
                assert_eq!((handshakes, negotiated, peer.used()), (1, 1, 1));
            } else {
                assert_eq!(negotiated, 0);
                // The unread large responses each retire their own socket.
                assert!(peer.used() >= 2 * rounds);
            }
            peer.shutdown().await;
        }
    });
}

async fn settled(peer: &Peer, maximum: usize) {
    while peer.active() > maximum {
        tokio::task::yield_now().await;
    }
}

async fn sibling(client: &Client<LocalTls>, peer: &Peer) {
    let budget = AttemptBudget::default();
    let turn = SseTurn::new(
        "test",
        0,
        SseResponsesParser::new("test", 0),
        classify_http_error,
    )
    .with_budget(&budget);
    let request = Request::post_json(peer.url.clone(), &json!({}));
    let mut stream = drive_sse_with_client(
        client.clone(),
        Default::default(),
        turn,
        "local",
        move || async move { Ok(request) },
    );
    let mut result = Accumulator::new();
    while let Some(event) = stream.next().await {
        result.push(event).unwrap();
    }
    let answer = result.finish().unwrap();
    assert_eq!(answer.stop_reason, StopReason::Stop, "{answer:?}");
    assert_eq!(answer.text(), "ok");
    assert_eq!(answer.usage.total_tokens, 12);
    budget.wait_for_idle().await;
    assert_eq!(budget.number(), 1);
    assert_eq!(budget.history()[0].delivery, Delivery::Completed);
}
