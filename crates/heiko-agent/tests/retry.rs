//! Retries of failed responses inside the loop
//! (`docs/reference/agent-loop.md`, "Retries"), driven through `Agent`
//! with `ScriptedModel`, `heiko_store_sqlite::memory()` and paused time.

use std::time::Duration;

use common::{drain_run, memory_store, stored};
use futures_util::StreamExt;
use hegel::{TestCase, generators as gs};
use heiko_agent::{
    agent::Agent,
    event::{RunEvent, StopReason},
};
use heiko_ai::{
    message::{Message, StopReason as MessageStop},
    retry::RetryPolicy,
};
use heiko_testing::{
    block_on,
    generators,
    scripted::{ScriptedModel, TurnBuilder},
};
use tokio::time::Instant;

use crate::common;

/// A retryable failure, as the scripts draw it.
#[derive(
    Debug, Clone, Copy, hegel::PrettyPrintable, hegel::DefaultGenerator,
)]
enum Retryable {
    ServerError,
    RateLimited,
    NeverStarted,
}

fn fail(t: TurnBuilder, kind: Retryable) -> TurnBuilder {
    match kind {
        Retryable::ServerError => {
            t.error("server_error", "try again").usage(10, 1)
        }
        Retryable::RateLimited => {
            t.error("rate_limit_exceeded", "slow down").usage(10, 1)
        }
        Retryable::NeverStarted => t.fails_before_start(),
    }
}

/// The output tokens a failure reports: one for a response that
/// streamed, none for one that never started.
fn reported(kind: Retryable) -> i64 {
    match kind {
        Retryable::ServerError | Retryable::RateLimited => 1,
        Retryable::NeverStarted => 0,
    }
}

/// The most a backoff before attempt `attempt` (the second attempt is
/// 2) may wait: `base * 2^(attempt - 2)`, capped at `max_delay`
/// (`docs/reference/agent-loop.md`, "Retries"), computed here rather
/// than asked of the policy.
fn backoff_cap(policy: &RetryPolicy, attempt: u32) -> Duration {
    policy
        .base
        .saturating_mul(1 << (attempt - 2))
        .min(policy.max_delay)
}

