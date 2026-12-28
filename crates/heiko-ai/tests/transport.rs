//! The transport end to end: the real driver, pool, lanes, connection
//! tasks and WebSocket codec, against `FakeOpenAi` in a turmoil
//! simulation, with faults drawn by Hegel (`docs/reference/testing.md`,
//! "Testing the WebSocket layer").

use std::{cell::RefCell, rc::Rc};

use hegel::{TestCase, generators as gs};
use heiko_ai::{
    event::{Accumulator, AssistantEvent},
    message::{
        AssistantBlock,
        AssistantMessage,
        InputBlock,
        Message,
        StopReason,
        TextContent,
        ToolResultMessage,
    },
    responses::{
        input::{response_items, to_input},
        request::body,
    },
    ws::{
        io::driver::Transport,
        proto::{
            lane::{CONNECTION_LIMIT_REACHED, PREVIOUS_RESPONSE_NOT_FOUND},
            pool::{Affinity, Limits, PoolStats},
        },
    },
};
use heiko_testing::{
    fake_openai::{FakeOpenAi, Reply},
    openai,
};
use serde_json::{Value, json};

use crate::common::{
    SimConnector,
    brief_settings,
    model_settings,
    reply_for,
    run_transport,
    user,
};

/// A fault the server applies to one turn's first attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, hegel::PrettyPrintable)]
enum Fault {
    None,
    /// The server forgets the lane's previous response.
    Evict,
    /// The connection reached its age limit.
    ConnectionLimit,
    /// The connection drops before any frame.
    DropBeforeOutput,
    /// The connection drops after output started: the turn fails, and
    /// the caller retries it.
    DropMidStream,
    /// Accepted by the server, then silent. The caller must see the failure.
    StallBeforeOutput,
    /// The server goes silent after output started: after the stall
    /// timeout the turn fails, as a drop mid-stream does.
    StallMidStream,
}

impl Fault {
    /// An accepted request may already be billable even before any output.
    fn interrupted(self) -> bool {
        matches!(
            self,
            Self::DropMidStream
                | Self::StallMidStream
                | Self::DropBeforeOutput
                | Self::StallBeforeOutput
        )
    }
}

/// The transport's limits in these tests: OpenAI's, with a short stall
/// timeout so a silent server is noticed within the simulation.
fn limits() -> Limits {
    Limits {
        stall_timeout: std::time::Duration::from_secs(3),
        ..Limits::default()
    }
}

/// One scripted turn: the response the model gives, and the fault on
/// the way.
#[derive(Debug, Clone)]
struct Turn {
    message: AssistantMessage,
    fault: Fault,
}

/// How OpenAI reports a completed response: `ToolUse` when it called a
/// tool, `Stop` otherwise.
fn completed_stop_reason(message: &AssistantMessage) -> StopReason {
    if message
        .content
        .iter()
        .any(|b| matches!(b, AssistantBlock::ToolCall(_)))
    {
        StopReason::ToolUse
    } else {
        StopReason::Stop
    }
}

/// The tool results the caller appends after an assistant turn.
fn results_for(message: &AssistantMessage) -> Vec<Message> {
    message
        .content
        .iter()
        .filter_map(|block| match block {
            AssistantBlock::ToolCall(call) => {
                Some(Message::ToolResult(ToolResultMessage {
                    tool_call_id: call.id.clone(),
                    tool_name: call.name.clone(),
                    content: vec![InputBlock::Text(TextContent {
                        text: "ok".into(),
                        text_signature: None,
                    })],
                    details: None,
                    meter: None,
                    is_error: false,
                    timestamp: 0,
                }))
            }
            _ => None,
        })
        .collect()
}

/// What the client saw: each turn's transcript, each message it got
/// back, and the pool's counters at the end.
type Outcome = (Vec<Vec<Message>>, Vec<AssistantMessage>, PoolStats);

/// A multi-turn run over the transport. The input the server rebuilds
/// for every accepted request equals the full input of that turn; the
/// caller sees one `Start` per turn and gets each message back intact;
/// recoveries never surface as errors; and `PoolStats` agrees with what
/// the server received.
#[hegel::test(test_cases = 40)]
fn run_over_transport(tc: TestCase) {
    run_over_transport_body(tc)
}

/// [`run_over_transport`] with more cases, for the nightly tier.
#[hegel::test(profile = "nightly_slow")]
#[ignore = "nightly"]
fn run_over_transport_nightly(tc: TestCase) {
    run_over_transport_body(tc)
}

