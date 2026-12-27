//! Local TLS inference, from request serialization to validated SSE
//! completion. Run the same workload with MODE=once, http1 or http2.
//! Include the cold first turn. Set RUNS, TURNS, PAYLOAD and DELTAS.

#![allow(
    clippy::disallowed_methods,
    reason = "a benchmark is a synchronous entry point (ADR 0028)"
)]

#[path = "../tests/common/https.rs"]
mod https;
#[path = "../tests/common/sse.rs"]
mod sse;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use futures_util::StreamExt;
use heiko_ai::{
    event::{Accumulator, AssistantEvent},
    http::{Client, Limits, Request},
    message::StopReason,
    openrouter::{SseResponsesParser, classify_http_error},
    retry::{AttemptBudget, Delivery},
    sse::{SseTurn, drive_sse_with_client},
};
use http::Version;
use serde_json::{Value, json};

fn parameter(name: &str, default: usize) -> usize {
    std::env::var(name)
        .map_or(default, |v| v.parse().expect("unsigned integer"))
}

fn distribution(mut times: Vec<Duration>) -> Value {
    times.sort_unstable();
    let nth = |p: usize| times[(times.len() * p).div_ceil(100) - 1].as_micros();
    json!({"p50":nth(50),"p99":nth(99),"max":nth(100)})
}

async fn measure() {
    let mode = std::env::var("MODE").unwrap_or_else(|_| "http1".into());
    let runs = parameter("RUNS", 1);
    let turns = parameter("TURNS", 200);
    let payload = parameter("PAYLOAD", 8192);
    let deltas = parameter("DELTAS", 32);
    assert!(runs > 0 && turns > 0 && deltas > 0);
    assert!(matches!(mode.as_str(), "once" | "http1" | "http2"));
    let body = Arc::new(
        json!({"model":"test","input":"x".repeat(payload),"stream":true,"store":false}),
    );
    let expected = Arc::new("delta".repeat(deltas));
    let response =
        sse::openrouter_sse_payload("id", &vec!["delta"; deltas], false, 11, 7);
    let peer = https::Peer::start(
        true,
        128,
        serde_json::to_vec(&*body).unwrap().into(),
        response.into(),
    )
    .await;
    let client = Client::new(
        peer.tls.clone(),
        Limits {
            max_idle_per_host: if mode == "once" { 0 } else { 8 },
            prefer_http2: mode == "http2",
            ..Limits::default()
        },
    );
    let version = if mode == "http2" {
        Version::HTTP_2
    } else {
        Version::HTTP_11
    };
    let start = Instant::now();
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..runs {
        let (client, url, body, expected) = (
            client.clone(),
            peer.url.clone(),
            body.clone(),
            expected.clone(),
        );
        tasks.spawn(async move {
            let mut samples = Vec::with_capacity(turns);
            for _ in 0..turns {
                let start = Instant::now();
                let budget = AttemptBudget::default();
                let turn = SseTurn::new(
                    "test",
                    1,
                    SseResponsesParser::new("test", 1),
                    classify_http_error,
                )
                .with_budget(&budget);
                let (url, body) = (url.clone(), body.clone());
                let mut events = drive_sse_with_client(
                    client.clone(),
                    Default::default(),
                    turn,
                    "local",
                    move || async move { Ok(Request::post_json(url, &body)) },
                );
                let mut acc = Accumulator::new();
                let mut first = None;
                let mut count = 0;
                while let Some(ev) = events.next().await {
                    if let AssistantEvent::TextDelta { delta, .. } = &ev {
                        first.get_or_insert_with(|| start.elapsed());
                        assert_eq!(delta, "delta");
                        count += 1;
                    }
                    acc.push(ev).unwrap();
                }
                let message = acc.finish().unwrap();
                let elapsed = start.elapsed();
                assert_eq!(
                    message.stop_reason,
                    StopReason::Stop,
                    "{message:?}"
                );
                assert_eq!(message.text(), expected.as_str());
                assert_eq!(message.usage.total_tokens, 18);
                assert_eq!(count, deltas);
                let attempts = budget.history();
                assert_eq!(attempts.len(), 1);
                assert_eq!(attempts[0].http_version, Some(version));
                assert_eq!(attempts[0].delivery, Delivery::Completed);
                samples.push((first.unwrap(), elapsed));
            }
            samples
        });
    }
    let mut first = Vec::new();
    let mut total = Vec::new();
    while let Some(result) = tasks.join_next().await {
        for (ttft, elapsed) in result.unwrap() {
            first.push(ttft);
            total.push(elapsed);
        }
    }
    let wall = start.elapsed().as_secs_f64();
    let (handshakes, h2, requests) = peer.counts();
    assert_eq!(requests, runs * turns);
    assert_eq!(h2, if mode == "http2" { handshakes } else { 0 });
    if mode == "once" {
        assert_eq!(handshakes, requests);
    } else if mode == "http2" {
        assert_eq!(handshakes, 1);
    }
    // For HTTP/1.1 an idle checkout can race another dial. Count the
    // handshakes separately from POSTs, even with a single caller.
    println!(
        "{}",
        json!({"mode":mode, "runs":runs,"turns":turns,"payload":payload,"deltas":deltas,
        "handshakes":handshakes,"h2":h2,"requests":requests,
        "turns_per_second": (requests as f64 / wall).round() as u64,
        "ttft_us":distribution(first), "turn_us":distribution(total)})
    );
}

fn main() {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(measure());
}