/// Retries over drawn failure runs, against a model: a turn fails `k`
/// times in a row in retryable ways, then succeeds, under a drawn policy
/// of `max` attempts. A `Retry` event announces each new attempt with a
/// delay within the backoff cap, and the run waits at least that long.
/// If `k < max` the run recovers: the model is asked `k + 1` times, and
/// none of the failed responses is stored. Otherwise the run fails after
/// exactly `max` requests, and only the last failure is stored.
#[hegel::test(test_cases = 60)]
#[hegel::explicit_test_case(
    failures = vec![Retryable::ServerError, Retryable::NeverStarted],
    policy = RetryPolicy {
        max_attempts: 0,
        base: Duration::from_millis(1500),
        max_delay: Duration::from_secs(4),
    },
    max_attempts = 2u32,
)]
#[hegel::explicit_test_case(
    failures = vec![Retryable::RateLimited, Retryable::ServerError],
    policy = RetryPolicy {
        max_attempts: 0,
        base: Duration::from_millis(1500),
        max_delay: Duration::from_secs(4),
    },
    max_attempts = 3u32,
)]
fn retryable_failures_are_retried_within_the_policy(tc: TestCase) {
    let failures: Vec<Retryable> =
        tc.draw(gs::vecs(gs::default::<Retryable>()).max_size(4));
    let policy = tc.draw(generators::retry_policy());
    let max_attempts = tc.draw(gs::integers::<u32>().min_value(1).max_value(5));
    let policy = RetryPolicy {
        max_attempts,
        ..policy
    };
    let mut llm = ScriptedModel::new();
    for &kind in &failures {
        llm = llm.turn(move |t| fail(t, kind));
    }
    llm = llm.turn(|t| t.text("done").usage(10, 1));
    block_on(async {
        let store = memory_store().await;
        let started = Instant::now();
        let (events, outcome) = drain_run(
            Agent::new(llm.clone()).retry(policy).start("go", &store),
        )
        .await;
        let elapsed = started.elapsed();

        let retries: Vec<(u32, Duration)> = events
            .iter()
            .filter_map(|e| match e {
                RunEvent::Retry {
                    turn: 1,
                    attempt,
                    delay,
                    ..
                } => Some((*attempt, *delay)),
                RunEvent::Retry { .. } => panic!("retry outside turn 1"),
                _ => None,
            })
            .collect();
        for &(attempt, delay) in &retries {
            assert!(delay <= backoff_cap(&policy, attempt), "{retries:?}");
        }
        let waited: Duration = retries.iter().map(|(_, delay)| *delay).sum();
        assert!(elapsed >= waited, "waited {elapsed:?} of {retries:?}");
        let attempts: Vec<u32> = retries.iter().map(|(a, _)| *a).collect();
        let transcript = stored(&store, &outcome.run.0).await;
        let k = failures.len() as u32;
        // Every attempt asked is paid for, the retried ones too.
        let asked = k.min(policy.max_attempts) as usize;
        let paid: i64 =
            failures[..asked].iter().copied().map(reported).sum::<i64>()
                + i64::from(k < policy.max_attempts);
        let record = store.run(&outcome.run.0).await.unwrap().unwrap();
        assert_eq!(record.output_tokens, paid, "{failures:?}");
        if k < policy.max_attempts {
            assert_eq!(outcome.stop, StopReason::Stop);
            assert_eq!(outcome.text, "done");
            assert_eq!(llm.requests().len() as u32, k + 1);
            assert_eq!(attempts, (2..=k + 1).collect::<Vec<_>>());
            assert_eq!(transcript.len(), 2, "{transcript:?}");
            assert!(matches!(transcript[1], Message::Assistant(_)));
        } else {
            let StopReason::Error(error) = &outcome.stop else {
                panic!("{:?}", outcome.stop)
            };
            assert_eq!(llm.requests().len() as u32, policy.max_attempts);
            assert_eq!(attempts, (2..=policy.max_attempts).collect::<Vec<_>>());
            // The input, then the last failure; the failures retried
            // before it are never stored.
            assert_eq!(transcript.len(), 2, "{transcript:?}");
            assert!(matches!(transcript[0], Message::User(_)));
            let Message::Assistant(last) = &transcript[1] else {
                panic!("{transcript:?}")
            };
            assert_eq!(last.stop_reason, MessageStop::Error);
            assert_eq!(last.error_message.as_ref(), Some(error));
        }
    });
}

/// Failures that retrying cannot fix are not retried: a quota error, an
/// invalid request, a connection dropped after output began, and the
/// ChatGPT plan's usage limit, dead subscriber context and restrictions.
/// The run ends in error, stored as failed.
#[test]
fn fatal_failures_are_not_retried() {
    let cases: [fn(TurnBuilder) -> TurnBuilder; 6] = [
        |t| t.error("insufficient_quota", "pay up"),
        |t| t.error("invalid_api_key", "who are you"),
        |t| t.dropped(),
        |t| t.error("subscription_sharing_usage_limit_exceeded", "limit"),
        |t| t.error("subscription_sharing_invalid_user", "who"),
        |t| t.error("subscription_sharing_user_not_eligible", "no"),
    ];
    for case in cases {
        let llm = ScriptedModel::new().turn(case).turn(|t| t.text("never"));
        block_on(async {
            let store = memory_store().await;
            let outcome =
                Agent::new(llm.clone()).run("go", &store).await.unwrap();
            assert!(matches!(outcome.stop, StopReason::Error(_)));
            assert_eq!(llm.requests().len(), 1);
            // The run is stored as failed.
            let record = store.run(&outcome.run.0).await.unwrap().unwrap();
            assert!(matches!(
                record.completion,
                Some(heiko_store::Completion::Failed { .. })
            ));
        });
    }
}

