//! The loop and the store together (`docs/reference/testing.md`,
//! `heiko-store`): a write that fails between a tool batch finishing and
//! the turn being stored leaves no partial turn.
//!
//! These tests need a database file, so a second connection can break
//! it mid-run, and so they run on a normal tokio runtime (see "sqlx in
//! tests" in the testing doc).

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

use async_trait::async_trait;
use hegel::{TestCase, generators as gs};
use heiko_agent::{
    agent::{Agent, AgentError},
    error::{PluginError, ToolError},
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
use heiko_ai::message::{Message, UserContent, UserMessage};
use heiko_store::{Entry, Status};
use heiko_testing::{
    block_on_io,
    scripted::ScriptedModel,
    store::{FaultKind, FaultyStore, StoreOp},
};
use serde_json::{Value, json};
use sqlx::Connection;
use tokio_util::sync::CancellationToken;

static CASE: AtomicUsize = AtomicUsize::new(0);

/// A fresh database path per case.
fn database() -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "heiko-agent-store-failure-{}-{}",
        std::process::id(),
        CASE.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    (dir.join("runs.db"), dir)
}

async fn execute(path: &Path, sql: &'static str) {
    let mut connection = sqlx::SqliteConnection::connect(&format!(
        "sqlite://{}",
        path.display()
    ))
    .await
    .unwrap();
    sqlx::query(sql).execute(&mut connection).await.unwrap();
}

/// Breaks the store when called: the `messages` table goes away, so
/// the turn that ran this tool cannot be stored.
struct Sabotage {
    path: PathBuf,
    schema: Value,
}

#[async_trait]
impl AgentTool for Sabotage {
    fn name(&self) -> &str {
        "sabotage"
    }
    fn description(&self) -> &str {
        "Breaks the store."
    }
    fn parameters(&self) -> &Value {
        &self.schema
    }
    async fn call(
        &self,
        _: Value,
        _: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        execute(&self.path, "ALTER TABLE messages RENAME TO broken").await;
        Ok(ToolOutput::text("done"))
    }
}

/// Echoes, harmlessly.
struct Echo(Value);

#[async_trait]
impl AgentTool for Echo {
    fn name(&self) -> &str {
        "echo"
    }
    fn description(&self) -> &str {
        "Echoes."
    }
    fn parameters(&self) -> &Value {
        &self.0
    }
    async fn call(
        &self,
        args: Value,
        _: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput::text(args.to_string()))
    }
}