fn run_over_transport_body(tc: TestCase) {
    let turn_count = tc.draw(gs::integers::<usize>().min_value(1).max_value(5));
    let turns: Vec<Turn> = (0..turn_count)
        .map(|i| {
            let mut message = tc.draw(openai::wire_assistant_message());
            // Every turn completes; failures are the faults' job.
            if matches!(
                message.stop_reason,
                StopReason::Error | StopReason::Aborted
            ) {
                message.stop_reason = completed_stop_reason(&message);
                message.error_message = None;
            }
            message.response_id = Some(format!("resp_{i}"));
            let fault = if i == 0 {
                // No previous response to lose on the first turn.
                tc.draw(gs::sampled_from(vec![
                    Fault::None,
                    Fault::DropBeforeOutput,
                ]))
            } else {
                tc.draw(gs::sampled_from(vec![
                    Fault::None,
                    Fault::Evict,
                    Fault::ConnectionLimit,
                    Fault::DropBeforeOutput,
                    Fault::DropMidStream,
                    Fault::StallBeforeOutput,
                    Fault::StallMidStream,
                ]))
            };
            Turn { message, fault }
        })
        .collect();

    let mut replies = Vec::new();
    for turn in &turns {
        let frames = openai::draw_response_frames(&tc, &turn.message);
        let respond = Reply::Respond {
            frames: frames.clone(),
            response_id: turn.message.response_id.clone().unwrap(),
            output_items: response_items(&turn.message),
        };
        match turn.fault {
            Fault::None => replies.push(respond),
            // The delta misses; the resend gets the response.
            Fault::Evict => replies.extend([Reply::Evict, respond]),
            Fault::ConnectionLimit => replies.extend([
                Reply::Error {
                    code: CONNECTION_LIMIT_REACHED.into(),
                },
                respond,
            ]),
            Fault::DropBeforeOutput => {
                replies.extend([Reply::DropAfter { frames, after: 0 }, respond])
            }
            Fault::DropMidStream => {
                // Everything but the terminal frame, so output started
                // whenever the message has any content.
                let after = frames.len() - 1;
                replies.extend([Reply::DropAfter { frames, after }, respond])
            }
            Fault::StallBeforeOutput => replies
                .extend([Reply::StallAfter { frames, after: 0 }, respond]),
            Fault::StallMidStream => {
                let after = frames.len() - 1;
                replies.extend([Reply::StallAfter { frames, after }, respond])
            }
        }
    }

    let seed = tc.draw(gs::integers::<u64>());
    let fake = FakeOpenAi::new(replies);
    let mut sim = turmoil::Builder::new()
        .rng_seed(seed)
        .simulation_duration(std::time::Duration::from_secs(120))
        .build();
    fake.install(&mut sim, "api");

    let settings = brief_settings();
    let outcome: Rc<RefCell<Option<Outcome>>> = Rc::default();
    {
        let turns = turns.clone();
        let outcome = outcome.clone();
        sim.client("client", async move {
            let transport = Transport::start(SimConnector::api(), limits());
            let lane = transport.open_lane(Affinity::default()).await.unwrap();
            let mut transcript = vec![user("start")];
            let mut inputs = Vec::new();
            let mut got = Vec::new();
            for (i, turn) in turns.iter().enumerate() {
                inputs.push(transcript.clone());
                if turn.fault.interrupted() {
                    // The caller chooses to regenerate only after seeing a failure.
                    let full = body(&settings, to_input(&transcript));
                    let mut response = lane.request(
                        full,
                        turn.message.model.clone(),
                        turn.message.timestamp,
                    );
                    let mut events = Vec::new();
                    while let Some(event) = response.next().await {
                        events.push(event);
                    }
                    let starts = events
                        .iter()
                        .filter(|e| matches!(e, AssistantEvent::Start { .. }))
                        .count();
                    assert_eq!(starts, 1, "turn {i}: {events:?}");
                    assert!(
                        matches!(
                            events.last(),
                            Some(AssistantEvent::Error {
                                class: heiko_ai::retry::Class::Fatal,
                                ..
                            })
                        ),
                        "turn {i}: an ambiguous send must fail: {events:?}"
                    );
                    let mut accumulator = Accumulator::new();
                    for event in events {
                        accumulator
                            .push(event)
                            .expect("events follow the grammar");
                    }
                    assert_eq!(
                        accumulator.finish().unwrap().stop_reason,
                        StopReason::Error
                    );
                }
                let full = body(&settings, to_input(&transcript));
                let mut response = lane.request(
                    full,
                    turn.message.model.clone(),
                    turn.message.timestamp,
                );
                let mut accumulator = Accumulator::new();
                let mut starts = 0;
                while let Some(event) = response.next().await {
                    if matches!(event, AssistantEvent::Start { .. }) {
                        starts += 1;
                    }
                    assert!(
                        !matches!(event, AssistantEvent::Error { .. }),
                        "turn {i}: a recovery surfaced as {event:?}"
                    );
                    accumulator.push(event).expect("events follow the grammar");
                }
                assert_eq!(starts, 1, "turn {i}");
                let message =
                    accumulator.finish().expect("the response finished");
                transcript.push(Message::Assistant(message.clone()));
                transcript.extend(results_for(&message));
                transcript.push(user(&format!("next {i}")));
                got.push(message);
            }
            let stats = transport.stats().await.unwrap();
            *outcome.borrow_mut() = Some((inputs, got, stats));
            Ok(())
        });
    }
    sim.run().unwrap();

    let (inputs, got, stats) =
        outcome.borrow_mut().take().expect("the client finished");
    // Every turn gives back its message.
    for (turn, message) in turns.iter().zip(&got) {
        let mut expected = turn.message.clone();
        expected.usage.cost = message.usage.cost.clone();
        assert_eq!(message, &expected);
    }
    // Every accepted request rebuilds the full input of its turn.
    let received = fake.received();
    let accepted: Vec<_> = received
        .iter()
        .filter_map(|r| r.rebuilt_input.clone())
        .collect();
    let expected_inputs: Vec<Vec<Value>> =
        inputs.iter().map(|t| to_input(t)).collect();
    // Each accepted request belongs to a turn, in order, and every turn
    // has one.
    let turn_of: Vec<usize> = accepted
        .iter()
        .map(|rebuilt| {
            expected_inputs
                .iter()
                .position(|e| e == rebuilt)
                .unwrap_or_else(|| {
                    panic!(
                        "the server rebuilt an input no turn had: {rebuilt:?}"
                    )
                })
        })
        .collect();
    // The server can rebuild both a rejected age-limit request and its
    // retry. An evicted delta lacks its baseline and is not in this list.
    let expected = turns
        .iter()
        .enumerate()
        .flat_map(|(i, turn)| {
            let twice = turn.fault.interrupted()
                || turn.fault == Fault::ConnectionLimit;
            std::iter::repeat_n(i, 1 + usize::from(twice))
        })
        .collect::<Vec<_>>();
    assert_eq!(
        turn_of, expected,
        "unexpected generation or missing request"
    );
    // Counters agree with the server's view.
    let deltas = received
        .iter()
        .filter(|r| r.body.get("previous_response_id").is_some())
        .count() as u64;
    assert_eq!(stats.lanes.delta_requests, deltas);
    assert_eq!(
        stats.lanes.full_requests + stats.lanes.delta_requests,
        received.len() as u64
    );
    let misses = received
        .iter()
        .filter(|r| r.rebuilt_input.is_none())
        .count() as u64;
    assert_eq!(stats.lanes.previous_response_not_found, misses);
    assert!(
        received
            .iter()
            .all(|r| r.body.get("store") == Some(&json!(false)))
    );
    assert!(received.iter().all(|r| r.body.get("stream_id").is_none()));
    let _ = PREVIOUS_RESPONSE_NOT_FOUND;
}

/// With no faults, every turn after the first is a delta on one
/// connection.
#[hegel::test(test_cases = 20)]
fn clean_run_is_all_deltas(tc: TestCase) {
    let turn_count = tc.draw(gs::integers::<usize>().min_value(2).max_value(5));
    let mut messages = Vec::new();
    let mut replies = Vec::new();
    for i in 0..turn_count {
        let (message, reply) = respond(&tc, &format!("resp_{i}"));
        replies.push(reply);
        messages.push(message);
    }
    let (fake, stats) = run_transport(
        replies,
        Limits::default(),
        move |transport| async move {
            let lane = transport.open_lane(Affinity::default()).await.unwrap();
            let settings = model_settings("gpt-5.5");
            let mut transcript = vec![user("start")];
            for message in &messages {
                let response = lane.request(
                    body(&settings, to_input(&transcript)),
                    message.model.clone(),
                    0,
                );
                let message = collect(response).await;
                transcript.push(Message::Assistant(message.clone()));
                transcript.extend(results_for(&message));
                transcript.push(user("next"));
            }
            transport.stats().await.unwrap()
        },
    );
    assert_eq!(stats.connections_opened, 1);
    assert_eq!(stats.lanes.full_requests, 1);
    assert_eq!(stats.lanes.delta_requests, turn_count as u64 - 1);
    assert_eq!(fake.connections(), 1);
}

/// A response for `id`, with its frames and output items.
fn respond(tc: &TestCase, id: &str) -> (AssistantMessage, Reply) {
    let mut message = tc.draw(openai::wire_assistant_message());
    message.stop_reason = completed_stop_reason(&message);
    message.error_message = None;
    message.response_id = Some(id.into());
    let reply = reply_for(tc, &message);
    (message, reply)
}

async fn drain(
    mut response: heiko_ai::ws::io::driver::Response,
) -> Vec<AssistantEvent> {
    let mut events = Vec::new();
    while let Some(event) = response.next().await {
        events.push(event);
    }
    events
}

async fn collect(
    mut response: heiko_ai::ws::io::driver::Response,
) -> AssistantMessage {
    let mut accumulator = Accumulator::new();
    while let Some(event) = response.next().await {
        accumulator.push(event).unwrap();
    }
    accumulator.finish().unwrap()
}

