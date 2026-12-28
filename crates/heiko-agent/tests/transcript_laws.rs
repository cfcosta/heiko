//! Every outbound request and stored transcript pairs tool calls with
//! their results. Histories remain private across fresh
//! sessions, resumes, compaction and cancellation.

use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use futures_util::StreamExt;
use hegel::generators as gs;
use heiko_agent::{
    agent::Agent,
    error::{PluginError, ToolError},
    event::RunEvent,
    plugin::{ContextView, PluginCtx, PluginRun, Rewrite, Trigger},
    tool::ToolOutput,
};
use heiko_ai::message::{AssistantBlock, Message, UserContent, UserMessage};
use heiko_store::Slot;
use heiko_testing::{block_on, block_on_io, scripted::ScriptedModel};
use serde_json::json;

use crate::common::{FnTool, RunPlugin, memory_store, stored};

fn simple_tool(name: &'static str, fail: bool) -> FnTool {
    FnTool::sync(
        name,
        json!({
            "type": "object",
            "properties": { "n": { "type": "integer" } },
            "additionalProperties": true
        }),
        move |args, _| {
            if fail {
                Err(ToolError::other("boom"))
            } else {
                Ok(ToolOutput::text(args.to_string()))
            }
        },
    )
}

/// Checks provider wire invariants on an outbound request's transcript.
fn assert_wire_valid(messages: &[Message]) {
    assert!(!messages.is_empty(), "outbound request has empty messages");
    assert!(
        matches!(messages[0], Message::User(_)),
        "transcript must start with a User message, got {:?}",
        messages[0].role()
    );

    let mut i = 0;
    while i < messages.len() {
        match &messages[i] {
            Message::User(_) => {
                i += 1;
            }
            Message::Assistant(assistant) => {
                let expected: BTreeSet<&str> = assistant
                    .content
                    .iter()
                    .filter_map(|block| match block {
                        AssistantBlock::ToolCall(call) => {
                            Some(call.id.as_str())
                        }
                        _ => None,
                    })
                    .collect();
                i += 1;
                if expected.is_empty() {
                    continue;
                }
                let mut seen: BTreeSet<&str> = BTreeSet::new();
                while i < messages.len()
                    && let Message::ToolResult(res) = &messages[i]
                {
                    assert!(
                        expected.contains(res.tool_call_id.as_str()),
                        "orphaned tool result {:?} not in preceding calls {:?}",
                        res.tool_call_id,
                        expected
                    );
                    assert!(
                        seen.insert(res.tool_call_id.as_str()),
                        "duplicate tool result for call {:?}",
                        res.tool_call_id
                    );
                    i += 1;
                }
                assert_eq!(
                    seen, expected,
                    "missing tool results: expected {expected:?}, got {seen:?}"
                );
            }
            Message::ToolResult(res) => {
                panic!(
                    "stray tool result {:?} without preceding assistant tool call",
                    res.tool_call_id
                );
            }
        }
    }
}

#[test]
fn every_outbound_request_has_valid_tool_call_pairing() {
    hegel::hegel(|tc| {
        let mut llm = ScriptedModel::new();

        let phases = tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
        for _ in 0..phases {
            let tool_turns =
                tc.draw(gs::integers::<usize>().min_value(0).max_value(2));
            for _ in 0..tool_turns {
                let n_calls =
                    tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
                let mut fails = Vec::with_capacity(n_calls);
                for _ in 0..n_calls {
                    fails.push(tc.draw(gs::booleans()));
                }
                llm = llm.turn(move |mut t| {
                    t = t.text("working");
                    for fail in fails {
                        let tool = if fail { "fail_tool" } else { "ok_tool" };
                        t = t.tool_call(tool, json!({ "n": 1 }));
                    }
                    t
                });
            }
            llm = llm.turn(|t| t.text("done"));
        }

        block_on(async {
            let store = memory_store().await;
            let agent = Agent::new(llm.clone())
                .tool(simple_tool("ok_tool", false))
                .tool(simple_tool("fail_tool", true));

            let mut active = agent.run("start", &store).await.unwrap().run;
            for p in 1..phases {
                if tc.draw(gs::booleans()) {
                    active = agent
                        .run(&format!("new-{p}"), &store)
                        .await
                        .unwrap()
                        .run;
                } else {
                    agent
                        .resume(&active)
                        .run(&format!("resume-{p}"), &store)
                        .await
                        .unwrap();
                }
            }

            let requests = llm.requests();
            assert!(!requests.is_empty());
            for req in &requests {
                assert_wire_valid(&req.transcript);
            }
        });
    });
}

