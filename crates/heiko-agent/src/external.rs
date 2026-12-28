//! External agent execution: runs whose agent loop and tool execution are
//! owned by an external runtime (such as Claude Code or Antigravity CLI)
//! rather than `heiko-agent`'s in-process [`heiko_ai::llm::Llm`] + tool loop.
//!
//! An [`ExternalAgent`] receives an [`ExternalRunSession`], which upholds
//! `heiko-agent`'s invariants automatically:
//! - strict `RunEvent` grammar (`RunStart (TurnStart … TurnEnd)* RunEnd`),
//! - atomic per-turn `Store` persistence with valid `Assistant` / `ToolResult`
//!   pairing (even if cancelled mid-tool),
//! - plugin lifecycle forwarding (`on_event`, `before_stop`, `finish`),
//! - `Entry::Plugin` persistence for external session IDs across resumes.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use async_trait::async_trait;
use heiko_ai::{
    message::{
        AssistantBlock,
        AssistantMessage,
        StopReason as MessageStop,
        TextContent,
        ThinkingContent,
        ToolCall as MessageToolCall,
        ToolResultMessage,
        Usage,
        UserContent,
        UserMessage,
    },
    responses::request::{ReasoningEffort, Settings},
};
use heiko_store::{ClosedTurn, Entry, StoreError, TurnUsage};
use serde_json::{Map, Value};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::{
    agent::Prompt,
    event::{LimitKind, RunEvent, StopReason},
    runner::{
        CANCELLED,
        RunResult,
        sink::{RunSink, Session, Start},
    },
    tool::{RunId, ToolOutput},
};

/// An external agent runtime that drives a run end-to-end using its own
/// model calls and tool loop.
#[async_trait]
pub trait ExternalAgent: Send + Sync + 'static {
    /// Drives `session` from its initial input to completion.
    async fn run<'run>(
        &self,
        session: ExternalRunSession<'run>,
    ) -> Result<RunResult<'run>, StoreError>;
}

/// Resolves whether a given model ID should run through an [`ExternalAgent`]
/// instead of the native in-process `Llm` loop.
pub trait ExternalResolver: Send + Sync + 'static {
    /// Returns the external agent backend owning `model`, or `None` to use
    /// the standard in-process `Llm` runner.
    fn resolve(&self, model: &str) -> Option<Arc<dyn ExternalAgent>>;
}

/// In-flight state of the current external turn before it is flushed to the
/// store and closed with [`RunEvent::TurnEnd`].
struct ActiveTurn {
    blocks: Vec<AssistantBlock>,
    results: Vec<ToolResultMessage>,
    /// A completed ID stays reserved until the entire batch has ended.
    calls: HashMap<String, CallState>,
}

enum CallState {
    Running(String),
    Finished,
}

/// A managed session handed to an external agent after the input commits.
pub struct ExternalRunSession<'run> {
    sink: RunSink,
    state: Session<'run>,
    settings: Settings,
    input: UserContent,
    working_dir: Option<PathBuf>,
    resumed: bool,
    active: Option<ActiveTurn>,
}

impl<'run> ExternalRunSession<'run> {
    pub(crate) async fn begin(
        mut sink: RunSink,
        start: Start<'run>,
        settings: Settings,
        working_dir: Option<PathBuf>,
        resumed: bool,
    ) -> Result<Self, StoreError> {
        let input = start.input.clone();
        let state = sink
            .begin(start, Instant::now(), (sink.clock)(), Usage::default(), &[])
            .await?;
        Ok(Self {
            sink,
            state,
            settings,
            input,
            working_dir,
            resumed,
            active: None,
        })
    }

    pub fn run_id(&self) -> &RunId {
        &self.sink.run
    }

    pub fn model(&self) -> &str {
        &self.settings.model
    }

    pub fn instructions(&self) -> Option<&str> {
        self.settings.instructions.as_deref()
    }

    pub fn reasoning(&self) -> Option<ReasoningEffort> {
        self.settings.reasoning
    }

