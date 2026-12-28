//! Compare an agent run (including events and in-memory SQLite) with a
//! collecting plugin request. Both use the same offline script and validate
//! the number of attempts, answer, usage and cost before reporting timing.

use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use futures_util::StreamExt;
use heiko_agent::{
    agent::Agent,
    event::{RunEvent, StopReason},
    plugin::ask_outside,
};
use heiko_ai::{
    llm::Settings,
    message::{StopReason as MessageStop, Usage},
    retry::RetryPolicy,
};
use heiko_testing::{inference::samples, scripted::ScriptedModel};
use serde_json::json;
use tokio_util::sync::CancellationToken;

fn parameter(name: &str, default: usize) -> usize {
    std::env::var(name)
        .map_or(default, |v| v.parse().expect("unsigned integer"))
}

fn main() {
    heiko_testing::block_on_io(measure());
}

async fn measure() {
    let mode = std::env::var("MODE").unwrap_or_else(|_| "side".into());
    assert!(matches!(mode.as_str(), "side" | "agent"));
    let turns = parameter("TURNS", 200);
    let blocks = parameter("BLOCKS", 8);
    let failures = parameter("FAILURES", 0);
    assert!(turns > 0 && blocks > 0 && failures <= 2);
    let mut script = ScriptedModel::new();
    for _ in 0..turns {
        for _ in 0..failures {
            script = script.turn(|t| {
                t.error("rate_limit_exceeded", "busy")
                    .usage(10, 1)
                    .cost(0.25)
            });
        }
        script = script.turn(|mut t| {
            for _ in 0..blocks {
                t = t.text("abcdef");
            }
            t.usage(20, 3).cost(0.5)
        });
    }
    let policy = RetryPolicy {
        base: Duration::ZERO,
        ..Default::default()
    };
    let agent = Agent::new(script.clone()).warmup(false).retry(policy);
    let store = heiko_store_sqlite::memory().await.unwrap();
    let cancel = CancellationToken::new();
    let expected = vec!["abcdef"; blocks].join("\n");
    let live_expected = "abcdef".repeat(blocks);
    let mut measurements = Vec::with_capacity(turns);
    let start = Instant::now();
    for _ in 0..turns {
        let sent = Instant::now();
        let mut first_text = None;
        let usage = if mode == "agent" {
            let mut run = agent.start("go", &store);
            let mut text = String::new();
            let mut retries = 0;
            {
                let mut events = run.events();
                while let Some(event) = events.next().await {
                    match event {
                        RunEvent::TextDelta { delta, .. } => {
                            first_text.get_or_insert_with(|| sent.elapsed());
                            text.push_str(&delta);
                        }
                        RunEvent::Retry { attempt, delay, .. } => {
                            retries += 1;
                            assert_eq!(attempt as usize, retries + 1);
                            assert_eq!(delay, Duration::ZERO);
                        }
                        _ => {}
                    }
                }
            }
            let outcome = run.outcome().await.unwrap();
            assert_eq!(outcome.stop, StopReason::Stop);
            assert_eq!(text, live_expected);
            assert_eq!(outcome.text, expected);
            assert_eq!(retries, failures);
            outcome.usage
        } else {
            let charged = Mutex::new((Usage::default(), 0));
            let message = ask_outside(
                &script,
                Settings::default(),
                &[],
                policy,
                &cancel,
                &|usage| {
                    let mut state = charged.lock().unwrap();
                    state.0 += usage;
                    state.1 += 1;
                },
            )
            .await
            .unwrap();
            assert_eq!(message.stop_reason, MessageStop::Stop);
            assert_eq!(message.text(), expected);
            assert_eq!(message.usage.output, 3);
            let (usage, reports) = charged.into_inner().unwrap();
            assert_eq!(reports, failures + 1);
            usage
        };
        assert_eq!(usage.output, 3 + failures as u64);
        assert_eq!(usage.cost.total, 0.5 + 0.25 * failures as f64);
        measurements.push(samples::Sample {
            first_text,
            complete: sent.elapsed(),
        });
    }
    let wall = start.elapsed();
    let attempts = script.requests().len();
    assert_eq!(attempts, turns * (1 + failures));
    println!(
        "{}",
        samples::report(
            json!({
                "mode":mode,"turns":turns,"blocks":blocks,"failures":failures,"attempts":attempts,
                "wall_ns":wall.as_nanos(),"turns_per_second":turns as f64/wall.as_secs_f64()
            }),
            &[measurements]
        )
    );
}