#[test]
fn independent_sessions_keep_their_own_transcripts() {
    hegel::hegel(|tc| {
        let initial_tool_turns =
            tc.draw(gs::integers::<usize>().min_value(0).max_value(2));
        let session_count =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(3));

        let mut llm = ScriptedModel::new();
        let mut seq: usize = 0;

        // Parent turns.
        for _ in 0..initial_tool_turns {
            seq += 1;
            llm = llm.turn(move |t| {
                t.text("initial step")
                    .tool_call("echo", json!({ "n": seq }))
            });
        }
        llm = llm.turn(|t| t.text("initial done"));

        // Session turns (each session runs 0..=2 tool turns + final answer + optional resume).
        let mut session_resumes = Vec::with_capacity(session_count);
        for f in 0..session_count {
            let turns =
                tc.draw(gs::integers::<usize>().min_value(0).max_value(2));
            for _ in 0..turns {
                seq += 1;
                llm = llm.turn(move |t| {
                    t.text("session step")
                        .tool_call("echo", json!({ "n": seq }))
                });
            }
            llm = llm.turn(move |t| t.text(format!("session {f} done")));

            let resume = tc.draw(gs::booleans());
            session_resumes.push(resume);
            if resume {
                llm = llm.turn(move |t| t.text(format!("session {f} resumed")));
            }
        }

        block_on(async {
            let store = memory_store().await;
            let agent =
                Agent::new(llm.clone()).tool(simple_tool("echo", false));

            let initial = agent.run("initial prompt", &store).await.unwrap();
            let initial_entries_before =
                store.transcript(&initial.run.0).await.unwrap();
            let initial_msgs_before = stored(&store, &initial.run.0).await;
            assert!(!initial_msgs_before.is_empty());

            let mut other_ids = Vec::with_capacity(session_count);
            for (f, resume) in session_resumes.into_iter().enumerate() {
                let other = agent
                    .run(&format!("session prompt {f}"), &store)
                    .await
                    .unwrap();
                if resume {
                    agent
                        .resume(&other.run)
                        .run(&format!("resume session {f}"), &store)
                        .await
                        .unwrap();
                }
                other_ids.push(other.run);
            }

            // Initial transcript must be completely unchanged.
            let initial_entries_after =
                store.transcript(&initial.run.0).await.unwrap();
            assert_eq!(initial_entries_before, initial_entries_after);

            for (n, id) in other_ids.iter().enumerate() {
                let messages = stored(&store, &id.0).await;
                assert_wire_valid(&messages);
                let first = |messages: &[Message]| match &messages[0] {
                    Message::User(user) => match &user.content {
                        UserContent::Text(text) => text.clone(),
                        _ => panic!("expected a plain prompt"),
                    },
                    _ => {
                        panic!("a session must start with its own user message")
                    }
                };
                assert_eq!(first(&messages), format!("session prompt {n}"));
                assert!(!messages.contains(&initial_msgs_before[0]));
            }
        });
    });
}