    pub fn input(&self) -> &UserContent {
        &self.input
    }

    pub fn input_text(&self) -> String {
        user_content_text(&self.input)
    }

    pub fn working_dir(&self) -> Option<&Path> {
        self.working_dir.as_deref()
    }

    pub fn resumed(&self) -> bool {
        self.resumed
    }

    pub fn cancel_token(&self) -> &CancellationToken {
        &self.sink.cancel
    }

    pub fn is_cancelled(&self) -> bool {
        self.sink.cancel.is_cancelled()
    }

    /// Wait for a cancellation-safe runtime operation. The input future
    /// is dropped on cancellation or timeout. Processing a received event
    /// and committing its effects remain outside this interruptible wait.
    pub async fn wait_for_io<T>(
        &mut self,
        io: impl Future<Output = T>,
    ) -> Result<T, StopReason> {
        if let Some(stop) = self.stop_reason() {
            return Err(stop);
        }
        tokio::select! {
            biased;
            () = self.sink.cancel.cancelled() => Err(StopReason::Cancelled),
            () = crate::runner::respond::expire(self.state.deadline()) => Err(StopReason::Limit(LimitKind::Time)),
            value = io => Ok(value),
        }
    }

    /// A cancellation or exhausted budget prevents opening another turn.
    pub fn stop_reason(&self) -> Option<StopReason> {
        self.sink.stop_reason(&self.state)
    }

    /// Loads previously persisted `Entry::Plugin` JSON records for `plugin`
    /// on this run (for example, an external CLI's session/conversation ID).
    pub async fn load_plugin_records(
        &mut self,
        plugin: &str,
    ) -> Result<Vec<Value>, StoreError> {
        let raw = self.sink.store.records(&self.sink.run.0, plugin).await?;
        Ok(raw
            .into_iter()
            .filter_map(|body| serde_json::from_str::<Value>(&body).ok())
            .collect())
    }

    /// Appends a plugin record to this run in the store.
    pub async fn save_plugin_record(
        &mut self,
        plugin: &str,
        body: &Value,
    ) -> Result<i64, StoreError> {
        self.sink
            .store
            .append(
                heiko_store::Append::Turn(&self.sink.run.0),
                &[Entry::Plugin {
                    plugin: plugin.to_owned(),
                    body: body.to_string(),
                }],
                TurnUsage::default(),
                &[],
            )
            .await
    }

    /// Starts a new turn, emitting [`RunEvent::TurnStart`].
    pub async fn start_turn(&mut self) {
        if self.active.is_some() || self.stop_reason().is_some() {
            return;
        }
        self.sink.start_turn(&self.state).await;
        self.active = Some(ActiveTurn {
            blocks: Vec::new(),
            results: Vec::new(),
            calls: HashMap::new(),
        });
    }

    /// Appends a streamed assistant text delta to the current turn.
    pub async fn text_delta(&mut self, delta: &str) {
        if delta.is_empty() {
            return;
        }
        self.start_turn().await;
        let Some(active) = self.active.as_mut() else {
            return;
        };
        match active.blocks.last_mut() {
            Some(AssistantBlock::Text(text)) => text.text.push_str(delta),
            _ => active.blocks.push(AssistantBlock::Text(TextContent {
                text: delta.to_owned(),
                text_signature: None,
            })),
        }
        self.sink
            .emit(RunEvent::TextDelta {
                run: self.sink.run.clone(),
                delta: delta.to_owned(),
            })
            .await;
    }