/// Dropping an unfinished response cancels its request, so the lane can
/// take the next one; dropping a finished response later does not
/// cancel the request that followed it.
#[hegel::test(test_cases = 10)]
fn dropping_responses(tc: TestCase) {
    let (_, cut) = respond(&tc, "resp_1");
    let Reply::Respond { frames, .. } = cut else {
        unreachable!()
    };
    let (second, second_reply) = respond(&tc, "resp_2");
    let (third, third_reply) = respond(&tc, "resp_3");
    let labels = [
        (second.model.clone(), second.timestamp),
        (third.model.clone(), third.timestamp),
    ];
    let (_, got) = run_transport(
        vec![
            // The client drops this response after its first event; the
            // server still streams the rest, as a real one would.
            Reply::Respond {
                response_id: "resp_1".into(),
                output_items: vec![],
                frames,
            },
            second_reply,
            third_reply,
        ],
        Limits::default(),
        move |transport| async move {
            let lane = transport.open_lane(Affinity::default()).await.unwrap();
            let settings = model_settings("gpt-5.5");
            let input = to_input(&[user("hi")]);
            let mut first = lane.request(
                body(&settings, input.clone()),
                "gpt-5.5".into(),
                0,
            );
            assert!(matches!(
                first.next().await,
                Some(AssistantEvent::Start { .. })
            ));
            drop(first);
            // Without the cancel, the lane would refuse this request.
            let second_response = lane.request(
                body(&settings, input.clone()),
                labels[0].0.clone(),
                labels[0].1,
            );
            let finished = collect(second_response).await;
            // A finished response dropped after the next request started
            // must not cancel it.
            let mut kept = lane.request(
                body(&settings, input.clone()),
                labels[1].0.clone(),
                labels[1].1,
            );
            let first_event = kept.next().await;
            assert!(matches!(first_event, Some(AssistantEvent::Start { .. })));
            let mut accumulator = Accumulator::new();
            accumulator.push(first_event.unwrap()).unwrap();
            while let Some(event) = kept.next().await {
                accumulator.push(event).unwrap();
            }
            vec![finished, accumulator.finish().unwrap()]
        },
    );
    for (have, want) in got.iter().zip([&second, &third]) {
        let mut want = want.clone();
        want.usage.cost = have.usage.cost.clone();
        assert_eq!(have, &want);
    }
}

/// A response the driver finished, whose `Done` the caller never read,
/// cancels nothing when it is dropped after the next request started:
/// the cancel names the request, not the lane.
#[hegel::test(test_cases = 5)]
fn dropping_an_unread_finished_response_keeps_the_next(tc: TestCase) {
    let (_, first_reply) = respond(&tc, "resp_1");
    let (second, second_reply) = respond(&tc, "resp_2");
    let label = (second.model.clone(), second.timestamp);
    let (_, mut have) = run_transport(
        vec![first_reply, second_reply],
        Limits::default(),
        move |transport| async move {
            let lane = transport.open_lane(Affinity::default()).await.unwrap();
            let settings = model_settings("gpt-5.5");
            let input = to_input(&[user("hi")]);
            let first = lane.request(
                body(&settings, input.clone()),
                "gpt-5.5".into(),
                0,
            );
            // The whole response arrives and the driver ends the request; the
            // caller reads none of it.
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            let second_response =
                lane.request(body(&settings, input), label.0, label.1);
            drop(first);
            collect(second_response).await
        },
    );
    have.usage.cost = second.usage.cost.clone();
    assert_eq!(have, second);
}

/// A request the server rejects outright fails with one `Start` and one
/// `Error`, even though no response frame ever arrived.
#[test]
fn server_error_fails_with_start_and_error() {
    let (_, events) = run_transport(
        vec![Reply::Error {
            code: "server_error".into(),
        }],
        Limits::default(),
        |transport| async move {
            let lane = transport.open_lane(Affinity::default()).await.unwrap();
            let settings = model_settings("gpt-5.5");
            let response = lane.request(
                body(&settings, to_input(&[user("hi")])),
                "gpt-5.5".into(),
                7,
            );
            drain(response).await
        },
    );
    assert!(
        matches!(&events[..], [AssistantEvent::Start { timestamp: 7, .. }, AssistantEvent::Error { message, .. }] if message.contains("server_error")),
        "{events:?}"
    );
}

/// A cancelled response whose connection drops before its terminal frame
/// leaves nothing to skip: the lane's next request, on a new connection,
/// gets its response.
#[hegel::test(test_cases = 10)]
fn lost_connection_ends_the_skip(tc: TestCase) {
    let (_, cut) = respond(&tc, "resp_1");
    let Reply::Respond { frames, .. } = cut else {
        unreachable!()
    };
    let (next, next_reply) = respond(&tc, "resp_2");
    let label = (next.model.clone(), next.timestamp);
    let (fake, have) = run_transport(
        vec![
            // Streams all but the terminal frame, then drops the socket.
            Reply::DropAfter {
                after: frames.len() - 1,
                frames,
            },
            next_reply,
        ],
        Limits::default(),
        move |transport| async move {
            let lane = transport.open_lane(Affinity::default()).await.unwrap();
            let settings = model_settings("gpt-5.5");
            let input = to_input(&[user("hi")]);
            let mut first = lane.request(
                body(&settings, input.clone()),
                "gpt-5.5".into(),
                0,
            );
            assert!(matches!(
                first.next().await,
                Some(AssistantEvent::Start { .. })
            ));
            drop(first);
            // Let the drop and the lost connection play out.
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            let second = lane.request(body(&settings, input), label.0, label.1);
            collect(second).await
        },
    );
    assert_eq!(fake.connections(), 2);
    let mut want = next.clone();
    want.usage.cost = have.usage.cost.clone();
    assert_eq!(have, want);
}

/// Many runs at once: a drawn number of lanes each send one request,
/// and the server answers each after a drawn delay, so responses
/// overlap. Each run gets a connection of its own, the server sees no
/// broken limit, and every request completes without an error.
#[hegel::test(test_cases = 15)]
fn concurrent_runs_get_a_connection_each(tc: TestCase) {
    let lanes = tc.draw(gs::integers::<usize>().min_value(1).max_value(12));
    let mut replies = Vec::new();
    for i in 0..lanes {
        let (_, reply) = respond(&tc, &format!("resp_{i}"));
        let delay = tc.draw(gs::integers::<u64>().max_value(500));
        replies.push(Reply::Delay(
            std::time::Duration::from_millis(delay),
            Box::new(reply),
        ));
    }
    let (fake, stats) = run_transport(
        replies,
        Limits::default(),
        move |transport| async move {
            let mut handles = Vec::new();
            for _ in 0..lanes {
                handles.push(
                    transport.open_lane(Affinity::default()).await.unwrap(),
                );
            }
            let settings = model_settings("gpt-5.5");
            let requests = handles.iter().map(|lane| {
                drain(lane.request(
                    body(&settings, to_input(&[user("hi")])),
                    "gpt-5.5".into(),
                    0,
                ))
            });
            for events in futures_util::future::join_all(requests).await {
                assert!(
                    matches!(events.last(), Some(AssistantEvent::Done { .. })),
                    "{events:?}"
                );
            }
            transport.stats().await.unwrap()
        },
    );
    assert_eq!(fake.violations(), Vec::<String>::new());
    assert_eq!(stats.connections_opened as usize, lanes);
    assert_eq!(fake.connections() as usize, lanes);
    // No request names a lane, and each went on a connection of its own.
    let received = fake.received();
    assert_eq!(received.len(), lanes);
    assert!(received.iter().all(|r| r.body.get("stream_id").is_none()));
    let mut connections: Vec<_> =
        received.iter().map(|r| r.connection).collect();
    connections.sort_unstable();
    connections.dedup();
    assert_eq!(connections.len(), lanes);
}

/// Runs one after another reuse one connection: each run's lane closes
/// before the next opens, and the next takes the connection it left.
#[hegel::test(test_cases = 5)]
fn runs_one_after_another_reuse_a_connection(tc: TestCase) {
    let runs = tc.draw(gs::integers::<usize>().min_value(2).max_value(6));
    let mut replies = Vec::new();
    for i in 0..runs {
        replies.push(respond(&tc, &format!("resp_{i}")).1);
    }
    let (fake, stats) = run_transport(
        replies,
        Limits::default(),
        move |transport| async move {
            let settings = model_settings("gpt-5.5");
            for _ in 0..runs {
                let lane =
                    transport.open_lane(Affinity::default()).await.unwrap();
                let mut response = lane.request(
                    body(&settings, to_input(&[user("hi")])),
                    "gpt-5.5".into(),
                    0,
                );
                let mut last = None;
                while let Some(event) = response.next().await {
                    assert!(
                        !matches!(event, AssistantEvent::Error { .. }),
                        "{event:?}"
                    );
                    last = Some(event);
                }
                assert!(matches!(last, Some(AssistantEvent::Done { .. })));
                drop(lane);
            }
            transport.stats().await.unwrap()
        },
    );
    assert_eq!(stats.connections_opened, 1);
    assert_eq!(stats.connections_reused as usize, runs - 1);
    assert_eq!(fake.connections(), 1);
}