/// Invariant 1: Mid-flight `steer()` and `cancel()` at any drawn point
/// (during streaming text, mid-tool-batch, or between turns) always leave
/// both every outbound request and the persisted SQLite transcript — as
/// well as a subsequent `resume()` — strictly provider-wire-valid, and
/// never drop an accepted `RunEvent::Steered` message.
#[test]
fn steer_and_cancel_mid_flight_preserve_wire_validity() {
    hegel::hegel(|tc| {
        let tool_turns =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(2));
        let calls_per_turn =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
        let send_steer = tc.draw(gs::booleans());
        let send_cancel = tc.draw(gs::booleans());
        let steer_delay_ms =
            tc.draw(gs::integers::<u64>().min_value(0).max_value(60));
        let cancel_delay_ms =
            tc.draw(gs::integers::<u64>().min_value(0).max_value(80));

        let mut llm = ScriptedModel::new();
        for turn in 0..tool_turns {
            llm = llm.turn(move |mut t| {
                t = t
                    .text(format!("thinking turn {turn}"))
                    .delay(Duration::from_millis(20));
                for c in 0..calls_per_turn {
                    t = t.tool_call("work", json!({ "turn": turn, "c": c }));
                }
                t
            });
        }
        // Extra turns for steered follow-up and post-run resume.
        llm = llm
            .turn(|t| t.text("after turn").delay(Duration::from_millis(20)))
            .turn(|t| t.text("after steer").delay(Duration::from_millis(10)))
            .turn(|t| t.text("resumed ok"));

        block_on(async {
            let store = memory_store().await;
            let agent = Agent::new(llm.clone()).tool(FnTool::new(
                "work",
                json!({"type": "object"}),
                |args, _| async move {
                    tokio::time::sleep(Duration::from_millis(15)).await;
                    Ok(ToolOutput::text(args.to_string()))
                },
            ));

            let mut run = agent.start("initial prompt", &store);
            let id = run.id();
            let control = run.control();

            let steer_task = send_steer.then(|| {
                let control = control.clone();
                tokio::spawn(async move {
                    if steer_delay_ms > 0 {
                        tokio::time::sleep(Duration::from_millis(
                            steer_delay_ms,
                        ))
                        .await;
                    }
                    control.steer("mid-flight steer note");
                })
            });

            let cancel_task = send_cancel.then(|| {
                let control = control.clone();
                tokio::spawn(async move {
                    if cancel_delay_ms > 0 {
                        tokio::time::sleep(Duration::from_millis(
                            cancel_delay_ms,
                        ))
                        .await;
                    }
                    control.cancel();
                })
            });

            let mut steered_texts = Vec::new();
            {
                let mut events = run.events();
                while let Some(ev) = events.next().await {
                    if let RunEvent::Steered { text, .. } = ev {
                        steered_texts.push(text);
                    }
                }
            }
            let _outcome = run.outcome().await;
            if let Some(t) = steer_task {
                let _ = t.await;
            }
            if let Some(t) = cancel_task {
                let _ = t.await;
            }

            // Every outbound request from the initial run must be wire-valid.
            for req in llm.requests() {
                assert_wire_valid(&req.transcript);
            }

            // Persisted transcript in SQLite must be wire-valid.
            let persisted = stored(&store, &id.0).await;
            assert_wire_valid(&persisted);

            // Any accepted steer must be present in the persisted transcript.
            for note in &steered_texts {
                let found = persisted.iter().any(|m| match m {
                    Message::User(u) => match &u.content {
                        UserContent::Text(t) => t.contains(note.as_str()),
                        _ => false,
                    },
                    _ => false,
                });
                assert!(
                    found,
                    "accepted steer {note:?} missing from persisted transcript"
                );
            }

            // Resuming the run after mid-flight steer/cancel must also stay
            // wire-valid end-to-end.
            let resume_llm =
                ScriptedModel::new().turn(|t| t.text("resumed ok"));
            let resume_agent = Agent::new(resume_llm.clone());
            let resumed = resume_agent
                .resume(&id)
                .run("follow up after stop", &store)
                .await
                .unwrap();
            for req in resume_llm.requests() {
                assert_wire_valid(&req.transcript);
            }
            let after_resume = stored(&store, &resumed.run.0).await;
            assert_wire_valid(&after_resume);
        });
    });
}

/// Controllable plugin that writes one `Entry::Plugin` record per turn
/// and, when armed, compacts the transcript via `Rewrite` while keeping
/// the transcript wire-valid.
#[derive(Clone)]
struct RecordingCompactor {
    rewrite_armed: Arc<AtomicBool>,
    seq: Arc<AtomicUsize>,
    tag: &'static str,
}