    /// Appends a streamed thinking/reasoning delta to the current turn.
    pub async fn thinking_delta(&mut self, delta: &str) {
        if delta.is_empty() {
            return;
        }
        self.start_turn().await;
        let Some(active) = self.active.as_mut() else {
            return;
        };
        match active.blocks.last_mut() {
            Some(AssistantBlock::Thinking(thinking)) => {
                thinking.thinking.push_str(delta);
            }
            _ => {
                active
                    .blocks
                    .push(AssistantBlock::Thinking(ThinkingContent {
                        thinking: delta.to_owned(),
                        thinking_signature: None,
                        redacted: Some(false),
                    }))
            }
        }
        self.sink
            .emit(RunEvent::ThinkingDelta {
                run: self.sink.run.clone(),
                delta: delta.to_owned(),
            })
            .await;
    }

    /// Records the start of an external tool call and emits
    /// [`RunEvent::ToolStart`].
    pub async fn tool_start(&mut self, call_id: &str, tool: &str, args: Value) {
        self.start_turn().await;
        let Some(active) = self.active.as_mut() else {
            return;
        };
        let std::collections::hash_map::Entry::Vacant(slot) =
            active.calls.entry(call_id.to_owned())
        else {
            return;
        };
        slot.insert(CallState::Running(tool.to_owned()));
        let arguments = match &args {
            Value::Object(map) => map.clone(),
            other => {
                let mut map = Map::new();
                if !other.is_null() {
                    map.insert("input".to_owned(), other.clone());
                }
                map
            }
        };
        active
            .blocks
            .push(AssistantBlock::ToolCall(MessageToolCall {
                id: call_id.to_owned(),
                name: tool.to_owned(),
                arguments,
                arguments_error: None,
            }));
        self.sink.emit_tool_start(call_id, tool, args, None).await;
    }

    /// Emits a live progress update for an in-flight external tool call.
    pub async fn tool_update(&mut self, call_id: &str, partial: ToolOutput) {
        if !matches!(
            self.active
                .as_ref()
                .and_then(|turn| turn.calls.get(call_id)),
            Some(CallState::Running(_))
        ) {
            return;
        }
        self.sink.emit_tool_update(call_id, partial, None).await;
    }

    /// Answer an in-flight call once. A duplicate or late notification
    /// cannot create a result without a call. Returns true only when
    /// this notification supplies the last outstanding result.
    pub async fn tool_end(
        &mut self,
        call_id: &str,
        output: ToolOutput,
        is_error: bool,
    ) -> bool {
        let Some(active) = self.active.as_mut() else {
            return false;
        };
        let Some(slot) = active.calls.get_mut(call_id) else {
            return false;
        };
        let CallState::Running(tool_name) =
            std::mem::replace(slot, CallState::Finished)
        else {
            return false;
        };
        active.results.push(ToolResultMessage {
            tool_call_id: call_id.to_owned(),
            tool_name,
            content: output.content.clone(),
            details: output.details.clone(),
            meter: None,
            is_error,
            timestamp: (self.sink.clock)(),
        });
        self.sink
            .emit_tool_end(call_id, output, is_error, None)
            .await;
        active.results.len() == active.calls.len()
    }

    /// CLI tool events can complete in any order. The last one closes
    /// this response, leaving the next assistant free to open another.
    pub async fn tool_result(
        &mut self,
        call_id: &str,
        output: ToolOutput,
        is_error: bool,
    ) -> Result<(), StoreError> {
        if self.tool_end(call_id, output, is_error).await {
            self.close_turn(Usage::default(), MessageStop::ToolUse, None)
                .await?;
        }
        Ok(())
    }

    /// Whether the current turn has any recorded blocks or open tool calls.
    pub fn has_active_turn(&self) -> bool {
        self.active.is_some()
    }

    /// Ends the current turn, closing any still-open tool calls, persisting
    /// the assistant message and tool results atomically to the store, and
    /// emitting [`RunEvent::TurnEnd`].
    pub async fn end_turn(
        &mut self,
        usage: Usage,
        stop: &StopReason,
    ) -> Result<(), StoreError> {
        let (reason, error) = match stop {
            StopReason::Cancelled => (MessageStop::Aborted, None),
            StopReason::Error(error) => {
                (MessageStop::Error, Some(error.clone()))
            }
            StopReason::Limit(LimitKind::Time) => (
                MessageStop::Aborted,
                Some(crate::runner::TIMED_OUT.to_owned()),
            ),
            StopReason::Stop | StopReason::Limit(_) => {
                (MessageStop::Stop, None)
            }
        };
        self.close_turn(usage, reason, error).await
    }

