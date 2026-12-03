//! Agent transcript wire-validity and fork isolation laws (Law #4):
//!
//! 1. **Wire-validity of every outbound LLM request:** across arbitrary
//!    sequences of multi-turn tool calls (succeeding & failing, 1..=3 calls
//!    per turn), resumes, and forks, every outbound `Request` sent to the
//!    model starts with a `User` message, pairs every `ToolCall` with its
//!    exact `ToolResult` immediately after, and never emits orphaned or
//!    duplicate tool results.
//! 2. **Fork isolation:** forking 1..=3 child runs from a parent checkpoint
//!    and running arbitrary turns, tool calls, and resumes on the forks
//!    never mutates the parent's persisted transcript in SQLite, while each
//!    fork's transcript preserves the exact parent prefix before diverging.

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
    plugin::{
        ContextView,
        Plugin,
        PluginCtx,
        PluginRun,
        Rewrite,
        RunPlan,
        Trigger,
    },
    tool::{AgentTool, ToolCtx, ToolOutput},
};
use heiko_ai::message::{AssistantBlock, Message, UserContent, UserMessage};
use heiko_testing::{block_on, block_on_io, scripted::ScriptedModel};
use serde_json::{Value, json};

use crate::common::stored;

struct SimpleTool {
    name: &'static str,
    fail: bool,
    schema: Value,
}

impl SimpleTool {
    fn new(name: &'static str, fail: bool) -> Self {
        Self {
            name,
            fail,
            schema: json!({
                "type": "object",
                "properties": { "n": { "type": "integer" } },
                "additionalProperties": true
            }),
        }
    }
}

#[async_trait]
impl AgentTool for SimpleTool {
    fn name(&self) -> &str {
        self.name
    }

    fn description(&self) -> &str {
        "test tool"
    }

    fn parameters(&self) -> &Value {
        &self.schema
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        if self.fail {
            Err(ToolError::other("boom"))
        } else {
            Ok(ToolOutput::text(args.to_string()))
        }
    }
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
            let store = heiko_store_sqlite::memory().await.unwrap();
            let agent = Agent::new(llm.clone())
                .tool(SimpleTool::new("ok_tool", false))
                .tool(SimpleTool::new("fail_tool", true));