/// A run cancelled mid-response would leave its tail streaming on the
/// connection, ahead of anything sent there next: the connection closes,
/// and the next run gets its own response on another, without waiting
/// for the tail.
#[hegel::test(test_cases = 10)]
fn a_cancelled_tail_closes_its_connection(tc: TestCase) {
    // The cut response streams on, slowly: anything sent after it on its
    // connection would wait for good.
    let (_, cut) = respond(&tc, "resp_1");
    let Reply::Respond { frames, .. } = cut else {
        unreachable!("respond streams a response")
    };
    let cut = Reply::StallAfter { frames, after: 1 };
    let (next, next_reply) = respond(&tc, "resp_2");
    let label = (next.model.clone(), next.timestamp);
    let (fake, have) = run_transport(
        vec![cut, next_reply],
        Limits::default(),
        move |transport| async move {
            let settings = model_settings("gpt-5.5");
            let input = to_input(&[user("hi")]);
            let first = transport.open_lane(Affinity::default()).await.unwrap();
            let mut response = first.request(
                body(&settings, input.clone()),
                "gpt-5.5".into(),
                0,
            );
            assert!(matches!(
                response.next().await,
                Some(AssistantEvent::Start { .. })
            ));
            drop(response);
            drop(first);
            let second =
                transport.open_lane(Affinity::default()).await.unwrap();
            let response =
                second.request(body(&settings, input), label.0, label.1);
            collect(response).await
        },
    );
    assert_eq!(fake.connections(), 2);
    // Not Lite: nothing to interrupt.
    assert!(fake.interrupts().is_empty());
    let mut want = next.clone();
    want.usage.cost = have.usage.cost.clone();
    assert_eq!(have, want);
}

/// Cuts a Lite response on gpt-6.1-sol short once it started, then asks
/// the same lane for `next_reply`'s response: what it got, the response
/// it should have got, and the fake.
fn cut_lite_then_ask(
    tc: &TestCase,
    accept: Option<bool>,
) -> (AssistantMessage, AssistantMessage, FakeOpenAi) {
    let (_, cut) = respond(tc, "resp_1");
    let Reply::Respond { frames, .. } = cut else {
        unreachable!("respond streams a response")
    };
    let cut = match accept {
        Some(accept) => Reply::Interruptible {
            frames,
            after: 1,
            response_id: "resp_1".into(),
            accept,
        },
        None => Reply::StallAfter { frames, after: 1 },
    };
    let (next, next_reply) = respond(tc, "resp_2");
    let label = (next.model.clone(), next.timestamp);
    let (fake, have) = run_transport(
        vec![cut, next_reply],
        Limits::default(),
        move |transport| async move {
            let settings = model_settings("gpt-6.1-sol");
            let wire = heiko_ai::responses::request::Wire {
                lite: true,
                ..Default::default()
            };
            let input = to_input(&[user("hi")]);
            let lane = transport.open_lane(Affinity::default()).await.unwrap();
            let mut response = lane.request(
                heiko_ai::responses::request::body_on(
                    &settings,
                    &wire,
                    input.clone(),
                ),
                "gpt-6.1-sol".into(),
                0,
            );
            assert!(matches!(
                response.next().await,
                Some(AssistantEvent::Start { .. })
            ));
            drop(response);
            let response = lane.request(
                heiko_ai::responses::request::body_on(&settings, &wire, input),
                label.0,
                label.1,
            );
            collect(response).await
        },
    );
    assert_eq!(fake.received().len(), 2, "each creation sent exactly once");
    assert!(fake.violations().is_empty(), "{:?}", fake.violations());
    (have, next, fake)
}

/// A Lite response cut short is stopped on the server
/// (`response.interrupt`, Codex's instant interrupt): the lane keeps its
/// connection, and the next request there gets its answer.
#[hegel::test(test_cases = 10)]
fn a_cut_lite_response_is_interrupted_on_its_connection(tc: TestCase) {
    let (have, next, fake) = cut_lite_then_ask(&tc, Some(true));
    assert_eq!(fake.connections(), 1);
    assert_eq!(fake.interrupts(), [(1, "resp_1".to_owned())]);
    assert!(fake.violations().is_empty(), "{:?}", fake.violations());
    let mut want = next;
    want.usage.cost = have.usage.cost.clone();
    assert_eq!(have, want);
}

/// A model that cannot stop a Lite response (gpt-5.6) refuses the
/// interrupt: the connection goes, and the request waiting behind the
/// tail is answered on another.
#[hegel::test(test_cases = 10)]
fn a_refused_interrupt_moves_to_another_connection(tc: TestCase) {
    let (have, next, fake) = cut_lite_then_ask(&tc, Some(false));
    assert_eq!(fake.connections(), 2);
    assert_eq!(fake.interrupts().len(), 1);
    let mut want = next;
    want.usage.cost = have.usage.cost.clone();
    assert_eq!(have, want);
}

/// An unanswered interrupt cannot block this lane indefinitely.
#[hegel::test(test_cases = 5)]
fn a_missing_interrupt_tail_moves_the_unsent_request(tc: TestCase) {
    let (have, mut want, fake) = cut_lite_then_ask(&tc, None);
    assert_eq!(fake.connections(), 2);
    want.usage.cost = have.usage.cost.clone();
    assert_eq!(have, want);
}

/// How the server spoils one response's frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, hegel::PrettyPrintable)]
enum Spoil {
    None,
    /// An item's `output_item.done` never comes, but the response
    /// completes.
    LeaveOpen,
    /// An item's `output_item.done` names another type than its
    /// `added` did.
    Retype,
}

/// `frames` spoiled as `spoil` says, at the item `at`, the last.
fn spoiled(mut frames: Vec<Value>, spoil: Spoil, at: usize) -> Vec<Value> {
    let done = frames.iter().position(|frame| {
        frame["type"] == "response.output_item.done"
            && frame["output_index"] == json!(at)
    });
    match (spoil, done) {
        (Spoil::LeaveOpen, Some(done)) => {
            frames.remove(done);
        }
        (Spoil::Retype, Some(done)) => {
            let item = &mut frames[done]["item"];
            item["type"] = if item["type"] == "message" {
                json!("reasoning")
            } else {
                json!("message")
            };
        }
        _ => {}
    }
    frames
}