/// A cancel during the backoff ends the run as cancelled at once,
/// without another request.
#[test]
fn a_cancel_during_backoff_ends_the_run() {
    let llm = ScriptedModel::new()
        .turn(|t| t.error("server_error", "try again"))
        .turn(|t| t.text("never"));
    block_on(async {
        let store = memory_store().await;
        let policy = RetryPolicy {
            max_attempts: 3,
            base: Duration::from_secs(3600),
            max_delay: Duration::from_secs(3600),
        };
        let mut run = Agent::new(llm.clone()).retry(policy).start("go", &store);
        {
            let mut events = run.events();
            loop {
                match events.next().await {
                    Some(RunEvent::Retry { .. }) => break,
                    Some(_) => {}
                    None => panic!("the run never retried"),
                }
            }
        }
        run.cancel();
        let outcome = run.outcome().await.unwrap();
        assert_eq!(outcome.stop, StopReason::Cancelled);
        assert_eq!(llm.requests().len(), 1);
    });
}

/// The case found: a turn that failed in a retryable way and then
/// answered charged only the answer, not the failed attempt it paid for.
#[test]
fn a_retried_attempt_is_paid_for() {
    let llm = ScriptedModel::new()
        .turn(|t| t.error("server_error", "try again").usage(100, 7))
        .turn(|t| t.text("done").usage(100, 3));
    block_on(async {
        let store = memory_store().await;
        let policy = RetryPolicy {
            base: Duration::ZERO,
            max_delay: Duration::ZERO,
            ..RetryPolicy::default()
        };
        let outcome = Agent::new(llm)
            .retry(policy)
            .run("go", &store)
            .await
            .unwrap();
        let record = store.run(&outcome.run.0).await.unwrap().unwrap();
        assert_eq!(record.output_tokens, 10, "7 retried, then 3");
    });
}