            let first = agent.run("start", &store).await.unwrap();
            let mut active = first.run.clone();
            for p in 1..phases {
                let do_fork = tc.draw(gs::booleans());
                if do_fork {
                    let forked = agent
                        .fork(&first.checkpoint())
                        .run(&format!("fork-{p}"), &store)
                        .await
                        .unwrap();
                    active = forked.run;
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
fn fork_and_mutate_never_alters_parent_transcript() {
    hegel::hegel(|tc| {
        let parent_tool_turns =
            tc.draw(gs::integers::<usize>().min_value(0).max_value(2));
        let fork_count =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(3));

        let mut llm = ScriptedModel::new();
        let mut seq: usize = 0;

        // Parent turns.
        for _ in 0..parent_tool_turns {
            seq += 1;
            llm = llm.turn(move |t| {
                t.text("parent step").tool_call("echo", json!({ "n": seq }))
            });
        }
        llm = llm.turn(|t| t.text("parent done"));

        // Fork turns (each fork runs 0..=2 tool turns + final answer + optional resume).
        let mut fork_resumes = Vec::with_capacity(fork_count);
        for f in 0..fork_count {
            let turns =
                tc.draw(gs::integers::<usize>().min_value(0).max_value(2));
            for _ in 0..turns {
                seq += 1;
                llm = llm.turn(move |t| {
                    t.text("fork step").tool_call("echo", json!({ "n": seq }))
                });
            }
            llm = llm.turn(move |t| t.text(format!("fork {f} done")));

            let resume = tc.draw(gs::booleans());
            fork_resumes.push(resume);
            if resume {
                llm = llm.turn(move |t| t.text(format!("fork {f} resumed")));
            }
        }

        block_on(async {
            let store = heiko_store_sqlite::memory().await.unwrap();
            let agent =
                Agent::new(llm.clone()).tool(SimpleTool::new("echo", false));

            let parent = agent.run("parent prompt", &store).await.unwrap();
            let parent_entries_before =
                store.transcript(&parent.run.0).await.unwrap();
            let parent_msgs_before = stored(&store, &parent.run.0).await;
            assert!(!parent_msgs_before.is_empty());

            let mut fork_runs = Vec::with_capacity(fork_count);
            for (f, resume) in fork_resumes.into_iter().enumerate() {
                let forked = agent
                    .fork(&parent.checkpoint())
                    .run(&format!("fork prompt {f}"), &store)
                    .await
                    .unwrap();
                if resume {
                    agent
                        .resume(&forked.run)
                        .run(&format!("resume fork {f}"), &store)
                        .await
                        .unwrap();
                }
                fork_runs.push(forked.run);
            }

            // Parent transcript must be completely unchanged.
            let parent_entries_after =
                store.transcript(&parent.run.0).await.unwrap();
            assert_eq!(parent_entries_before, parent_entries_after);

            // Every fork must start with the parent's persisted message prefix.
            for fork_run in fork_runs {
                let fork_msgs = stored(&store, &fork_run.0).await;
                assert!(
                    fork_msgs.len() > parent_msgs_before.len(),
                    "fork should extend parent transcript"
                );
                assert_eq!(
                    &fork_msgs[..parent_msgs_before.len()],
                    &parent_msgs_before[..]
                );
            }
        });
    });
}

/// Tool that sleeps a small virtual duration so mid-tool-batch `steer()`
/// and `cancel()` interleavings are reliably exercised under paused time.
struct DelayedTool {
    delay_ms: u64,
    schema: Value,
}

#[async_trait]
impl AgentTool for DelayedTool {
    fn name(&self) -> &str {
        "work"
    }

    fn description(&self) -> &str {
        "delayed tool"
    }

    fn parameters(&self) -> &Value {
        &self.schema
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        if self.delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
        }
        Ok(ToolOutput::text(args.to_string()))
    }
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
            let store = heiko_store_sqlite::memory().await.unwrap();
            let agent = Agent::new(llm.clone()).tool(DelayedTool {
                delay_ms: 15,
                schema: json!({"type": "object"}),
            });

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
impl Plugin for RecordingCompactor {
    fn name(&self) -> &str {
        "rec-compactor"
    }

    async fn start(
        &self,
        _plan: &mut RunPlan,
        _ctx: &PluginCtx,
    ) -> Result<Box<dyn PluginRun>, PluginError> {
        Ok(Box::new(self.clone()))
    }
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
        let last = view.transcript.last().unwrap().clone();
        let summary = Message::User(UserMessage {
            content: UserContent::Text(format!("summary-{}", self.tag)),
            timestamp: ctx.now(),
        });
        // Keep a wire-valid pair: [User(summary), last] if last is Assistant,
        // otherwise just [User(summary)].
        let messages = if matches!(last, Message::Assistant(_)) {
            vec![summary, last]
        } else {
            vec![summary]
        };
        Ok(Some(Rewrite {
            messages,
            details: json!({ "tag": self.tag }),
            drops_conversation: true,
        }))
    }
}

/// Invariant 2: Across a 3-level fork tree (`A -> B -> C`) with
/// `Entry::Context` rewrites and `Entry::Plugin` records interleaved on
/// parents and children (including compacting `A` *after* `B` and `C`
/// forked), every run's `transcript()` stays wire-valid, `A`'s post-fork
/// mutations never leak into `B` or `C`, `records()` inherit strictly
/// along the fork chain, and `retention_entries()` stays intact.
#[test]
fn deep_fork_tree_with_context_rewrites_preserves_isolation_and_records() {
    hegel::hegel(|tc| {
        let compact_a_before = tc.draw(gs::booleans());
        let compact_b = tc.draw(gs::booleans());
        let compact_c = tc.draw(gs::booleans());
        let compact_a_after = tc.draw(gs::booleans());

        block_on_io(async {
            let store = heiko_store_sqlite::memory().await.unwrap();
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
                            .tool(SimpleTool::new("echo", false))
                            .plugin(plugin),
                        llm,
                    )
                };

            // Level 1: Run A.
            let (agent_a, llm_a) = make_agent("A", compact_a_before, 1);
            let run_a = agent_a.run("prompt A", &store).await.unwrap();
            for req in llm_a.requests() {
                assert_wire_valid(&req.transcript);
            }
            let records_a_at_fork =
                store.records(&run_a.run.0, "rec-compactor").await.unwrap();
            assert!(!records_a_at_fork.is_empty());

            // Level 2: Fork B from A.
            let (agent_b, llm_b) = make_agent("B", compact_b, 1);
            let run_b = agent_b
                .fork(&run_a.checkpoint())
                .run("prompt B", &store)
                .await
                .unwrap();
            for req in llm_b.requests() {
                assert_wire_valid(&req.transcript);
            }
            let b_transcript_before =
                store.transcript(&run_b.run.0).await.unwrap();
            let b_timeline_before = store.timeline(&run_b.run.0).await.unwrap();
            let b_records_before =
                store.records(&run_b.run.0, "rec-compactor").await.unwrap();

            // Level 3: Fork C from B.
            let (agent_c, llm_c) = make_agent("C", compact_c, 1);
            let run_c = agent_c
                .fork(&run_b.checkpoint())
                .run("prompt C", &store)
                .await
                .unwrap();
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

            // B and C must be completely untouched by A's post-fork turns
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

            // Inheritance: B starts with A's pre-fork records; C starts with
            // B's records; neither contains A2's post-fork records.
            assert_eq!(
                &b_records_before[..records_a_at_fork.len()],
                &records_a_at_fork[..]
            );
            assert_eq!(
                &c_records_before[..b_records_before.len()],
                &b_records_before[..]
            );
            assert!(
                !b_records_before.iter().any(|r| r.contains("\"A2\"")),
                "post-fork A2 record leaked into B"
            );
            assert!(
                !c_records_before.iter().any(|r| r.contains("\"A2\"")),
                "post-fork A2 record leaked into C"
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