/// Every request on a lane is answered, whatever frames the server sends
/// before: a response that completes with an item left open, or closed
/// as another type, ends with an `Error` (never a `Done` the stream does
/// not hold up), and the lane is free for the next request.
#[hegel::test(test_cases = 40)]
fn a_spoiled_response_frees_its_lane(tc: TestCase) {
    let turns = tc.draw(gs::integers::<usize>().min_value(2).max_value(4));
    let mut replies = Vec::new();
    let mut wants = Vec::new();
    for turn in 0..turns {
        let id = format!("resp_{turn}");
        let (message, reply) = respond(&tc, &id);
        let Reply::Respond {
            frames,
            response_id,
            output_items,
        } = reply
        else {
            unreachable!("respond streams a response")
        };
        let spoil = if message.content.is_empty() {
            Spoil::None
        } else {
            tc.draw(gs::sampled_from(vec![
                Spoil::None,
                Spoil::LeaveOpen,
                Spoil::Retype,
            ]))
        };
        // The last item, so the response completes while it is open.
        let at = message.content.len().saturating_sub(1);
        replies.push(Reply::Respond {
            frames: spoiled(frames, spoil, at),
            response_id,
            output_items,
        });
        wants.push((message, spoil));
    }
    let labels: Vec<_> = wants
        .iter()
        .map(|(message, _)| (message.model.clone(), message.timestamp))
        .collect();
    let (_, got) =
        run_transport(replies, limits(), move |transport| async move {
            let lane = transport.open_lane(Affinity::default()).await.unwrap();
            let settings = model_settings("gpt-5.5");
            let input = to_input(&[user("hi")]);
            let mut out = Vec::new();
            for (model, timestamp) in labels {
                let response = lane.request(
                    body(&settings, input.clone()),
                    model,
                    timestamp,
                );
                out.push(drain(response).await);
            }
            out
        });
    assert_eq!(got.len(), wants.len());
    for (events, (want, spoil)) in got.iter().zip(&wants) {
        // A lane that refused the request ends it at once.
        assert!(
            matches!(events.first(), Some(AssistantEvent::Start { .. })),
            "{events:?}"
        );
        // The caller's own accumulator takes every stream.
        let mut accumulator = Accumulator::new();
        for event in events {
            accumulator.push(event.clone()).unwrap();
        }
        let have = accumulator.finish().unwrap();
        match spoil {
            Spoil::None => {
                let mut want = want.clone();
                want.usage.cost = have.usage.cost.clone();
                assert_eq!(&have, &want);
            }
            Spoil::LeaveOpen | Spoil::Retype => {
                assert!(
                    matches!(events.last(), Some(AssistantEvent::Error { .. })),
                    "{events:?}"
                );
            }
        }
    }
}

/// The frames of a one-message response `id` saying `text`, closed as
/// `closed` (`None`: never closed).
fn one_message(id: &str, text: &str, closed: Option<&str>) -> Vec<Value> {
    let mut frames = vec![
        json!({"type": "response.created", "response": {"id": id}}),
        json!({
            "type": "response.output_item.added",
            "output_index": 0,
            "item": {"type": "message", "id": "msg_1", "role": "assistant",
                     "status": "in_progress", "content": []},
        }),
        json!({"type": "response.output_text.delta", "output_index": 0,
               "content_index": 0, "delta": text}),
    ];
    if let Some(kind) = closed {
        frames.push(json!({
            "type": "response.output_item.done",
            "output_index": 0,
            "item": {"type": kind, "id": "msg_1", "role": "assistant",
                     "status": "completed",
                     "content": [{"type": "output_text", "text": text}]},
        }));
    }
    frames.push(json!({
        "type": "response.completed",
        "response": {"id": id, "status": "completed"},
    }));
    frames
}

/// Two requests on one lane: the first answered with `first`, the second
/// with a clean message. The events each got.
fn spoiled_then_clean(first: Vec<Value>) -> [Vec<AssistantEvent>; 2] {
    let (_, got) = run_transport(
        vec![
            Reply::Respond {
                frames: first,
                response_id: "resp_1".into(),
                output_items: vec![],
            },
            Reply::Respond {
                frames: one_message("resp_2", "fine", Some("message")),
                response_id: "resp_2".into(),
                output_items: vec![],
            },
        ],
        limits(),
        |transport| async move {
            let lane = transport.open_lane(Affinity::default()).await.unwrap();
            let settings = model_settings("gpt-5.5");
            let mut out = Vec::new();
            for _ in 0..2 {
                let response = lane.request(
                    body(&settings, to_input(&[user("hi")])),
                    "gpt-5.5".into(),
                    0,
                );
                out.push(drain(response).await);
            }
            out
        },
    );
    [got[0].clone(), got[1].clone()]
}

/// Checks a spoiled response ended in an `Error` its caller's stream
/// takes, and the clean one after it on the lane was answered.
fn assert_spoiled_then_answered([spoiled, clean]: [Vec<AssistantEvent>; 2]) {
    assert!(
        matches!(spoiled.last(), Some(AssistantEvent::Error { .. })),
        "{spoiled:?}"
    );
    let mut accumulator = Accumulator::new();
    for event in spoiled {
        accumulator.push(event).unwrap();
    }
    let mut accumulator = Accumulator::new();
    for event in clean {
        accumulator.push(event).unwrap();
    }
    let answer = accumulator.finish().unwrap();
    assert_eq!(answer.stop_reason, StopReason::Stop);
    assert!(
        matches!(&answer.content[..], [AssistantBlock::Text(t)] if t.text == "fine"),
        "{answer:?}"
    );
}

/// The server completes a response whose message it never closed.
#[test]
fn a_response_completed_with_its_item_open_fails_and_frees_the_lane() {
    assert_spoiled_then_answered(spoiled_then_clean(one_message(
        "resp_1", "cut", None,
    )));
}

/// The server closes a message as reasoning, then completes.
#[test]
fn a_response_whose_item_closes_as_another_type_fails_and_frees_the_lane() {
    assert_spoiled_then_answered(spoiled_then_clean(one_message(
        "resp_1",
        "cut",
        Some("reasoning"),
    )));
}

#[test]
fn an_upgrade_limit_and_a_delayed_retry_spend_one_budget() {
    use heiko_ai::retry::{
        AttemptBudget,
        AttemptReason,
        Delivery,
        RetryPolicy,
    };
    for limit in 1..=3 {
        let (fake, (history, delay)) = run_transport(
            vec![
                Reply::Error {
                    code: CONNECTION_LIMIT_REACHED.into(),
                },
                Reply::Error {
                    code: "server_error".into(),
                },
            ],
            Limits::default(),
            move |transport| async move {
                let lane =
                    transport.open_lane(Affinity::default()).await.unwrap();
                let budget = AttemptBudget::new(RetryPolicy {
                    max_attempts: limit,
                    ..RetryPolicy::default()
                });
                let events = drain(lane.request_with(
                    body(&model_settings("gpt-5.5"), to_input(&[user("hi")])),
                    "gpt-5.5".into(),
                    7,
                    &budget,
                ))
                .await;
                let [
                    AssistantEvent::Start { .. },
                    AssistantEvent::Error { class, .. },
                ] = events.as_slice()
                else {
                    panic!("one start and one error expected, got {events:?}")
                };
                let delay = budget.retry(*class, 0.5);
                (budget.history(), delay)
            },
        );
        assert_eq!(fake.received().len(), limit.min(2) as usize);
        assert_eq!(history.len(), limit as usize);
        assert_eq!(history[0].delivery, Delivery::Rejected);
        assert_eq!(history[0].code.as_deref(), Some(CONNECTION_LIMIT_REACHED));
        assert_eq!(delay.is_some(), limit == 3);
        if limit >= 2 {
            assert_eq!(history[1].reason, AttemptReason::Reconnect);
            assert_eq!(history[1].code.as_deref(), Some("server_error"));
        }
        if limit == 3 {
            assert_eq!(history[2].reason, AttemptReason::Backoff);
        }
    }
}

fn short_reply(id: &str, text: &str) -> Reply {
    Reply::Respond {
        frames: one_message(id, text, Some("message")),
        response_id: id.into(),
        output_items: vec![],
    }
}

fn ask(
    lane: &heiko_ai::ws::io::driver::LaneHandle,
) -> heiko_ai::ws::io::driver::Response {
    lane.request(
        body(&brief_settings(), to_input(&[user("hi")])),
        "gpt-5.5".into(),
        0,
    )
}

