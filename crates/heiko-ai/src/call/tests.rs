use super::*;
use crate::{
    event::{DoneReason, ErrorReason},
    message::UsageCost,
    retry::{
        AttemptOutcome,
        Delivery,
        Quota,
        TransportKind,
        activity::Activity,
    },
};

fn begin(call: &mut InferenceCall, now: Instant) {
    assert!(matches!(
        call.step(Input::Ready, || now, || unreachable!()),
        Effect::Send
    ));
    assert!(matches!(
        call.advance(Input::Event(AssistantEvent::Start {
            model: "m".into(),
            timestamp: 42,
            response_id: None
        })),
        Effect::Read
    ));
}

fn fail() -> Input {
    Input::Event(AssistantEvent::Error {
        reason: ErrorReason::Error,
        message: "busy".into(),
        usage: Usage {
            output: 7,
            cost: UsageCost {
                total: 0.2,
                ..Default::default()
            },
            ..Default::default()
        },
        class: Class::Retryable,
    })
}

#[test]
fn retry_wakes_once_and_charges_once_even_when_interrupted() {
    let now = Instant::now();
    for interrupt in [None, Some(Input::Cancel), Some(Input::Deadline)] {
        let mut call = InferenceCall::new(AttemptBudget::default());
        begin(&mut call, now);
        let Effect::Retry {
            attempt,
            at,
            delay,
            previous,
        } = call.step(fail(), || now, || 0.5)
        else {
            panic!("no backoff")
        };
        assert_eq!(attempt, 2);
        assert_eq!(delay, Duration::from_secs(1));
        assert_eq!(at, now + delay);
        assert_eq!(previous.usage.output, 7);
        assert!(matches!(
            call.step(
                Input::Ready,
                || at - Duration::from_nanos(1),
                || unreachable!()
            ),
            Effect::Ignore
        ));
        assert!(matches!(call.advance(fail()), Effect::Ignore));
        let completed = interrupt.is_none();
        if let Some(input) = interrupt {
            let expected = if matches!(input, Input::Cancel) {
                End::Cancelled
            } else {
                End::Deadline
            };
            assert!(
                matches!(call.advance(input), Effect::Finish(end) if end == expected)
            );
        } else {
            begin(&mut call, at);
            assert!(matches!(call.advance(Input::Ready), Effect::Ignore));
            assert!(matches!(
                call.advance(Input::Event(AssistantEvent::Done {
                    reason: DoneReason::Stop,
                    usage: Usage {
                        output: 3,
                        ..Default::default()
                    },
                    response_id: None
                })),
                Effect::Finish(End::Response)
            ));
        }
        assert!(matches!(call.advance(Input::Cancel), Effect::Ignore));
        assert!(matches!(call.advance(fail()), Effect::Ignore));
        assert_eq!(call.budget().number(), 2);
        let (answer, spent) = call.into_parts();
        assert_eq!(answer.is_finished(), completed);
        assert_eq!(spent.output, 7);
        assert_eq!(spent.cost.total, 0.2);
        assert_eq!(
            answer.partial().map(|m| m.usage.output),
            completed.then_some(3)
        );
    }
}

#[test]
fn only_the_first_rejected_terminal_can_add_to_the_ledger() {
    for bad_terminal in [false, true] {
        let now = Instant::now();
        let mut call = InferenceCall::new(AttemptBudget::default());
        begin(&mut call, now);
        let Effect::Retry { at, .. } = call.step(fail(), || now, || 0.5) else {
            panic!("expected retry");
        };
        assert!(matches!(
            call.step(Input::Ready, || at, || unreachable!()),
            Effect::Send
        ));
        let invalid = if bad_terminal {
            // A retryable Error before Start is still a grammar failure.
            fail()
        } else {
            Input::Event(AssistantEvent::TextStart { index: 0 })
        };
        let Effect::Finish(End::Invalid { error, reported }) =
            call.advance(invalid)
        else {
            panic!("invalid event did not stop the call");
        };
        assert_eq!(error.position, 0);
        assert_eq!(reported.map(|u| u.output), bad_terminal.then_some(7));
        assert!(matches!(call.advance(fail()), Effect::Ignore));
        assert_eq!(call.budget().number(), 2);
        let (answer, other) = call.into_parts();
        assert!(answer.partial().is_none());
        assert_eq!(other.output, if bad_terminal { 14 } else { 7 });
    }
}

