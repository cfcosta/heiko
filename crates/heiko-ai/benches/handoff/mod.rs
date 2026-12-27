//! Match the same sequential conversation at the lane boundary. Reopen
//! the lane every turn, retaining the exact same input cache in all arms.
//! An unnamed lane can reuse a socket but never takes its continuation.
//! A named lane can do both. No treatment flag is sent on the wire.

use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

use futures_util::{SinkExt, StreamExt};
use heiko_ai::{
    event::{Accumulator, AssistantEvent},
    history::Transcript,
    message::{Message, StopReason},
    responses::{
        input::InputCache,
        request::{Settings, fields},
    },
    retry::{AttemptBudget, Delivery},
    ws::{
        io::{connection::Connector, driver::Transport},
        proto::{
            continuation::Body,
            pool::{Affinity, Limits},
        },
    },
};
use serde_json::{Value, json};
use tokio::io::DuplexStream;
use tokio_tungstenite::tungstenite::{
    self,
    client::IntoClientRequest as _,
    http,
};

use super::{Config, Counters, response, samples, user};

struct Peer {
    config: Config,
    delta: bool,
    connections: AtomicU64,
    seen: Counters,
    payload: String,
    answer: String,
}

struct ConnectorFor(Arc<Peer>);

impl Connector for ConnectorFor {
    type Stream = DuplexStream;
    async fn connect(&self) -> io::Result<(DuplexStream, http::Request<()>)> {
        let (client, wire) = tokio::io::duplex(1 << 20);
        tokio::spawn(self.0.clone().serve(wire));
        Ok((
            client,
            "ws://bench/v1/responses".into_client_request().unwrap(),
        ))
    }
}

impl Peer {
    async fn serve(self: Arc<Self>, wire: DuplexStream) {
        let mut socket = tokio_tungstenite::accept_async(wire).await.unwrap();
        self.connections.fetch_add(1, Ordering::Relaxed);
        while let Some(Ok(tungstenite::Message::Text(text))) =
            socket.next().await
        {
            // There is only one outstanding request across all sockets.
            let prior = self.seen.full.load(Ordering::Relaxed)
                + self.seen.delta.load(Ordering::Relaxed);
            self.seen
                .bytes_in
                .fetch_add(text.len() as u64, Ordering::Relaxed);
            let frame: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(frame["type"], "response.create");
            assert_eq!(frame["model"], "gpt-bench");
            let input = frame["input"].as_array().unwrap();
            if self.delta && prior > 0 {
                assert_eq!(
                    frame["previous_response_id"],
                    format!("resp_{prior}")
                );
                assert_eq!(input.len(), 1);
                assert_eq!(input[0]["role"], "user");
                assert_eq!(input[0]["content"][0]["text"], self.payload);
                self.seen.delta.fetch_add(1, Ordering::Relaxed);
            } else {
                assert!(frame.get("previous_response_id").is_none());
                assert_eq!(input.len() as u64, 2 * prior + 1);
                assert_eq!(input[0]["role"], "user");
                assert_eq!(input[0]["content"][0]["text"], "start");
                for (i, pair) in
                    input[1..].as_chunks::<2>().0.iter().enumerate()
                {
                    assert_eq!(pair[0]["role"], "assistant");
                    assert_eq!(pair[0]["id"], format!("msg_{}", i + 1));
                    assert_eq!(pair[0]["content"][0]["text"], self.answer);
                    assert_eq!(pair[1]["role"], "user");
                    assert_eq!(pair[1]["content"][0]["text"], self.payload);
                }
                self.seen.full.fetch_add(1, Ordering::Relaxed);
            }
            if !self.config.think.is_zero() {
                tokio::time::sleep(self.config.think).await;
            }
            for frame in response(prior + 1, self.config.deltas) {
                socket
                    .send(tungstenite::Message::text(frame.to_string()))
                    .await
                    .unwrap();
            }
        }
    }
}

pub(super) async fn run(config: Config, mode: &str) {
    assert_eq!(config.runs, 1, "WS_CONTROL requires RUNS=1");
    assert!(config.deltas > 0);
    assert!(
        matches!(mode, "cold" | "full" | "delta"),
        "WS_CONTROL must be cold, full or delta"
    );
    let peer = Arc::new(Peer {
        config,
        delta: mode == "delta",
        seen: Counters::default(),
        connections: AtomicU64::new(0),
        payload: "x".repeat(config.payload),
        answer: (0..config.deltas).map(|i| format!("token{i} ")).collect(),
    });
    let transport = Transport::start(
        ConnectorFor(peer.clone()),
        Limits {
            max_idle: usize::from(mode != "cold"),
            ..Default::default()
        },
    );
    let fields = Arc::new(fields(&Settings {
        model: "gpt-bench".into(),
        instructions: Some("You are a benchmark.".into()),
        ..Default::default()
    }));
    let mut transcript = Transcript::from(vec![user("start".into())]);
    let mut input = InputCache::new();
    let mut samples = Vec::with_capacity(config.turns as usize);
    let started = Instant::now();
    for id in 1..=config.turns {
        let turn = Instant::now();
        let affinity = if peer.delta {
            Affinity::new("path", None)
        } else {
            Affinity::default()
        };
        let lane = transport.reserve_lane(affinity).await.unwrap();
        let body =
            Body::with_items(fields.clone(), input.input_history(&transcript));
        assert_eq!(input.work().converted, if id == 1 { 1 } else { 2 });
        let budget = AttemptBudget::default();
        let mut stream =
            lane.request_with(body, "gpt-bench".into(), 0, &budget);
        let mut accumulator = Accumulator::new();
        let mut first_text = None;
        let mut n = 0;
        while let Some(event) = stream.next().await {
            if let AssistantEvent::TextDelta { delta, .. } = &event {
                first_text.get_or_insert_with(|| turn.elapsed());
                assert_eq!(delta, &format!("token{n} "));
                n += 1;
            }
            accumulator.push(event).unwrap();
        }
        let message = accumulator.finish().unwrap();
        assert_eq!(message.stop_reason, StopReason::Stop);
        assert_eq!(message.response_id, Some(format!("resp_{id}")));
        assert_eq!(message.text(), peer.answer);
        assert_eq!(message.usage.total_tokens, 100 + config.deltas);
        assert_eq!(n, config.deltas);
        assert_eq!(budget.number(), 1);
        assert_eq!(budget.history()[0].delivery, Delivery::Completed);
        samples.push(samples::Sample {
            first_text,
            complete: turn.elapsed(),
        });
        transcript.push(Message::Assistant(message));
        transcript.push(user(peer.payload.clone()));
    }
    let elapsed = started.elapsed();
    let full = peer.seen.full.load(Ordering::Relaxed);
    let delta = peer.seen.delta.load(Ordering::Relaxed);
    let connections = peer.connections.load(Ordering::Relaxed);
    assert_eq!(full, if peer.delta { 1 } else { config.turns });
    assert_eq!(delta + full, config.turns);
    assert_eq!(connections, if mode == "cold" { config.turns } else { 1 });
    assert_eq!(
        transport.stats().await.unwrap().connections_opened,
        connections
    );
    println!(
        "{}",
        samples::report(
            json!({
                "mode":mode,"full":full,"delta":delta,"handshakes":connections,
                "payload":config.payload,"deltas":config.deltas,"think_ms":config.think.as_millis(),
                "wall_ns":elapsed.as_nanos(),"bytes_sent":peer.seen.bytes_in.load(Ordering::Relaxed),
                "turns_per_second":config.turns as f64/elapsed.as_secs_f64(),
            }),
            &[samples]
        )
    );
}