#[test]
fn an_unread_response_has_a_terminal_slot_and_does_not_block_another_lane() {
    use std::time::Duration;

    use heiko_ai::ws::io::driver::QueueLimits;

    for queues in [
        QueueLimits {
            events_per_response: 4,
            ..QueueLimits::default()
        },
        QueueLimits {
            bytes_per_response: 256,
            ..QueueLimits::default()
        },
        QueueLimits {
            total_queued_bytes: 256,
            ..QueueLimits::default()
        },
        QueueLimits {
            max_turn_bytes: 1024,
            ..QueueLimits::default()
        },
    ] {
        let mut frames =
            one_message("slow", &"x".repeat(2048), Some("message"));
        // Too many events even when the byte cap permits them.
        for _ in 0..8 {
            frames.insert(3, frames[2].clone());
        }
        let fake = FakeOpenAi::new(vec![
            Reply::Respond {
                frames,
                response_id: "slow".into(),
                output_items: vec![],
            },
            short_reply("fast", "ok"),
            short_reply("next", "next"),
        ]);
        let (fake, ()) = crate::common::simulate_openai_result(
            fake,
            move || async move {
                let transport = Transport::start_with_limits(
                    SimConnector::api(),
                    limits(),
                    Default::default(),
                    queues,
                );
                let a = transport.open_lane(Affinity::default()).await.unwrap();
                let b = transport.open_lane(Affinity::default()).await.unwrap();
                let unread = ask(&a);
                tokio::time::sleep(Duration::from_millis(500)).await;
                let fast = tokio::time::timeout(
                    Duration::from_secs(1),
                    collect(ask(&b)),
                )
                .await
                .unwrap();
                assert_eq!(fast.text(), "ok", "{queues:?} {fast:?}");
                let events = drain(unread).await;
                assert!(matches!(
                    events.first(),
                    Some(AssistantEvent::Start { .. })
                ));
                assert!(
                    matches!(events.last(), Some(AssistantEvent::Error {class:heiko_ai::retry::Class::Fatal,message,..}) if message.contains("limit")),
                    "{events:?}"
                );
                assert_eq!(
                    events
                        .iter()
                        .filter(|e| matches!(
                            e,
                            AssistantEvent::Error { .. }
                                | AssistantEvent::Done { .. }
                        ))
                        .count(),
                    1
                );
                let mut trace = Accumulator::new();
                for event in events {
                    trace.push(event).unwrap();
                }
                assert_eq!(
                    trace.finish().unwrap().stop_reason,
                    StopReason::Error
                );
                assert_eq!(collect(ask(&a)).await.text(), "next");
            },
        );
        assert_eq!(fake.received().len(), 3);
        assert!(fake.violations().is_empty(), "{:?}", fake.violations());
    }
}