#[async_trait]
impl PluginRun for RecordingCompactor {
    async fn rewrite_context(
        &mut self,
        view: &ContextView<'_>,
        ctx: &PluginCtx,
    ) -> Result<Option<Rewrite>, PluginError> {
        if view.trigger != Trigger::TurnEnd {
            return Ok(None);
        }
        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        ctx.record(&json!({ "tag": self.tag, "n": n }))
            .await
            .map_err(PluginError::other)?;
        if !self.rewrite_armed.swap(false, Ordering::SeqCst)
            || view.transcript.len() < 2
        {
            return Ok(None);
        }

        let summary = Message::User(UserMessage {
            content: UserContent::Text(format!("summary-{}", self.tag)),
            timestamp: ctx.now(),
        });

        let tail = heiko_agent::context::Exchanges::parse(view.transcript)
            .unwrap()
            .last();
        let slots = std::iter::once(Slot::insert(summary))
            .chain(tail.map(Slot::Keep))
            .collect();
        Ok(Some(Rewrite {
            slots,
            details: json!({ "tag": self.tag }),
            drops_conversation: true,
        }))
    }
}

/// Plugin records, retention and context rewrites in one session must
/// remain independent of operations on another.
#[test]
fn context_rewrites_preserve_isolation_and_records() {
    hegel::hegel(|tc| {
        let compact_a_before = tc.draw(gs::booleans());
        let compact_b = tc.draw(gs::booleans());
        let compact_c = tc.draw(gs::booleans());
        let compact_a_after = tc.draw(gs::booleans());

        block_on_io(async {
            let store = memory_store().await;
            let seq = Arc::new(AtomicUsize::new(0));

            let make_agent =
                |tag: &'static str, compact: bool, turns: usize| {
                    let mut llm = ScriptedModel::new();
                    for i in 0..turns {
                        llm = llm.turn(move |t| {
                            t.tool_call("echo", json!({ "tag": tag, "i": i }))
                        });
                    }
                    llm = llm.turn(move |t| t.text(format!("{tag} done")));
                    let plugin = RecordingCompactor {
                        rewrite_armed: Arc::new(AtomicBool::new(compact)),
                        seq: seq.clone(),
                        tag,
                    };
                    (
                        Agent::new(llm.clone())
                            .tool(simple_tool("echo", false))
                            .plugin(RunPlugin::new("rec-compactor", plugin)),
                        llm,
                    )
                };

            let (agent_a, llm_a) = make_agent("A", compact_a_before, 1);
            let run_a = agent_a.run("prompt A", &store).await.unwrap();
            for req in llm_a.requests() {
                assert_wire_valid(&req.transcript);
            }
            let records_a_before =
                store.records(&run_a.run.0, "rec-compactor").await.unwrap();
            assert!(!records_a_before.is_empty());

            let (agent_b, llm_b) = make_agent("B", compact_b, 1);
            let run_b = agent_b.run("prompt B", &store).await.unwrap();
            for req in llm_b.requests() {
                assert_wire_valid(&req.transcript);
            }
            let b_transcript_before =
                store.transcript(&run_b.run.0).await.unwrap();
            let b_timeline_before = store.timeline(&run_b.run.0).await.unwrap();
            let b_records_before =
                store.records(&run_b.run.0, "rec-compactor").await.unwrap();

            let (agent_c, llm_c) = make_agent("C", compact_c, 1);
            let run_c = agent_c.run("prompt C", &store).await.unwrap();
            for req in llm_c.requests() {
                assert_wire_valid(&req.transcript);
            }
            let c_transcript_before =
                store.transcript(&run_c.run.0).await.unwrap();
            let c_timeline_before = store.timeline(&run_c.run.0).await.unwrap();
            let c_records_before =
                store.records(&run_c.run.0, "rec-compactor").await.unwrap();

            // Now resume (and optionally compact) A *after* B and C exist.
            let (agent_a2, llm_a2) = make_agent("A2", compact_a_after, 1);
            agent_a2
                .resume(&run_a.run)
                .run("prompt A2", &store)
                .await
                .unwrap();
            for req in llm_a2.requests() {
                assert_wire_valid(&req.transcript);
            }

            // B and C must be completely untouched by A's later turns
            // and compaction.
            assert_eq!(
                store.transcript(&run_b.run.0).await.unwrap(),
                b_transcript_before
            );
            assert_eq!(
                store.timeline(&run_b.run.0).await.unwrap(),
                b_timeline_before
            );
            assert_eq!(
                store.records(&run_b.run.0, "rec-compactor").await.unwrap(),
                b_records_before
            );
            assert_eq!(
                store.transcript(&run_c.run.0).await.unwrap(),
                c_transcript_before
            );
            assert_eq!(
                store.timeline(&run_c.run.0).await.unwrap(),
                c_timeline_before
            );
            assert_eq!(
                store.records(&run_c.run.0, "rec-compactor").await.unwrap(),
                c_records_before
            );

            for (records, tag) in
                [(&b_records_before, "B"), (&c_records_before, "C")]
            {
                assert!(!records.is_empty());
                for record in records {
                    let record: serde_json::Value =
                        serde_json::from_str(record).unwrap();
                    assert_eq!(record["tag"], tag);
                }
            }
            let records =
                store.records(&run_a.run.0, "rec-compactor").await.unwrap();
            assert!(records.starts_with(&records_a_before));
            assert!(
                records[records_a_before.len()..]
                    .iter()
                    .any(|r| r.contains("\"A2\""))
            );

            // Every run's stored transcript is wire-valid and retention
            // entries remain readable.
            for id in [&run_a.run.0, &run_b.run.0, &run_c.run.0] {
                assert_wire_valid(&stored(&store, id).await);
                assert!(!store.retention_entries(id).await.unwrap().is_empty());
            }
        });
    });
}