#[test]
fn acknowledgement_output_and_loss_each_block_replay_on_both_routes() {
    for kind in [TransportKind::WebSocket, TransportKind::Http] {
        for ack in [false, true] {
            for text in [false, true] {
                for refused in [false, true] {
                    let mut call = InferenceCall::new(AttemptBudget::default());
                    begin(&mut call, Instant::now());
                    let budget = call.budget().clone();
                    let mut activity = Activity::claim(
                        budget.clone(),
                        kind,
                        &Quota::new(None),
                    )
                    .unwrap();
                    activity.dispatch();
                    if ack {
                        activity.acknowledge();
                    }
                    if text {
                        assert!(matches!(
                            call.advance(Input::Event(
                                AssistantEvent::TextStart { index: 0 }
                            )),
                            Effect::Read
                        ));
                        let fragment = AssistantEvent::TextDelta {
                            index: 0,
                            delta: "once".into(),
                        };
                        activity.observe(&fragment);
                        assert!(
                            matches!(call.advance(Input::Event(fragment)), Effect::Emit(Delta::Text { delta, .. }) if delta=="once")
                        );
                    }
                    activity.finish(if refused {
                        AttemptOutcome::Rejected(Class::Retryable)
                    } else {
                        AttemptOutcome::Interrupted
                    });
                    drop(activity);
                    let expected = if ack || text {
                        Delivery::Accepted
                    } else if refused {
                        Delivery::Rejected
                    } else {
                        Delivery::Ambiguous
                    };
                    assert_eq!(budget.history()[0].delivery, expected);
                    let end = call.advance(fail());
                    if refused && !ack && !text {
                        assert!(matches!(
                            end,
                            Effect::Retry { attempt: 2, .. }
                        ));
                        assert_eq!(budget.number(), 2);
                    } else {
                        assert!(matches!(end, Effect::Finish(End::Response)));
                        assert!(matches!(
                            call.advance(Input::Closed),
                            Effect::Ignore
                        ));
                        assert_eq!(budget.number(), 1);
                        assert_eq!(
                            call.into_parts().0.finish().unwrap().text(),
                            if text { "once" } else { "" }
                        );
                    }
                    heiko_testing::block_on(async {
                        tokio::time::timeout(
                            Duration::from_secs(1),
                            budget.wait_for_idle(),
                        )
                        .await
                        .unwrap();
                    });
                }
            }
        }
    }
}

/// A third-party adapter has no transport evidence and may even mark a
/// partially delivered answer retryable. Model it with an independent
/// schedule in integer seconds and a ledger of the terminals actually seen.
#[hegel::test(test_cases = 500)]
fn replay_and_charges_follow_the_trace(tc: hegel::TestCase) {
    use hegel::generators as gs;

    use crate::retry::RetryPolicy;

    let max = tc.draw(gs::integers::<u32>().min_value(1).max_value(5));
    let limit = tc.draw(gs::integers::<u64>().max_value(22));
    let start = Instant::now();
    let time = |s| start + Duration::from_secs(s);
    let policy = RetryPolicy {
        max_attempts: max,
        ..Default::default()
    };
    let mut call = InferenceCall::new(
        AttemptBudget::new(policy).with_deadline(time(limit)),
    );
    let mut scheduled = 0;
    let mut billed = 0;
    let mut earlier = 0;
    let mut reserved = 1;
    loop {
        let now = time(scheduled);
        let entry = call.step(Input::Ready, || now, || unreachable!());
        if scheduled >= limit {
            assert!(matches!(entry, Effect::Finish(End::Deadline)));
            break;
        }
        assert!(matches!(entry, Effect::Send));
        assert!(matches!(
            call.advance(Input::Event(AssistantEvent::Start {
                model: "custom".into(),
                response_id: None,
                timestamp: 0
            })),
            Effect::Read
        ));
        let visible = tc.draw(gs::integers::<u8>().max_value(4)) == 1;
        if visible {
            assert!(matches!(
                call.advance(Input::Event(AssistantEvent::TextStart {
                    index: 0
                })),
                Effect::Read
            ));
            assert!(
                matches!(call.advance(Input::Event(AssistantEvent::TextDelta {
                index:0,delta:"once".into()
            })),Effect::Emit(Delta::Text{delta,..}) if delta=="once")
            );
        }
        let outcome = tc.draw(gs::integers::<u8>().max_value(10));
        let class = match outcome {
            7 => Class::ContextOverflow,
            8 => Class::Fatal,
            _ => Class::Retryable,
        };
        let units = 1u64 << (reserved - 1);
        let (input, expected) = match outcome {
            9 => (Input::Closed, End::MissingTerminal),
            10 => (Input::Cut, End::Cut),
            _ => {
                billed += units;
                let error = AssistantEvent::Error {
                    reason: ErrorReason::Error,
                    message: "failed".into(),
                    usage: Usage {
                        output: units,
                        cost: UsageCost {
                            total: units as f64 / 8.,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    class,
                };
                let end = if !visible && class == Class::ContextOverflow {
                    End::ContextOverflow
                } else {
                    End::Response
                };
                (Input::Event(error), end)
            }
        };
        let next = scheduled + units;
        let effect = call.step(input, || now, || 0.5);
        if outcome >= 7 || visible || reserved >= max || next >= limit {
            assert!(matches!(effect,Effect::Finish(end) if end==expected));
            break;
        }
        reserved += 1;
        earlier += units;
        assert!(matches!(effect,Effect::Retry{attempt,at,previous,..}
            if attempt==reserved && at==time(next) && previous.usage.output==units));
        // A stray terminal or timer from the previous attempt is inert.
        assert!(matches!(call.advance(fail()), Effect::Ignore));
        assert!(matches!(
            call.step(Input::Ready, || now, || unreachable!()),
            Effect::Ignore
        ));
        match tc.draw(gs::integers::<u8>().max_value(6)) {
            1 => {
                assert!(matches!(
                    call.advance(Input::Cancel),
                    Effect::Finish(End::Cancelled)
                ));
                break;
            }
            2 => scheduled = limit,
            _ => scheduled = next,
        }
    }
    for late in [
        Input::Cancel,
        Input::Deadline,
        Input::Ready,
        Input::Closed,
        Input::Cut,
        fail(),
    ] {
        assert!(matches!(call.advance(late), Effect::Ignore));
    }
    assert_eq!(call.budget().number(), reserved);
    let (answer, spent) = call.into_parts();
    assert_eq!(spent.output, earlier);
    let mut total = spent;
    if let Some(message) = answer.partial() {
        total += &message.usage;
    }
    assert_eq!(total.output, billed);
    assert_eq!(total.cost.total, billed as f64 / 8.);
}