#[test]
fn lane_admission_times_out_and_cancellation_does_not_leak_a_permit() {
    use std::time::Duration;

    use heiko_ai::ws::io::driver::{QueueLimits, Stopped};
    let queues = QueueLimits {
        max_lanes: 1,
        max_waiting: 1,
        admission_timeout: Duration::from_millis(100),
        ..QueueLimits::default()
    };
    let (fake, ()) = crate::common::simulate_openai_result(
        FakeOpenAi::new(vec![short_reply("only", "ok")]),
        move || async move {
            let transport = Transport::start_with_limits(
                SimConnector::api(),
                limits(),
                Default::default(),
                queues,
            );
            let lane = transport.open_lane(Affinity::default()).await.unwrap();
            let mut waiter = Box::pin(transport.open_lane(Affinity::default()));
            assert!(
                futures_util::FutureExt::now_or_never(waiter.as_mut())
                    .is_none()
            );
            let denied = transport.reserve_lane(Affinity::default());
            assert_eq!(
                futures_util::FutureExt::now_or_never(denied)
                    .unwrap()
                    .unwrap_err(),
                Stopped::AdmissionFull
            );
            assert!(
                tokio::time::timeout(Duration::from_millis(25), waiter)
                    .await
                    .is_err()
            );
            assert_eq!(
                transport.open_lane(Affinity::default()).await.unwrap_err(),
                Stopped::AdmissionTimeout
            );
            assert_eq!(transport.stats().await.unwrap().connections_opened, 1);
            drop(lane);
            // Cancel after admission was submitted, before reading the reply.
            let mut open = Box::pin(transport.open_lane(Affinity::default()));
            assert!(
                futures_util::FutureExt::now_or_never(open.as_mut()).is_none()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
            drop(open);
            let next = transport.open_lane(Affinity::default()).await.unwrap();
            assert_eq!(collect(ask(&next)).await.text(), "ok");
        },
    );
    assert_eq!(fake.received().len(), 1);
}

#[test]
fn a_busy_lane_never_gives_bare_eof_or_sends_a_second_request() {
    let (fake, ()) = run_transport(
        vec![Reply::Delay(
            std::time::Duration::from_millis(50),
            Box::new(short_reply("resp_1", "first")),
        )],
        limits(),
        |transport| async move {
            let lane = transport.open_lane(Affinity::default()).await.unwrap();
            let first = ask(&lane);
            let second = drain(ask(&lane)).await;
            assert!(
                matches!(&second[..], [AssistantEvent::Start{..},AssistantEvent::Error{message,..}] if message.contains("already"))
            );
            assert_eq!(collect(first).await.text(), "first");
        },
    );
    assert_eq!(fake.received().len(), 1);
}

#[test]
fn heartbeat_frames_do_not_reset_the_progress_clock() {
    use std::time::Duration;

    use futures_util::{SinkExt as _, StreamExt as _};
    use tokio_tungstenite::tungstenite::Message as Frame;
    let mut simulation = turmoil::Builder::new().build();
    simulation.host("server", || async {
        let listener = turmoil::net::TcpListener::bind(("0.0.0.0", 80)).await?;
        let (stream, _) = listener.accept().await?;
        let mut socket = tokio_tungstenite::accept_async(stream).await?;
        assert!(matches!(socket.next().await, Some(Ok(Frame::Text(_)))));
        for _ in 0..20 {
            if socket
                .send(Frame::text(r#"{"type":"heartbeat"}"#))
                .await
                .is_err()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Ok(())
    });
    simulation.client("client", async {
        let transport =
            Transport::start(SimConnector::new("server", 80), limits());
        let lane = transport.open_lane(Affinity::default()).await.unwrap();
        let start = tokio::time::Instant::now();
        let events = drain(ask(&lane)).await;
        assert!(matches!(
            &events[..],
            [
                AssistantEvent::Start { .. },
                AssistantEvent::Error {
                    class: heiko_ai::retry::Class::Fatal,
                    ..
                }
            ]
        ));
        assert!(
            start.elapsed() >= Duration::from_secs(2)
                && start.elapsed() <= Duration::from_secs(4)
        );
        Ok(())
    });
    simulation.run().unwrap();
}

/// Deadline scenarios need the specified exchanges to be in flight
/// before their timers fire. Keep randomized network delays in the
/// separate transport properties.
fn timed_transport(
    latency_ms: u64,
    replies: Vec<Reply>,
    run: impl AsyncFnOnce(Transport) + 'static,
) -> FakeOpenAi {
    let latency = std::time::Duration::from_millis(latency_ms);
    let mut sim = turmoil::Builder::new()
        .min_message_latency(latency)
        .max_message_latency(latency)
        .build();
    let fake = FakeOpenAi::new(replies);
    fake.install(&mut sim, "api");
    sim.client("client", async move {
        run(Transport::start(SimConnector::api(), limits())).await;
        Ok(())
    });
    sim.run().unwrap();
    fake
}

fn deadline_request(
    lane: &heiko_ai::ws::io::driver::LaneHandle,
    budget: &heiko_ai::retry::AttemptBudget,
) -> heiko_ai::ws::io::driver::Response {
    lane.request_with(
        body(&brief_settings(), to_input(&[user("hi")])),
        "gpt-5.5".into(),
        0,
        budget,
    )
}

fn assert_socket_deadline(events: &[AssistantEvent]) {
    assert!(
        matches!(events,[
        AssistantEvent::Start {..},
        AssistantEvent::Error {class:heiko_ai::retry::Class::Fatal, message,..}
    ] if message.contains("deadline")),
        "{events:?}"
    );
}

#[test]
fn an_expired_socket_request_never_opens_or_sends() {
    use heiko_ai::retry::{AttemptBudget, Delivery};
    let (fake, ()) = run_transport(
        vec![short_reply("only", "ok")],
        limits(),
        |transport| async move {
            let lane =
                transport.reserve_lane(Affinity::default()).await.unwrap();
            let budget = AttemptBudget::default()
                .with_deadline(tokio::time::Instant::now());
            let events = drain(deadline_request(&lane, &budget)).await;
            assert_socket_deadline(&events);
            assert_eq!(budget.history()[0].delivery, Delivery::Rejected);
            assert_eq!(transport.stats().await.unwrap().connections_opened, 0);
            assert_eq!(collect(ask(&lane)).await.text(), "ok");
        },
    );
    assert_eq!(fake.received().len(), 1);
}

#[test]
fn the_driver_expires_an_unread_turn_and_releases_its_lane() {
    use std::time::Duration;

    use heiko_ai::retry::{AttemptBudget, Class, Delivery};
    use tokio::time::{Instant, sleep};

    for after in [0, 1] {
        let mut frames = one_message("r", "late", Some("message"));
        frames[0]["response"]["usage"] = json!({"total_tokens":13});
        let stall = Reply::StallAfter { frames, after };
        let fake = timed_transport(
            5,
            vec![stall, short_reply("next", "ok")],
            async move |transport| {
                let lane =
                    transport.open_lane(Affinity::default()).await.unwrap();
                let budget = AttemptBudget::default()
                    .with_deadline(Instant::now() + Duration::from_millis(400));
                let unread = deadline_request(&lane, &budget);
                sleep(Duration::from_millis(600)).await;
                assert_eq!(collect(ask(&lane)).await.text(), "ok");
                let events = drain(unread).await;
                assert_socket_deadline(&events);
                let AssistantEvent::Error { usage, .. } = &events[1] else {
                    unreachable!()
                };
                assert_eq!(usage.total_tokens, if after == 0 { 0 } else { 13 });
                assert_eq!(
                    budget.history()[0].delivery,
                    if after == 0 {
                        Delivery::Ambiguous
                    } else {
                        Delivery::Accepted
                    }
                );
                assert_eq!(budget.retry(Class::Retryable, 0.), None);
            },
        );
        assert_eq!(fake.received().len(), 2);
        assert_eq!(fake.connections(), 2);
        assert!(fake.violations().is_empty(), "{:?}", fake.violations());
    }
}

#[test]
fn held_behind_a_lite_interrupt_a_turn_can_expire_without_a_send() {
    use std::time::Duration;

    use heiko_ai::retry::{AttemptBudget, Delivery};
    use tokio::time::Instant;
    let frames = one_message("old", "late", Some("message"));
    let (fake, ()) = run_transport(
        vec![
            Reply::StallAfter { frames, after: 1 },
            short_reply("next", "ok"),
        ],
        Limits::default(),
        |transport| async move {
            let lane = transport.open_lane(Affinity::default()).await.unwrap();
            let settings = model_settings("gpt-6.1-sol");
            let wire = heiko_ai::responses::request::Wire {
                lite: true,
                ..Default::default()
            };
            let interrupted = AttemptBudget::default();
            let mut old = lane.request_with(
                heiko_ai::responses::request::body_on(
                    &settings,
                    &wire,
                    to_input(&[user("first")]),
                ),
                settings.model.clone(),
                0,
                &interrupted,
            );
            assert!(matches!(
                old.next().await,
                Some(AssistantEvent::Start {
                    response_id: Some(_),
                    ..
                })
            ));
            // Start well between one-second maintenance ticks. The
            // interrupt grace must be measured from cancellation itself.
            tokio::time::sleep(Duration::from_millis(250)).await;
            let cut = Instant::now();
            drop(old);
            // Wait for the driver to hold the next request, then cancel
            // it while the first interrupt is still waiting on the peer.
            let queued = AttemptBudget::default();
            let abandoned = deadline_request(&lane, &queued);
            transport.stats().await.unwrap();
            assert_eq!(queued.history()[0].delivery, Delivery::Preparing);
            tokio::time::sleep(Duration::from_millis(50)).await;
            drop(abandoned);
            tokio::time::timeout(
                Duration::from_millis(50),
                queued.wait_for_idle(),
            )
            .await
            .unwrap();
            let record = &queued.history()[0];
            assert!(record.cancelled, "{record:?}");
            assert_eq!(record.delivery, Delivery::Rejected);
            assert!(record.queued_for >= Duration::from_millis(50));
            let start = Instant::now();
            let budget = AttemptBudget::default()
                .with_deadline(start + Duration::from_millis(200));
            assert_socket_deadline(
                &drain(deadline_request(&lane, &budget)).await,
            );
            assert!(start.elapsed() < Duration::from_millis(300));
            assert_eq!(budget.history()[0].delivery, Delivery::Rejected);
            assert!(
                budget.history()[0].queued_for >= Duration::from_millis(200)
            );
            assert!(
                futures_util::FutureExt::now_or_never(
                    interrupted.wait_for_idle()
                )
                .is_none()
            );
            let (elapsed, next) =
                tokio::time::timeout(Duration::from_secs(7), async {
                    tokio::join!(
                        async {
                            tokio::join!(
                                interrupted.wait_for_idle(),
                                interrupted.wait_for_idle()
                            );
                            cut.elapsed()
                        },
                        collect(ask(&lane))
                    )
                })
                .await
                .unwrap();
            assert_eq!(next.text(), "ok");
            assert!(
                (Duration::from_secs(5)..Duration::from_millis(5050))
                    .contains(&elapsed),
                "{elapsed:?}"
            );
            assert!(interrupted.history()[0].cancelled);
            assert!(
                futures_util::FutureExt::now_or_never(
                    interrupted.wait_for_idle()
                )
                .is_some()
            );
        },
    );
    assert_eq!(fake.received().len(), 2);
    assert!(fake.violations().is_empty(), "{:?}", fake.violations());
}

#[test]
fn stale_deadlines_cannot_cut_a_successor_or_hide_a_siblings_timeout() {
    use std::time::Duration;

    use heiko_ai::retry::{AttemptBudget, Delivery};
    use tokio::time::Instant;

    for latency in [0, 5, 12] {
        let fake = timed_transport(
            latency,
            vec![
                short_reply("first", "ok"),
                Reply::StallAfter {
                    frames: one_message("second", "lost", Some("message")),
                    after: 1,
                },
                Reply::StallAfter {
                    frames: one_message("third", "other", Some("message")),
                    after: 1,
                },
                short_reply("last", "ok"),
            ],
            async move |transport| {
                let a = transport.open_lane(Affinity::default()).await.unwrap();
                let start = Instant::now();
                let at = |ms| {
                    AttemptBudget::default()
                        .with_deadline(start + Duration::from_millis(ms))
                };
                let first = collect(deadline_request(&a, &at(200))).await;
                assert_eq!(first.stop_reason, StopReason::Stop, "{first:?}");
                assert_eq!(first.text(), "ok");
                assert_eq!(first.response_id.as_deref(), Some("first"));

                let mut later = deadline_request(&a, &at(800));
                assert!(matches!(
                    later.next().await,
                    Some(AssistantEvent::Start {response_id: Some(id), ..}) if id == "second"
                ));
                let b = transport.open_lane(Affinity::default()).await.unwrap();
                let sibling = at(450);
                let mut other = deadline_request(&b, &sibling);
                let ack = other.next().await.unwrap();
                assert!(matches!(&ack,
                    AssistantEvent::Start {response_id: Some(id), ..} if id == "third"
                ));
                // Both turns must be live before the first timer wakes up.
                assert!(start.elapsed() < Duration::from_millis(200));
                let mut events = vec![ack];
                events.extend(drain(other).await);
                assert_socket_deadline(&events);
                assert_eq!(sibling.history()[0].delivery, Delivery::Accepted);
                assert!(
                    (Duration::from_millis(450)..Duration::from_millis(465))
                        .contains(&start.elapsed())
                );
                assert!(
                    matches!(later.next().await,Some(AssistantEvent::Error{message,..}) if message.contains("deadline"))
                );
                assert!(
                    (Duration::from_millis(800)..Duration::from_millis(815))
                        .contains(&start.elapsed())
                );
                assert_eq!(later.next().await, None);
                let last = collect(ask(&a)).await;
                assert_eq!(last.stop_reason, StopReason::Stop, "{last:?}");
                assert_eq!(last.text(), "ok");
                assert_eq!(last.response_id.as_deref(), Some("last"));
            },
        );
        assert_eq!(fake.received().len(), 4);
        assert!(fake.violations().is_empty(), "{:?}", fake.violations());
    }
}

#[test]
fn a_socket_attempt_cannot_be_spent_by_another_lane_or_after_completion() {
    use std::time::Duration;

    use heiko_ai::retry::{AttemptBudget, Delivery};
    let (fake, ()) = run_transport(
        vec![
            Reply::Delay(
                Duration::from_millis(200),
                Box::new(short_reply("first", "ok")),
            ),
            short_reply("extra", "unexpected"),
        ],
        limits(),
        |transport| async move {
            let a = transport.open_lane(Affinity::default()).await.unwrap();
            let b = transport.reserve_lane(Affinity::default()).await.unwrap();
            let budget = AttemptBudget::default();
            let first = deadline_request(&a, &budget);
            let duplicate = collect(deadline_request(&b, &budget)).await;
            assert_eq!(duplicate.stop_reason, StopReason::Error);
            assert!(duplicate.error_message.unwrap().contains("budget"));
            assert_eq!(collect(first).await.text(), "ok");
            let history = budget.history();
            assert_eq!(history.len(), 1);
            let record = &history[0];
            assert_eq!(record.delivery, Delivery::Completed);
            assert!(!record.cancelled);
            let accepted = record.accepted_after.unwrap();
            let first = record.first_output_after.unwrap();
            assert!(accepted >= Duration::from_millis(200));
            assert!(accepted <= first && first <= record.elapsed.unwrap());
            let bytes: usize = one_message("first", "ok", Some("message"))
                .into_iter()
                .map(|v| v.to_string().len())
                .sum();
            assert_eq!(record.response_bytes, bytes);
            assert_eq!(
                collect(deadline_request(&a, &budget)).await.stop_reason,
                StopReason::Error
            );
            assert_eq!(budget.history(), history);
        },
    );
    assert_eq!(fake.received().len(), 1);
}

#[test]
fn abandoning_acknowledged_work_preserves_its_attempt_evidence() {
    use heiko_ai::retry::{AttemptBudget, Class, Delivery};
    let frames = one_message("first", "hi", Some("message"));
    let (fake, ()) = run_transport(
        vec![Reply::StallAfter { frames, after: 1 }],
        limits(),
        |transport| async move {
            let a = transport.open_lane(Affinity::default()).await.unwrap();
            let budget = AttemptBudget::default();
            let mut first = deadline_request(&a, &budget);
            assert!(matches!(
                first.next().await,
                Some(AssistantEvent::Start { .. })
            ));
            drop(first);
            tokio::time::timeout(
                std::time::Duration::from_secs(1),
                budget.wait_for_idle(),
            )
            .await
            .unwrap();
            let record = &budget.history()[0];
            assert!(record.cancelled);
            assert_eq!(record.delivery, Delivery::Accepted);
            assert!(
                record.accepted_after.is_some() && record.elapsed.is_some()
            );
            assert!(record.first_output_after.is_none());
            assert_eq!(budget.retry(Class::Retryable, 0.0), None);
        },
    );
    assert_eq!(fake.received().len(), 1);
}

#[test]
fn socket_recoveries_share_the_client_quota_with_delayed_retries() {
    use heiko_ai::{
        retry::{AttemptBudget, Class, RetryRate},
        ws::io::driver::QueueLimits,
    };
    let fake = FakeOpenAi::new(vec![
        Reply::Error {
            code: CONNECTION_LIMIT_REACHED.into(),
        },
        Reply::Error {
            code: "server_error".into(),
        },
        Reply::Error {
            code: CONNECTION_LIMIT_REACHED.into(),
        },
        short_reply("fresh", "ok"),
    ]);
    let (fake, ()) = crate::common::simulate_openai_result(fake, || async {
        let transport = Transport::start_with_limits(
            SimConnector::api(),
            limits(),
            Default::default(),
            QueueLimits {
                retry_rate: Some(RetryRate {
                    burst: 1,
                    per_second: 0,
                }),
                ..Default::default()
            },
        );
        let lane = transport.reserve_lane(Affinity::default()).await.unwrap();
        let budget = AttemptBudget::default();
        let events = drain(deadline_request(&lane, &budget)).await;
        assert!(matches!(
            events.last(),
            Some(AssistantEvent::Error {
                class: Class::Retryable,
                ..
            })
        ));
        assert_eq!(budget.number(), 2);
        assert_eq!(budget.retry(Class::Retryable, 0.), None);
        assert!(budget.history()[1].retry_limited);

        let next = transport
            .clone()
            .reserve_lane(Default::default())
            .await
            .unwrap();
        let second = AttemptBudget::default();
        let events = drain(deadline_request(&next, &second)).await;
        assert!(matches!(events.last(), Some(AssistantEvent::Error { .. })));
        assert_eq!(second.number(), 1);
        assert!(second.history()[0].retry_limited);
        assert_eq!(
            second.history()[0].code.as_deref(),
            Some(CONNECTION_LIMIT_REACHED)
        );

        // Fresh work on the same client must remain possible.
        assert_eq!(collect(ask(&next)).await.text(), "ok");
    });
    assert_eq!(fake.received().len(), 4);
}

#[test]
fn a_named_lane_error_cannot_retry_or_poison_the_default_lane() {
    use heiko_ai::retry::{AttemptBudget, Class, Delivery};
    let other = Reply::Respond {
        frames: vec![json!({"type":"error","stream_id":"other",
            "error":{"code":CONNECTION_LIMIT_REACHED}})],
        response_id: "foreign".to_owned(),
        output_items: vec![],
    };
    let (fake, ()) = run_transport(
        vec![other, short_reply("own", "ok")],
        limits(),
        |transport| async move {
            let lane = transport.open_lane(Affinity::default()).await.unwrap();
            let budget = AttemptBudget::default();
            let events = drain(deadline_request(&lane, &budget)).await;
            assert!(
                matches!(
                    events.last(),
                    Some(AssistantEvent::Error {
                        class: Class::Fatal,
                        ..
                    })
                ),
                "{events:?}"
            );
            assert_eq!(budget.number(), 1);
            assert_eq!(budget.history()[0].delivery, Delivery::Ambiguous);
            assert_eq!(budget.retry(Class::Retryable, 0.), None);
            assert_eq!(collect(ask(&lane)).await.text(), "ok");
        },
    );
    assert_eq!(fake.received().len(), 2);
    assert_eq!(fake.connections(), 2);
    assert!(fake.violations().is_empty());
}