/// A write failure after a tool batch, against a model: a run makes a
/// drawn number of complete turns of drawn width, then a turn whose
/// batch breaks the store. The run fails with a store error, and once
/// the store is repaired its transcript holds exactly the turns before
/// the failed one, whole, and its usage totals only theirs: the failed
/// turn's messages and usage were written together or not at all.
#[hegel::test(test_cases = 20)]
fn a_failed_turn_write_leaves_no_partial_turn(tc: TestCase) {
    let driver = heiko_agent::testing::filler(&tc);
    let widths: Vec<usize> = tc.draw(
        gs::vecs(gs::integers::<usize>().min_value(1).max_value(3)).max_size(3),
    );
    let echoes_in_failed_turn = tc.draw(gs::integers::<usize>().max_value(2));
    let mut llm = ScriptedModel::new();
    for &width in &widths {
        llm = llm.turn(move |mut t| {
            for i in 0..width {
                t = t.tool_call("echo", json!({"i": i}));
            }
            t.usage(100, 10)
        });
    }
    llm = llm.turn(move |mut t| {
        for i in 0..echoes_in_failed_turn {
            t = t.tool_call("echo", json!({"i": i}));
        }
        t.tool_call("sabotage", json!({})).usage(1_000, 100)
    });
    let (path, dir) = database();
    block_on_io(async {
        let store = heiko_store_sqlite::open(&path).await.unwrap();
        let schema = json!({"type": "object"});
        let agent = Agent::new(llm)
            .with_loop(driver.clone())
            .tool(Echo(schema.clone()))
            .tool(Sabotage {
                path: path.clone(),
                schema,
            });
        let run = agent.start("go", &store);
        let id = run.id();
        let error = run.outcome().await.unwrap_err();
        assert!(matches!(error, AgentError::Store(_)), "{error:?}");

        execute(&path, "ALTER TABLE broken RENAME TO messages").await;
        let entries = store.transcript(&id.0).await.unwrap();
        let roles: Vec<&str> = entries
            .iter()
            .map(|e| match e {
                Entry::Message { role, .. } => role.as_str(),
                other => panic!("only messages here: {other:?}"),
            })
            .collect();
        let mut expected = vec!["user"];
        for &width in &widths {
            expected.push("assistant");
            expected.extend(std::iter::repeat_n("toolResult", width));
        }
        assert_eq!(roles, expected);
        let record = store.run(&id.0).await.unwrap().unwrap();
        assert_eq!(record.output_tokens, 10 * widths.len() as i64);
        // Input counts cached tokens too; the stored replies say how many.
        let input: u64 = entries
            .iter()
            .filter_map(|e| match e {
                Entry::Message { role, body } if role == "assistant" => {
                    let Message::Assistant(reply) =
                        serde_json::from_str(body).unwrap()
                    else {
                        unreachable!("an assistant entry")
                    };
                    Some(
                        reply.usage.input
                            + reply.usage.cache_read
                            + reply.usage.cache_write,
                    )
                }
                _ => None,
            })
            .sum();
        assert_eq!(record.input_tokens, input as i64);
        // Only the messages broke: the run's record ends, as failed, so
        // it can be resumed without waiting for the app's next start.
        assert_eq!(record.status, Status::Failed);
    });
    std::fs::remove_dir_all(dir).unwrap();
}

/// A run whose turn could not be stored ends failed in the store, with
/// the store's error, not `running` until the app's next start: so it
/// can be resumed and compacted at once.
#[test]
fn a_run_whose_turn_could_not_be_stored_is_failed() {
    let llm = ScriptedModel::new().turn(|t| t.tool_call("sabotage", json!({})));
    let (path, dir) = database();
    block_on_io(async {
        let store = heiko_store_sqlite::open(&path).await.unwrap();
        let agent = Agent::new(llm).tool(Sabotage {
            path: path.clone(),
            schema: json!({"type": "object"}),
        });
        let run = agent.start("go", &store);
        let id = run.id();
        let error = run.outcome().await.unwrap_err();
        assert!(matches!(error, AgentError::Store(_)), "{error:?}");
        let record = store.run(&id.0).await.unwrap().unwrap();
        assert_eq!(record.status, Status::Failed);
        assert!(
            record.error.as_deref().is_some_and(|e| e.contains("store")),
            "{:?}",
            record.error
        );
    });
    std::fs::remove_dir_all(dir).unwrap();
}

/// Makes the store refuse to end runs as done.
struct RefuseDone {
    path: PathBuf,
    schema: Value,
}

#[async_trait]
impl AgentTool for RefuseDone {
    fn name(&self) -> &str {
        "refuse_done"
    }
    fn description(&self) -> &str {
        "Breaks ending runs."
    }
    fn parameters(&self) -> &Value {
        &self.schema
    }
    async fn call(
        &self,
        _: Value,
        _: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        execute(
            &self.path,
            "CREATE TRIGGER refuse_done BEFORE UPDATE OF status ON runs
             WHEN NEW.status = 'done'
             BEGIN SELECT RAISE(ABORT, 'the disk is full'); END",
        )
        .await;
        Ok(ToolOutput::text("done"))
    }
}