    async fn close_turn(
        &mut self,
        usage: Usage,
        stop_reason: MessageStop,
        error_message: Option<String>,
    ) -> Result<(), StoreError> {
        let Some(turn) = self.active.as_ref() else {
            // Some CLIs report usage only on exit, after the last tool
            // result closed the turn. Charge it without inventing a turn.
            if usage != Usage::default() {
                self.sink.persist_entries(Vec::new(), &usage, 0).await?;
                self.state.own += &usage;
            }
            return Ok(());
        };
        // Synthetic cancellations have no arrival order. Close those
        // calls in the same order they started, never in hash table order.
        if turn.calls.len() != turn.results.len() {
            let dangling: Vec<_> = turn
                .blocks
                .iter()
                .filter_map(|block| {
                    let AssistantBlock::ToolCall(call) = block else {
                        return None;
                    };
                    matches!(
                        turn.calls.get(&call.id),
                        Some(CallState::Running(_))
                    )
                    .then(|| call.id.clone())
                })
                .collect();
            for id in dangling {
                self.tool_end(&id, ToolOutput::text(CANCELLED), true).await;
            }
        }
        let active = self.active.take().expect("turn still active");
        let closed = if !active.blocks.is_empty() || error_message.is_some() {
            let assistant = AssistantMessage {
                content: active.blocks,
                model: self.settings.model.clone(),
                response_id: None,
                usage: usage.clone(),
                stop_reason,
                error_message,
                timestamp: (self.sink.clock)(),
            };
            Some(ClosedTurn::close(assistant, active.results)?)
        } else {
            None
        };
        self.sink
            .commit_turn(&mut self.state, closed, &usage, &[])
            .await?;
        self.sink.end_turn(&self.state, usage).await;
        Ok(())
    }

    /// Drains one queued steering message from the user, if any, persisting
    /// it to the store and emitting [`RunEvent::Steered`].
    pub async fn next_steer(&mut self) -> Result<Option<Prompt>, StoreError> {
        if self.active.is_some() || self.stop_reason().is_some() {
            return Ok(None);
        }
        let Ok(prompt) = self.sink.steering.try_recv() else {
            return Ok(None);
        };
        let content =
            Prompt::content(vec![prompt.text.clone()], prompt.images.clone());
        let user = UserMessage {
            content,
            timestamp: (self.sink.clock)(),
            source: prompt.source.clone(),
        };
        self.sink
            .steer(
                &mut self.state.history,
                user,
                prompt.text.clone(),
                prompt.request,
                &[],
            )
            .await?;
        Ok(Some(prompt))
    }

    /// Offers the stop to registered plugins (`PluginRun::before_stop`).
    /// If a plugin requests continuation, persists its continuation message,
    /// emits [`RunEvent::Continued`], and returns the prompt text to send.
    pub async fn check_before_stop(
        &mut self,
    ) -> Result<Option<String>, StoreError> {
        if self.active.is_some() || self.stop_reason().is_some() {
            return Ok(None);
        }
        self.sink.continue_after_reply(&mut self.state).await
    }

    /// Finishes the run: flushes any active turn, records the ending in the
    /// store, emits [`RunEvent::RunEnd`], runs every plugin's `finish`, and
    /// returns the [`RunResult`].
    pub async fn finish(
        mut self,
        stop: StopReason,
    ) -> Result<RunResult<'run>, StoreError> {
        if self.active.is_some() {
            self.end_turn(Usage::default(), &stop).await?;
        }
        let stop = match stop {
            StopReason::Stop => self.stop_reason().unwrap_or(stop),
            _ => stop,
        };
        self.sink.finish_run(self.state, stop, self.settings).await
    }
}