/// Provider IDs can repeat on resume. A kept result retains the identity
/// of its original assistant, even if the same tool was called again.
#[test]
fn rewrites_keep_reused_ids_with_their_original_calls() {
    use heiko_agent::{
        agent::Compacted,
        runner::{
            RunResult,
            driver::{IdleRun, Loop, LoopRun, Step},
        },
        symbolic_io::{RECORD_PLUGIN, SymbolicIoConfig},
    };
    use heiko_store::{Store, StoreError};

    use crate::common::{drain_run, echo_text_tool, tool_result_text};

    struct Compare(Store, String);

    #[async_trait]
    impl Loop for Compare {
        async fn run<'run>(
            &self,
            run: LoopRun<'run>,
        ) -> Result<RunResult<'run>, StoreError> {
            let session = run.begin().await?;
            let replay = self.0.transcript(&self.1).await?;
            assert_eq!(session.transcript().latest(), replay.latest());
            assert_eq!(session.transcript(), &replay);
            let Step::Finished(result) = session.advance().await? else {
                panic!("expected the recap to finish the session");
            };
            Ok(result)
        }

        async fn compact_idle(
            &self,
            run: IdleRun,
        ) -> Result<Option<Compacted>, StoreError> {
            run.compact_idle().await
        }
    }

    #[derive(Clone)]
    struct Select(usize);
    #[async_trait]
    impl PluginRun for Select {
        async fn rewrite_context(
            &mut self,
            view: &ContextView<'_>,
            _ctx: &PluginCtx,
        ) -> Result<Option<Rewrite>, PluginError> {
            assert_eq!(view.trigger, Trigger::Start);
            let mut pairs = view.transcript.exchanges().flat_map(|e| e.calls());
            let (a, b) = (pairs.next().unwrap(), pairs.next().unwrap());
            assert_eq!(a.call().id, b.call().id);
            assert_eq!(a.call().arguments["text"], "A");
            assert_eq!(b.call().arguments["text"], "B");
            // Retain the first call, one result and the latest prompt.
            Ok(Some(Rewrite {
                slots: [0, 1, self.0, 8].into_iter().map(Slot::Keep).collect(),
                drops_conversation: true,
                details: json!({}),
            }))
        }
    }

    block_on(async {
        for result in [2, 6] {
            let store = memory_store().await;
            let echo = |text: &str| {
                Agent::new(
                    ScriptedModel::new()
                        .turn(|t| t.tool_call("echo", json!({"text":text})))
                        .turn(|t| t.text("done")),
                )
                .tool(echo_text_tool())
            };
            let id = echo("A").run("do A", &store).await.unwrap().run;
            // The fresh provider starts numbering its calls from zero.
            echo("B").resume(&id).run("do B", &store).await.unwrap();
            let model = ScriptedModel::new().turn(|t| t.text("recap"));
            let dir = tempfile::tempdir().unwrap();
            let artifacts =
                heiko_artifacts::Bytes::new(dir.path(), Default::default())
                    .unwrap();
            let (events, _) = drain_run(
                Agent::new(model.clone())
                    .with_loop(Arc::new(Compare(
                        store.clone(),
                        id.0.to_string(),
                    )))
                    .symbolic_io(SymbolicIoConfig::new(artifacts))
                    .plugin(RunPlugin::new("select", Select(result)))
                    .resume(&id)
                    .start("recap", &store),
            )
            .await;
            let requests = model.requests();
            let sent = &requests[0].transcript;
            let history = store.transcript(&id.0).await.unwrap();
            assert_eq!(&history[..sent.len()], sent);
            assert_eq!(tool_result_text(&sent[2]), "A");
            assert_eq!(
                events
                    .iter()
                    .any(|e| matches!(e, RunEvent::ContextRewritten { .. })),
                result == 2
            );
            let rejected = events.iter().any(|event| {
                matches!(event, RunEvent::PluginError { message, .. }
                    if message.contains("different tool exchanges"))
            });
            assert_eq!(rejected, result == 6);
            let grants = store.records(&id.0, RECORD_PLUGIN).await.unwrap();
            assert_eq!(grants.len(), usize::from(result == 2));
            assert_eq!(sent.len(), if result == 2 { 4 } else { 9 });
        }
    });
}