/// A run whose ending could not be stored sends no `RunEnd`: a
/// subscriber never sees it done while the store has it failed.
#[test]
fn a_run_whose_ending_could_not_be_stored_sends_no_run_end() {
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("refuse_done", json!({})))
        .turn(|t| t.text("all done"));
    let (path, dir) = database();
    block_on_io(async {
        use futures_util::StreamExt;
        let store = heiko_store_sqlite::open(&path).await.unwrap();
        let agent = Agent::new(llm).tool(RefuseDone {
            path: path.clone(),
            schema: json!({"type": "object"}),
        });
        let mut run = agent.start("go", &store);
        let id = run.id();
        let mut ends = Vec::new();
        {
            let mut events = run.events();
            while let Some(event) = events.next().await {
                if let heiko_agent::event::RunEvent::RunEnd { stop, .. } = event
                {
                    ends.push(stop);
                }
            }
        }
        let error = run.outcome().await.unwrap_err();
        assert!(matches!(error, AgentError::Store(_)), "{error:?}");
        assert_eq!(ends, Vec::new());
        let record = store.run(&id.0).await.unwrap().unwrap();
        assert_eq!(record.status, Status::Failed);
    });
    std::fs::remove_dir_all(dir).unwrap();
}

/// Verifies that stored message roles form whole turns (user, then
/// assistant + expected toolResult count per turn) and returns the number
/// of stored assistant turns.
fn assert_whole_turns(entries: &[Entry], tool_widths: &[usize]) -> usize {
    if entries.is_empty() {
        return 0;
    }
    let roles: Vec<&str> = entries
        .iter()
        .map(|e| match e {
            Entry::Message { role, .. } => role.as_str(),
            other => panic!("unexpected non-message entry: {other:?}"),
        })
        .collect();
    assert_eq!(
        roles[0], "user",
        "transcript must start with user: {roles:?}"
    );
    let mut i = 1;
    let mut turn = 0;
    while i < roles.len() {
        assert_eq!(
            roles[i], "assistant",
            "expected assistant at {i}: {roles:?}"
        );
        i += 1;
        if let Some(&width) = tool_widths.get(turn) {
            assert!(
                i + width <= roles.len(),
                "partial tool turn {turn} (expected {width} toolResults): {roles:?}"
            );
            for offset in 0..width {
                assert_eq!(
                    roles[i + offset],
                    "toolResult",
                    "expected toolResult at {}: {roles:?}",
                    i + offset
                );
            }
            i += width;
        }
        turn += 1;
    }
    turn
}

/// Injecting a store fault at any Hegel-drawn call index (one-shot or
/// sticky) during a multi-turn run never swallows the error, never emits
/// `RunEnd` on failure, and never leaves partial turns or mismatched
/// token/turn totals in the underlying store.
#[hegel::test(test_cases = 50)]
fn any_injected_store_fault_during_run_leaves_consistent_state(tc: TestCase) {
    let driver = heiko_agent::testing::filler(&tc);
    let widths: Vec<usize> = tc.draw(
        gs::vecs(gs::integers::<usize>().min_value(1).max_value(3)).max_size(3),
    );
    let fault_at = tc.draw(gs::integers::<usize>().max_value(widths.len() + 3));
    let sticky = tc.draw(gs::booleans());

    let mut llm = ScriptedModel::new();
    for &width in &widths {
        llm = llm.turn(move |mut t| {
            for i in 0..width {
                t = t.tool_call("echo", json!({ "i": i }));
            }
            t.usage(100, 10)
        });
    }
    llm = llm.turn(|t| t.text("all done").usage(100, 10));

    block_on_io(async {
        use futures_util::StreamExt;

        let inner = heiko_store_sqlite::memory().await.unwrap();
        let kind = FaultKind::database("injected store fault");
        let faulty = if sticky {
            FaultyStore::wrap(inner.clone()).fail_from(fault_at, kind)
        } else {
            FaultyStore::wrap(inner.clone()).fail_at(fault_at, kind)
        };
        let store = faulty.as_store();

        let agent = Agent::new(llm)
            .with_loop(driver.clone())
            .tool(Echo(json!({"type": "object"})));
        let mut run = agent.start("go", &store);
        let id = run.id();

        let mut ends = Vec::new();
        {
            let mut events = run.events();
            while let Some(event) = events.next().await {
                if let heiko_agent::event::RunEvent::RunEnd { stop, .. } = event
                {
                    ends.push(stop);
                }
            }
        }
        let outcome = run.outcome().await;

        if faulty.injected_faults() > 0 {
            assert!(
                matches!(outcome, Err(AgentError::Store(_))),
                "injected fault (at={fault_at}, sticky={sticky}, calls={:?}) must surface as AgentError::Store, got {outcome:?}",
                faulty.calls()
            );
            assert!(
                ends.is_empty(),
                "failed run must not emit RunEnd: {ends:?}"
            );

            let record = inner.run(&id.0).await.unwrap();
            if fault_at == 0 {
                // `create_run` itself failed.
                assert!(record.is_none());
            } else {
                let record = record.expect("run created before fault");
                let entries = inner.transcript(&id.0).await.unwrap();
                let stored_turns = assert_whole_turns(&entries, &widths);
                assert_eq!(record.output_tokens, 10 * stored_turns as i64);
                assert_eq!(record.turns, stored_turns as i64);
                if !sticky {
                    // Transient fault on an earlier write: cleanup
                    // `finish_run(Failed)` must have succeeded so the run
                    // isn't left stuck `Running`.
                    assert_eq!(record.status, Status::Failed);
                }
            }
        } else {
            assert!(outcome.is_ok(), "unfaulted run failed: {outcome:?}");
            assert_eq!(ends.len(), 1);
            let record = inner.run(&id.0).await.unwrap().unwrap();
            assert_eq!(record.status, Status::Done);
            assert_eq!(record.turns, (widths.len() + 1) as i64);
            assert_eq!(record.output_tokens, 10 * (widths.len() + 1) as i64);
        }
    });
}