fn user_content_text(content: &UserContent) -> String {
    match content {
        UserContent::Text(text) => text.clone(),
        UserContent::Blocks(blocks) => blocks
            .iter()
            .filter_map(|block| match block {
                heiko_ai::message::InputBlock::Text(t) => Some(t.text.as_str()),
                heiko_ai::message::InputBlock::Image(_) => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n"),
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "#[tokio::test] expands to Runtime::block_on"
)]
mod tests {
    use std::{
        future::Future,
        pin::Pin,
        sync::atomic::{AtomicBool, Ordering},
    };

    use futures_util::StreamExt;
    use heiko_ai::{
        llm::{Llm, LlmError, LlmSession},
        message::UsageCost,
        responses::request::Settings,
    };
    use heiko_store::{Message, Store};
    use heiko_store_sqlite::SqliteStore;
    use serde_json::json;

    use super::*;
    use crate::agent::Agent;

    /// A failing `Llm` that proves external runs never touch `Llm::open`.
    struct PanickingLlm;

    impl Llm for PanickingLlm {
        fn open(
            &self,
            _settings: Settings,
        ) -> Pin<
            Box<
                dyn Future<Output = Result<Box<dyn LlmSession>, LlmError>>
                    + Send,
            >,
        > {
            panic!("external agent run must not call Llm::open");
        }
    }

    struct StaticResolver {
        prefix: &'static str,
        backend: Arc<dyn ExternalAgent>,
    }

    impl ExternalResolver for StaticResolver {
        fn resolve(&self, model: &str) -> Option<Arc<dyn ExternalAgent>> {
            model.starts_with(self.prefix).then(|| self.backend.clone())
        }
    }

    struct ScriptedExternal {
        cancel_mid_tool: bool,
    }

    #[async_trait]
    impl ExternalAgent for ScriptedExternal {
        async fn run<'run>(
            &self,
            mut session: ExternalRunSession<'run>,
        ) -> Result<RunResult<'run>, StoreError> {
            let prior = session.load_plugin_records("fake-cli").await?;
            let was_resumed = !prior.is_empty();
            session
                .save_plugin_record(
                    "fake-cli",
                    &json!({ "session_id": "ext-123" }),
                )
                .await?;

            session.start_turn().await;
            session.thinking_delta("checking file").await;
            session
                .tool_start("call-1", "Read", json!({ "file_path": "a.txt" }))
                .await;
            if self.cancel_mid_tool {
                return session.finish(StopReason::Cancelled).await;
            }
            session
                .tool_end("call-1", ToolOutput::text("hello world"), false)
                .await;
            // This runtime keeps the answer open for text. A repeated
            // CLI notification is not a fresh completion.
            session
                .tool_result("call-1", ToolOutput::text("late"), false)
                .await?;
            assert!(session.has_active_turn());
            let reply = if was_resumed {
                "resumed: hello world"
            } else {
                "hello world"
            };
            session.text_delta(reply).await;
            let usage = Usage {
                input: 10,
                output: 5,
                total_tokens: 15,
                cost: UsageCost {
                    total: 0.01,
                    ..UsageCost::default()
                },
                ..Usage::default()
            };
            session.end_turn(usage, &StopReason::Stop).await?;
            session.finish(StopReason::Stop).await
        }
    }

    #[tokio::test]
    async fn external_run_streams_events_persists_messages_and_resumes() {
        let store: Store =
            Arc::new(SqliteStore::memory().await.expect("in-memory sqlite"));
        let backend = Arc::new(ScriptedExternal {
            cancel_mid_tool: false,
        });
        let resolver = Arc::new(StaticResolver {
            prefix: "fake-cli/",
            backend,
        });
        let agent = Agent::new(PanickingLlm)
            .model("fake-cli/default")
            .working_dir("/tmp")
            .with_external_resolver(resolver);

        let mut run = agent.start("read a.txt", &store);
        let mut events = Vec::new();
        {
            let mut stream = std::pin::pin!(run.events());
            while let Some(ev) = stream.next().await {
                events.push(ev);
            }
        }
        let outcome = run.outcome().await.expect("external run succeeds");
        assert_eq!(outcome.text, "hello world");
        assert_eq!(outcome.stop, StopReason::Stop);
        assert_eq!(outcome.usage.input, 10);
        assert_eq!(outcome.usage.output, 5);
        assert!(matches!(events.first(), Some(RunEvent::RunStart { .. })));
        assert!(matches!(events.last(), Some(RunEvent::RunEnd { .. })));
        assert!(events.iter().any(|e| matches!(
            e,
            RunEvent::ToolStart { tool, .. } if tool.as_ref() == "Read"
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            RunEvent::ToolEnd {
                is_error: false,
                ..
            }
        )));

        // Resume the same run and verify it loads the saved external session record.
        let resumed = agent
            .resume(&outcome.run)
            .start("follow up", &store)
            .outcome()
            .await
            .expect("resumed external run succeeds");
        assert_eq!(resumed.text, "resumed: hello world");
    }

    #[tokio::test]
    async fn external_run_closes_dangling_tool_calls_on_cancel() {
        let store: Store =
            Arc::new(SqliteStore::memory().await.expect("in-memory sqlite"));
        let backend = Arc::new(ScriptedExternal {
            cancel_mid_tool: true,
        });
        let resolver = Arc::new(StaticResolver {
            prefix: "fake-cli/",
            backend,
        });
        let agent = Agent::new(PanickingLlm)
            .model("fake-cli/default")
            .with_external_resolver(resolver);

        let mut run = agent.start("read a.txt", &store);
        let saw_tool_end_error = AtomicBool::new(false);
        {
            let mut stream = std::pin::pin!(run.events());
            while let Some(ev) = stream.next().await {
                if matches!(ev, RunEvent::ToolEnd { is_error: true, .. }) {
                    saw_tool_end_error.store(true, Ordering::SeqCst);
                }
            }
        }
        let outcome = run.outcome().await.expect("cancelled run finishes");
        assert_eq!(outcome.stop, StopReason::Cancelled);
        assert!(saw_tool_end_error.into_inner());
        let id = &outcome.run;
        let view = store.transcript(&id.0).await.unwrap();
        let aborted = view.exchanges().next_back().unwrap();
        assert_eq!(aborted.kind(), heiko_store::ExchangeKind::Interrupted);
        let pair = aborted.calls().next().unwrap();
        assert_eq!(pair.call().id, "call-1");
        assert!(pair.result().is_error);
        assert_eq!(pair.result().tool_call_id, pair.call().id);
        let keep = (0..view.len())
            .map(heiko_store::Slot::Keep)
            .collect::<Vec<_>>();
        assert_eq!(&view.projected(&keep).unwrap()[..], &view[..]);

        // The session retains the audit trail on native resume. Both
        // providers omit the interrupted exchange, including its result.
        let llm = heiko_testing::scripted::ScriptedModel::new()
            .turn(|t| t.tool_call("missing", json!({})))
            .turn(|t| t.text("done"));
        Agent::new(llm.clone())
            .resume(id)
            .run("again", &store)
            .await
            .unwrap();
        let requests = llm.requests();
        for (request, wanted) in requests.iter().zip([2, 4]) {
            let messages = &request.transcript;
            assert_eq!(messages.len(), wanted + 2);
            assert!(
                matches!(&messages[1], Message::Assistant(a) if a.interrupted())
            );
            assert!(
                matches!(&messages[2], Message::ToolResult(r) if r.is_error)
            );
            let expected: Vec<_> = messages[..1]
                .iter()
                .chain(&messages[3..])
                .cloned()
                .collect();
            let openai = heiko_ai::responses::input::to_input;
            let google = |rows: &[Message]| {
                heiko_ai::google::build_request_body(&Settings::default(), rows)
            };
            assert_eq!(openai(messages), openai(&expected));
            assert_eq!(google(messages), google(&expected));
            assert_eq!(openai(messages).len(), wanted);
            assert_eq!(
                google(messages)["input"].as_array().unwrap().len(),
                wanted
            );
        }
        assert_eq!(requests.len(), 2);
        let after = store.transcript(&id.0).await.unwrap();
        assert_eq!(after[..view.len()], view[..]);
        assert_eq!(after.exchanges().count(), 5);
    }

    #[tokio::test]
    async fn a_silent_resume_does_not_answer_with_the_previous_run() {
        struct Silent;

        #[async_trait]
        impl ExternalAgent for Silent {
            async fn run<'run>(
                &self,
                mut session: ExternalRunSession<'run>,
            ) -> Result<RunResult<'run>, StoreError> {
                session.start_turn().await;
                session.finish(StopReason::Cancelled).await
            }
        }

        let store = heiko_store_sqlite::memory().await.unwrap();
        let llm = heiko_testing::scripted::ScriptedModel::new()
            .turn(|t| t.text("earlier answer"));
        let first = Agent::new(llm).run("first", &store).await.unwrap();
        assert_eq!(first.text, "earlier answer");

        let out = Agent::new(PanickingLlm)
            .model("fake-cli/default")
            .with_external_resolver(Arc::new(StaticResolver {
                prefix: "fake-cli/",
                backend: Arc::new(Silent),
            }))
            .resume(&first.run)
            .run("second", &store)
            .await
            .unwrap();
        assert_eq!(out.stop, StopReason::Cancelled);
        assert_eq!(out.text, "");
        let saved = store.run(&first.run.0).await.unwrap().unwrap();
        assert_eq!(
            saved.completion,
            Some(heiko_store::Completion::Cancelled {
                text: String::new()
            })
        );
        // No assistant row was manufactured to hide the prior answer.
        let history = store.transcript(&first.run.0).await.unwrap();
        assert_eq!(history.len(), 3);
        assert!(
            matches!(&history[1], Message::Assistant(a) if a.text() == first.text)
        );
        assert!(matches!(&history[2], Message::User(_)));
    }

    #[tokio::test(start_paused = true)]
    async fn the_session_deadline_closes_a_stalled_external_call() {
        use std::time::Duration;

        struct Silent(AtomicBool);

        #[async_trait]
        impl ExternalAgent for Silent {
            async fn run<'run>(
                &self,
                mut session: ExternalRunSession<'run>,
            ) -> Result<RunResult<'run>, StoreError> {
                session.tool_start("tool", "Read", json!({})).await;
                let stop = session
                    .wait_for_io(async {
                        self.0.store(true, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_secs(90)).await;
                    })
                    .await
                    .unwrap_err();
                session.finish(stop).await
            }
        }

        let store = heiko_store_sqlite::memory().await.unwrap();
        let backend = Arc::new(Silent(AtomicBool::new(false)));
        let agent = Agent::new(PanickingLlm)
            .model("fake-cli/default")
            .limits(
                crate::limits::Limits::default()
                    .timeout(Duration::from_secs(30)),
            )
            .with_external_resolver(Arc::new(StaticResolver {
                prefix: "fake-cli/",
                backend: backend.clone(),
            }));
        let run = agent.start("read", &store);
        // Keep SQLite's maintenance timers from advancing the paused
        // clock until the runtime actually waits for its next event.
        let clock = async {
            while !backend.0.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
            tokio::time::advance(Duration::from_secs(31)).await;
            std::future::pending::<()>().await
        };
        let out = tokio::select! {
            result = run.outcome() => result.unwrap(),
            () = clock => unreachable!(),
        };
        assert_eq!(out.stop, StopReason::Limit(LimitKind::Time));
        let history = store.transcript(&out.run.0).await.unwrap();
        let last = history.exchanges().next_back().unwrap();
        assert_eq!(last.kind(), heiko_store::ExchangeKind::Interrupted);
        let pair = last.calls().next().unwrap();
        assert_eq!(pair.call().id, "tool");
        assert!(pair.result().is_error);
    }

    #[tokio::test]
    async fn a_parallel_cli_batch_closes_only_after_the_last_result() {
        struct Parallel {
            cancel: bool,
        }
        #[async_trait]
        impl ExternalAgent for Parallel {
            async fn run<'run>(
                &self,
                mut session: ExternalRunSession<'run>,
            ) -> Result<RunResult<'run>, StoreError> {
                for id in ["a", "b", "a", "c"] {
                    session.tool_start(id, "Read", json!({"path":id})).await;
                }
                for id in ["unknown", "b", "b"] {
                    session
                        .tool_result(id, ToolOutput::text(id), false)
                        .await?;
                }
                assert!(session.has_active_turn());
                if self.cancel {
                    return session.finish(StopReason::Cancelled).await;
                }
                session
                    .tool_result("a", ToolOutput::text("a"), false)
                    .await?;
                assert!(session.has_active_turn());
                session
                    .tool_result("c", ToolOutput::text("c"), false)
                    .await?;
                assert!(!session.has_active_turn());
                session
                    .tool_result("a", ToolOutput::text("late"), false)
                    .await?;
                let usage = Usage {
                    input: 42,
                    output: 7,
                    ..Usage::default()
                };
                session.end_turn(usage, &StopReason::Stop).await?;
                session.finish(StopReason::Stop).await
            }
        }
        for cancel in [false, true] {
            let store = heiko_store_sqlite::memory().await.unwrap();
            let agent = Agent::new(PanickingLlm)
                .model("fake-cli/parallel")
                .with_external_resolver(Arc::new(StaticResolver {
                    prefix: "fake-cli/",
                    backend: Arc::new(Parallel { cancel }),
                }));
            let mut run = agent.start("files", &store);
            let events = run.events().collect::<Vec<_>>().await;
            let outcome = run.outcome().await.unwrap();
            let run = store.run(&outcome.run.0).await.unwrap().unwrap();
            assert_eq!(run.turns, 1);
            assert_eq!(
                (run.input_tokens, run.output_tokens),
                if cancel { (0, 0) } else { (42, 7) }
            );
            assert_eq!(outcome.usage.input as i64, run.input_tokens);
            assert_eq!(outcome.usage.output as i64, run.output_tokens);
            assert_eq!(
                events
                    .iter()
                    .filter(|e| matches!(e, RunEvent::TurnEnd { .. }))
                    .count(),
                1
            );
            let view = store.transcript(&outcome.run.0).await.unwrap();
            assert_eq!(view.exchanges().count(), 2);
            let turn = view.exchanges().next_back().unwrap();
            assert_eq!(
                turn.kind(),
                if cancel {
                    heiko_store::ExchangeKind::Interrupted
                } else {
                    heiko_store::ExchangeKind::Tools
                }
            );
            let completed = turn
                .calls()
                .map(|pair| {
                    assert_eq!(pair.call().id, pair.result().tool_call_id);
                    assert_eq!(
                        pair.result().content,
                        ToolOutput::text(if cancel && pair.call().id != "b" {
                            CANCELLED
                        } else {
                            &pair.call().id
                        })
                        .content
                    );
                    assert_eq!(
                        pair.result().is_error,
                        cancel && pair.call().id != "b"
                    );
                    pair.call().id.as_str()
                })
                .collect::<Vec<_>>();
            assert_eq!(completed, ["a", "b", "c"]);
            let ends = events
                .iter()
                .filter_map(|event| match event {
                    RunEvent::ToolEnd { call_id, .. } => Some(call_id.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(ends, ["b", "a", "c"]);
            assert_eq!(
                events
                    .iter()
                    .filter(|e| matches!(e, RunEvent::ToolStart { .. }))
                    .count(),
                3
            );
        }
    }
}