#[test]
fn ambiguous_calls_are_rejected_before_any_tool_runs() {
    use heiko_ai::message::{AssistantMessage, StopReason, ToolCall, Usage};

    use crate::common::drain_run;

    block_on(async {
        for duplicate in [false, true] {
            let store = memory_store().await;
            let executed = Arc::new(AtomicUsize::new(0));
            let counter = executed.clone();
            let tool =
                FnTool::sync("write", json!({"type":"object"}), move |_, _| {
                    counter.fetch_add(1, Ordering::SeqCst);
                    Ok(ToolOutput::text("written"))
                });
            let model = ScriptedModel::new()
                .turn_with(move |_| {
                    let call = |id: &str| {
                        AssistantBlock::ToolCall(ToolCall {
                            id: id.to_owned(),
                            name: "write".into(),
                            arguments: Default::default(),
                            arguments_error: None,
                        })
                    };
                    AssistantMessage {
                        content: vec![
                            call("a"),
                            call(if duplicate { "a" } else { "b" }),
                        ],
                        model: "test".into(),
                        response_id: None,
                        usage: Usage::default(),
                        stop_reason: StopReason::ToolUse,
                        error_message: None,
                        timestamp: 0,
                    }
                })
                .turn(|t| t.text("done"));
            let (events, outcome) =
                drain_run(Agent::new(model).tool(tool).start("run", &store))
                    .await;
            let expected = if duplicate { 0 } else { 2 };
            assert_eq!(executed.load(Ordering::SeqCst), expected);
            assert_eq!(
                events
                    .iter()
                    .filter(|e| matches!(e, RunEvent::ToolStart { .. }))
                    .count(),
                expected
            );
            let history = store.transcript(&outcome.run.0).await.unwrap();
            let exchange = history.exchanges().nth(1).unwrap();
            assert_eq!(exchange.calls().count(), expected);
            if duplicate {
                assert!(
                    matches!(&outcome.stop, heiko_agent::event::StopReason::Error(reason) if reason.contains("duplicate tool call")),
                    "{:?}",
                    outcome.stop
                );
                assert_eq!(
                    exchange.kind(),
                    heiko_store::ExchangeKind::Interrupted
                );
            } else {
                assert_eq!(outcome.text, "done");
            }
        }
    });
}