/// Injecting a store fault at any call index during `resume` or `fork`
/// surfaces `AgentError::Store`, never mutates a fork's parent transcript
/// or totals, and on resume preserves the entire prior transcript prefix
/// with whole-turn boundaries.
#[hegel::test(test_cases = 40)]
fn store_fault_during_resume_or_fork_preserves_prior_history(tc: TestCase) {
    let parent_turns = tc.draw(gs::integers::<usize>().max_value(2));
    let follow_turns = tc.draw(gs::integers::<usize>().max_value(2));
    let is_fork = tc.draw(gs::booleans());
    let fault_at = tc.draw(gs::integers::<usize>().max_value(follow_turns + 4));
    let sticky = tc.draw(gs::booleans());

    let mut parent_llm = ScriptedModel::new();
    for i in 0..parent_turns {
        parent_llm = parent_llm
            .turn(move |t| t.tool_call("echo", json!({ "i": i })).usage(50, 5));
    }
    parent_llm = parent_llm.turn(|t| t.text("parent done").usage(50, 5));

    let mut follow_llm = ScriptedModel::new();
    for i in 0..follow_turns {
        follow_llm = follow_llm.turn(move |t| {
            t.tool_call("echo", json!({ "follow": i })).usage(80, 8)
        });
    }
    follow_llm = follow_llm.turn(|t| t.text("follow done").usage(80, 8));

    block_on_io(async {
        let inner = heiko_store_sqlite::memory().await.unwrap();
        let schema = json!({"type": "object"});
        let parent_agent = Agent::new(parent_llm).tool(Echo(schema.clone()));
        let parent = parent_agent.run("parent go", &inner).await.unwrap();

        let parent_entries_before =
            inner.transcript(&parent.run.0).await.unwrap();
        let parent_record_before =
            inner.run(&parent.run.0).await.unwrap().unwrap();

        let kind = FaultKind::database("injected follow-up fault");
        let faulty = if sticky {
            FaultyStore::wrap(inner.clone()).fail_from(fault_at, kind)
        } else {
            FaultyStore::wrap(inner.clone()).fail_at(fault_at, kind)
        };
        let store = faulty.as_store();
        let follow_agent = Agent::new(follow_llm).tool(Echo(schema));

        let outcome = if is_fork {
            follow_agent
                .fork(&parent.checkpoint())
                .run("fork go", &store)
                .await
        } else {
            follow_agent
                .resume(&parent.run)
                .run("resume go", &store)
                .await
        };

        if faulty.injected_faults() > 0 {
            assert!(
                matches!(outcome, Err(AgentError::Store(_))),
                "injected fault (fork={is_fork}, at={fault_at}, sticky={sticky}, calls={:?}) must surface as AgentError::Store, got {outcome:?}",
                faulty.calls()
            );
        } else {
            assert!(outcome.is_ok(), "unfaulted follow-up failed: {outcome:?}");
        }

        let parent_entries_after =
            inner.transcript(&parent.run.0).await.unwrap();
        let parent_record_after =
            inner.run(&parent.run.0).await.unwrap().unwrap();

        if is_fork {
            assert_eq!(parent_entries_after, parent_entries_before);
            assert_eq!(parent_record_after, parent_record_before);
        } else {
            // Prior transcript prefix must be completely intact.
            assert!(
                parent_entries_after.len() >= parent_entries_before.len(),
                "resume lost prior transcript entries"
            );
            assert_eq!(
                &parent_entries_after[..parent_entries_before.len()],
                &parent_entries_before[..]
            );
            // Any entries appended after the prior prefix must form whole
            // turns, with matching output_tokens and turns.
            let added = &parent_entries_after[parent_entries_before.len()..];
            let follow_widths = vec![1; follow_turns];
            let added_turns = assert_whole_turns(added, &follow_widths);
            assert_eq!(
                parent_record_after.turns,
                parent_record_before.turns + added_turns as i64
            );
            assert_eq!(
                parent_record_after.output_tokens,
                parent_record_before.output_tokens + 8 * added_turns as i64
            );
        }
    });
}