/// Even a custom model adapter that misclassifies the failure must not
/// make a second generation after the run has forwarded content.
#[test]
fn a_retryable_error_after_output_is_an_interruption() {
    let llm = ScriptedModel::new()
        .turn(|t| {
            t.text("partial")
                .interrupted("busy", heiko_ai::retry::Class::Retryable)
                .usage(7, 2)
        })
        .turn(|t| t.text("second generation"));
    block_on(async {
        let store = memory_store().await;
        let (events, outcome) =
            drain_run(Agent::new(llm.clone()).start("go", &store)).await;
        assert!(matches!(outcome.stop, StopReason::Error(_)));
        assert_eq!(llm.requests().len(), 1);
        assert_eq!(outcome.usage.output, 2);
        assert!(!events.iter().any(|e| matches!(e, RunEvent::Retry { .. })));
        let live: String = events
            .iter()
            .filter_map(|event| match event {
                RunEvent::TextDelta { delta, .. } => Some(delta.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(live, "partial");
    });
}

#[test]
fn an_expired_run_sends_nothing() {
    use heiko_agent::{event::LimitKind, limits::Limits};
    block_on(async {
        let store = memory_store().await;
        let llm = ScriptedModel::new().turn(|t| t.text("too late"));
        let outcome = Agent::new(llm.clone())
            .warmup(true)
            .limits(Limits::default().timeout(Duration::ZERO))
            .run("go", &store)
            .await
            .unwrap();
        assert_eq!(outcome.stop, StopReason::Limit(LimitKind::Time));
        assert!(llm.requests().is_empty());
        assert!(llm.warm_ups().is_empty());
    });
}

#[test]
fn the_run_deadline_interrupts_silence_text_and_uncommitted_tools() {
    use heiko_agent::{event::LimitKind, limits::Limits};
    let stall = Duration::from_secs(3600);
    for step in 0..3 {
        let llm = ScriptedModel::new().turn(move |t| match step {
            0 => t.text("too late").delay(stall),
            1 => t.text("partial text").stall(stall),
            _ => t
                .tool_call("write", serde_json::json!({}))
                .text("partial")
                .stall(stall),
        });
        block_on(async {
            let store = memory_store().await;
            let run = Agent::new(llm.clone())
                .limits(Limits::default().timeout(Duration::from_secs(30)))
                .start("go", &store);
            // Keep Tokio from jumping to SQLite's maintenance timers while
            // the store's worker thread prepares the run.
            let clock = async {
                while llm.requests().is_empty() {
                    tokio::task::yield_now().await;
                }
                tokio::time::advance(Duration::from_secs(31)).await;
                std::future::pending::<()>().await
            };
            let (events, outcome) = tokio::select! {
                result = drain_run(run) => result,
                _ = clock => unreachable!(),
            };
            assert_eq!(outcome.stop, StopReason::Limit(LimitKind::Time));
            assert_eq!(llm.requests().len(), 1);
            assert!(!events.iter().any(|e| matches!(
                e,
                RunEvent::Retry { .. } | RunEvent::ToolStart { .. }
            )));
            let visible: String = events
                .iter()
                .filter_map(|event| match event {
                    RunEvent::TextDelta { delta, .. } => Some(delta.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(visible.is_empty(), step == 0);
            let transcript = stored(&store, &outcome.run.0).await;
            let Some(Message::Assistant(partial)) = transcript.last() else {
                panic!("the interrupted response was lost");
            };
            assert_eq!(partial.stop_reason, MessageStop::Aborted);
            assert_eq!(partial.text(), visible);
        });
    }
}

#[test]
fn warmup_and_backoff_receive_the_same_absolute_inference_deadline() {
    use std::sync::{Arc, Mutex};

    use futures_util::{FutureExt, future::BoxFuture};
    use heiko_ai::{
        llm::{
            EventStream,
            Llm,
            LlmError,
            LlmSession,
            ReasoningEffort,
            Settings,
        },
        message::{Timestamp, Usage},
        retry::AttemptBudget,
    };

    #[derive(Default)]
    struct Log {
        attempts: Mutex<Vec<(bool, u32, Option<Instant>)>>,
    }

    struct Observed(Arc<Log>, Box<dyn LlmSession>);

    struct Provider(Arc<Log>);
    impl Llm for Provider {
        fn open(
            &self,
            settings: Settings,
        ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
            let log = self.0.clone();
            async move {
                let model = ScriptedModel::new()
                    .turn(|t| t.fails_before_start())
                    .turn(|t| t.text("ok"));
                Ok(Box::new(Observed(log, model.open(settings).await?))
                    as Box<dyn LlmSession>)
            }
            .boxed()
        }
    }
    impl LlmSession for Observed {
        fn settings(&self) -> &Settings {
            self.1.settings()
        }
        fn set_reasoning(&mut self, effort: Option<ReasoningEffort>) {
            self.1.set_reasoning(effort);
        }
        fn respond(&mut self, _: &[Message], _: Timestamp) -> EventStream {
            panic!("the runner bypassed the budget")
        }
        fn respond_with(
            &mut self,
            input: &[Message],
            time: Timestamp,
            budget: &AttemptBudget,
        ) -> EventStream {
            self.0.attempts.lock().unwrap().push((
                false,
                budget.number(),
                budget.deadline(),
            ));
            self.1.respond_with(input, time, budget)
        }
        fn warm_up_with(
            &mut self,
            time: Timestamp,
            budget: &AttemptBudget,
        ) -> BoxFuture<'static, Result<Usage, LlmError>> {
            self.0.attempts.lock().unwrap().push((
                true,
                budget.number(),
                budget.deadline(),
            ));
            self.1.warm_up(time)
        }
    }
    heiko_testing::block_on_io(async {
        let log = Arc::new(Log::default());
        let store = memory_store().await;
        let limit = Duration::from_secs(60);
        let before = Instant::now();
        let outcome = Agent::new(Provider(log.clone()))
            .limits(heiko_agent::limits::Limits::default().timeout(limit))
            .warmup(true)
            .retry(RetryPolicy {
                max_attempts: 2,
                base: Duration::from_millis(1),
                max_delay: Duration::from_millis(1),
            })
            .run("go", &store)
            .await
            .unwrap();
        assert_eq!(outcome.text, "ok");
        let trace = log.attempts.lock().unwrap();
        assert_eq!(trace.len(), 3, "{trace:?}");
        let at = trace[0].2.expect("warmup deadline");
        assert!(at >= before + limit && at <= Instant::now() + limit);
        assert_eq!(
            &*trace,
            &[
                (true, 1, Some(at)),
                (false, 1, Some(at)),
                (false, 2, Some(at))
            ]
        );
    });
}