#[test]
fn faulty_store_op_targeting_surfaces_exact_error_variants() {
    block_on_io(async {
        let inner = heiko_store_sqlite::memory().await.unwrap();
        let llm = ScriptedModel::new().turn(|t| t.text("ok"));
        let parent = Agent::new(llm).run("seed", &inner).await.unwrap();

        // Targeted `ReopenRun` fault with `CorruptRun`.
        let faulty = FaultyStore::wrap(inner.clone()).fail_op(
            StoreOp::ReopenRun,
            0,
            FaultKind::CorruptRun(parent.run.0.to_string()),
        );
        let err = Agent::new(ScriptedModel::new().turn(|t| t.text("next")))
            .resume(&parent.run)
            .run("again", &faulty.as_store())
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                AgentError::Store(heiko_store::StoreError::CorruptRun(_))
            ),
            "expected CorruptRun, got {err:?}"
        );
        assert_eq!(faulty.injected_faults(), 1);
        // How it had ended is read first, to put back if it cannot start.
        assert_eq!(faulty.calls(), vec![StoreOp::Run, StoreOp::ReopenRun]);

        // Clearing the fault lets the same wrapper succeed on retry.
        faulty.clear_fault();
        faulty.reset_counts();
        Agent::new(ScriptedModel::new().turn(|t| t.text("recovered")))
            .resume(&parent.run)
            .run("again", &faulty.as_store())
            .await
            .unwrap();
        assert_eq!(faulty.injected_faults(), 0);
        assert!(faulty.calls().contains(&StoreOp::ReopenRun));
        assert!(faulty.calls().contains(&StoreOp::FinishRun));
    });
}

/// Minimal idle-compaction plugin that asks the model and rewrites the
/// transcript with the summary.
#[derive(Clone)]
struct IdleCompactor;

#[async_trait]
impl Plugin for IdleCompactor {
    fn name(&self) -> &str {
        "idle-compactor"
    }

    async fn start_idle(
        &self,
        _plan: &RunPlan,
        _ctx: &PluginCtx,
    ) -> Result<Option<Box<dyn PluginRun>>, PluginError> {
        Ok(Some(Box::new(self.clone())))
    }
}

#[async_trait]
impl PluginRun for IdleCompactor {
    async fn rewrite_context(
        &mut self,
        view: &ContextView<'_>,
        ctx: &PluginCtx,
    ) -> Result<Option<Rewrite>, PluginError> {
        if view.trigger != Trigger::Idle {
            return Ok(None);
        }
        let (last, before) = view.transcript.split_last().unwrap();
        let mut input = before.to_vec();
        input.push(Message::User(UserMessage {
            content: UserContent::Text("summarize".into()),
            timestamp: ctx.now(),
        }));
        let answer = view
            .conversation
            .ask(&input, ctx)
            .await
            .map_err(PluginError::other)?;
        let summary = Message::User(UserMessage {
            content: UserContent::Text(answer.text()),
            timestamp: ctx.now(),
        });
        Ok(Some(Rewrite {
            messages: vec![summary, last.clone()],
            details: json!({}),
            drops_conversation: true,
        }))
    }
}

/// Injecting a store fault at any call index during `compact_idle`
/// (`Run`, `Transcript`, `Records`, `AppendIdle`) with either `Database`
/// or `StillRunning` never mutates the run's transcript, status, or
/// plugin costs, and never emits `ContextRewritten` if persistence failed.
#[hegel::test(test_cases = 40)]
fn store_fault_during_idle_compaction_preserves_run_and_costs(tc: TestCase) {
    let turns = tc.draw(gs::integers::<usize>().min_value(1).max_value(2));
    let fault_at = tc.draw(gs::integers::<usize>().max_value(5));
    let sticky = tc.draw(gs::booleans());
    let still_running = tc.draw(gs::booleans());

    let mut llm = ScriptedModel::new();
    for i in 0..turns {
        llm = llm
            .turn(move |t| t.tool_call("echo", json!({ "i": i })).usage(50, 5));
    }
    llm = llm.turn(|t| t.text("parent done").usage(50, 5));
    llm = llm.turn(|t| t.text("compacted summary").cost(0.25).usage(40, 4));

    block_on_io(async {
        let inner = heiko_store_sqlite::memory().await.unwrap();
        let agent = Agent::new(llm)
            .tool(Echo(json!({"type": "object"})))
            .plugin(IdleCompactor);
        let parent = agent.run("seed", &inner).await.unwrap();

        let transcript_before = inner.transcript(&parent.run.0).await.unwrap();
        let record_before = inner.run(&parent.run.0).await.unwrap().unwrap();
        let costs_before = inner.plugin_costs(&parent.run.0).await.unwrap();

        let kind = if still_running {
            FaultKind::StillRunning(parent.run.0.to_string())
        } else {
            FaultKind::database("injected idle compaction fault")
        };
        let faulty = if sticky {
            FaultyStore::wrap(inner.clone()).fail_from(fault_at, kind)
        } else {
            FaultyStore::wrap(inner.clone()).fail_at(fault_at, kind)
        };
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);

        let result = agent
            .resume(&parent.run)
            .compact_idle(
                parent.request.clone(),
                &faulty.as_store(),
                Some(tx),
                CancellationToken::new(),
            )
            .await;

        let mut events = Vec::new();
        while let Some(ev) = rx.recv().await {
            events.push(ev);
        }

        if faulty.injected_faults() > 0 {
            assert!(
                matches!(result, Err(AgentError::Store(_))),
                "injected idle compaction fault (at={fault_at}, sticky={sticky}, calls={:?}) must return AgentError::Store, got {result:?}",
                faulty.calls()
            );
            assert!(
                !events.iter().any(|e| matches!(
                    e,
                    heiko_agent::event::RunEvent::ContextRewritten { .. }
                )),
                "ContextRewritten must not fire when store persistence failed: {events:?}"
            );
            assert_eq!(
                inner.transcript(&parent.run.0).await.unwrap(),
                transcript_before
            );
            assert_eq!(
                inner.run(&parent.run.0).await.unwrap().unwrap(),
                record_before
            );
            assert_eq!(
                inner.plugin_costs(&parent.run.0).await.unwrap(),
                costs_before
            );
        } else {
            assert!(
                result.unwrap().is_some(),
                "unfaulted idle compaction should succeed"
            );
            let record_after = inner.run(&parent.run.0).await.unwrap().unwrap();
            assert_eq!(record_after.status, Status::Done);
            assert!(record_after.cost_usd > record_before.cost_usd);
        }
    });
}

/// Injecting a store fault at any call index while a parent agent spawns
/// child sub-agents (forking or fresh) never panics, never hangs, and
/// always leaves the parent's persisted transcript with whole turns and
/// matching token/turn totals.
#[hegel::test(test_cases = 30)]
fn store_fault_during_subagent_spawn_never_corrupts_parent(tc: TestCase) {
    let child_count =
        tc.draw(gs::integers::<usize>().min_value(1).max_value(2));
    let forking = tc.draw(gs::booleans());
    let fault_at =
        tc.draw(gs::integers::<usize>().max_value(child_count * 4 + 3));
    let sticky = tc.draw(gs::booleans());

    let mut child_llm = ScriptedModel::new();
    for i in 0..child_count {
        child_llm = child_llm
            .turn(move |t| t.text(format!("child {i} done")).usage(30, 3));
    }
    let child_agent = Agent::new(child_llm).name("worker");
    let child_tool = child_agent.as_tool("child", "run a child sub-agent");
    let child_tool = if forking {
        child_tool.forking()
    } else {
        child_tool
    };

    let parent_llm = ScriptedModel::new()
        .turn(move |mut t| {
            for i in 0..child_count {
                t = t.tool_call(
                    "child",
                    json!({ "input": format!("task {i}") }),
                );
            }
            t.usage(100, 10)
        })
        .turn(|t| t.text("parent finished").usage(100, 10));

    block_on_io(async {
        let inner = heiko_store_sqlite::memory().await.unwrap();
        let kind = FaultKind::database("injected subagent store fault");
        let faulty = if sticky {
            FaultyStore::wrap(inner.clone()).fail_from(fault_at, kind)
        } else {
            FaultyStore::wrap(inner.clone()).fail_at(fault_at, kind)
        };
        let store = faulty.as_store();

        let parent_agent = Agent::new(parent_llm).tool(child_tool);
        let run = parent_agent.start("coordinate", &store);
        let id = run.id();
        let outcome = run.outcome().await;

        if sticky && faulty.injected_faults() > 0 {
            assert!(
                matches!(outcome, Err(AgentError::Store(_))),
                "sticky fault must fail parent with AgentError::Store, got {outcome:?}"
            );
        } else if let Err(ref err) = outcome {
            assert!(
                matches!(err, AgentError::Store(_)),
                "unexpected non-store error: {err:?}"
            );
        }

        if let Some(record) = inner.run(&id.0).await.unwrap() {
            let entries = inner.transcript(&id.0).await.unwrap();
            let stored_turns = assert_whole_turns(&entries, &[child_count]);
            assert_eq!(record.turns, stored_turns as i64);
            assert_eq!(record.output_tokens, 10 * stored_turns as i64);
            if !sticky {
                assert!(
                    matches!(record.status, Status::Done | Status::Failed),
                    "parent run left in unexpected status {:?}",
                    record.status
                );
            }
        }
    });
}

/// A provider no session of can be opened, as one whose sign-in lapsed.
struct OutOfReach;

impl heiko_ai::llm::Llm for OutOfReach {
    fn open(
        &self,
        _settings: heiko_ai::llm::Settings,
    ) -> futures_util::future::BoxFuture<
        'static,
        Result<Box<dyn heiko_ai::llm::LlmSession>, heiko_ai::llm::LlmError>,
    > {
        Box::pin(async {
            Err(heiko_ai::llm::LlmError {
                message: "sign in again".into(),
            })
        })
    }
}

/// The case found: resuming a finished chat whose model could not be
/// reached failed it, and its answer was gone for good.
#[test]
fn a_resume_that_cannot_start_keeps_the_run_as_it_ended() {
    block_on_io(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let done =
            Agent::new(ScriptedModel::new().turn(|t| t.text("the answer")))
                .run("ask", &store)
                .await
                .unwrap();
        let before = store.run(&done.run.0).await.unwrap().unwrap();
        assert_eq!(before.status, Status::Done);

        let resumed = Agent::new(OutOfReach)
            .resume(&done.run)
            .run("go on", &store)
            .await;
        assert!(matches!(resumed, Err(AgentError::Llm(_))), "{resumed:?}");
        let after = store.run(&done.run.0).await.unwrap().unwrap();
        assert_eq!(after.status, Status::Done);
        assert_eq!(after.result, before.result);
        assert_eq!(after.error, None);
    });
}
