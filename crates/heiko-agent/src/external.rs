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
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicI64, Ordering},
    },
};

use async_trait::async_trait;
use heiko_ai::{
    message::{
        AssistantBlock,
        AssistantMessage,
        Message,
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
use heiko_store::{Entry, Status, Store, StoreError, TurnUsage};
use serde_json::{Map, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{
    agent::Prompt,
    error::describe,
    event::{RunEvent, StopReason},
    limits::Limits,
    plugin::{Charged, FinishedRun, Reports, StopDecision},
    record::{Ending, RunRecord},
    runner::{ActivePlugin, CANCELLED, Clock, RunResult, turn_usage},
    tool::{RunId, ToolOutput},
};

/// An external agent runtime that drives a run end-to-end using its own
/// model calls and tool loop.
#[async_trait]
pub trait ExternalAgent: Send + Sync + 'static {
    /// Drives `session` from its initial input to completion.
    async fn run(
        &self,
        session: ExternalRunSession,
    ) -> Result<RunResult, StoreError>;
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
    turn: u32,
    blocks: Vec<AssistantBlock>,
    results: Vec<ToolResultMessage>,
    /// Tool calls emitted via `tool_start` that have not yet received
    /// `tool_end`, mapped from `call_id` to tool name.
    open_tools: HashMap<String, String>,
}

/// Managed session handle handed to an [`ExternalAgent`].
pub struct ExternalRunSession {
    pub(crate) run: RunId,
    pub(crate) parent: Option<RunId>,
    pub(crate) agent: Arc<str>,
    pub(crate) call: Option<Arc<str>>,
    pub(crate) model: String,
    pub(crate) instructions: Option<String>,
    pub(crate) reasoning: Option<ReasoningEffort>,
    pub(crate) input: UserContent,
    pub(crate) working_dir: Option<PathBuf>,
    pub(crate) resumed: bool,
    pub(crate) plugins: Vec<ActivePlugin>,
    pub(crate) limits: Limits,
    pub(crate) store: Store,
    pub(crate) record: RunRecord,
    pub(crate) events: Option<mpsc::Sender<RunEvent>>,
    pub(crate) steering: mpsc::UnboundedReceiver<Prompt>,
    pub(crate) cancel: CancellationToken,
    pub(crate) clock: Clock,
    pub(crate) history: Vec<Message>,
    pub(crate) prelude: Vec<Message>,
    pub(crate) with_input: Vec<Entry>,
    pub(crate) last_seq: Arc<AtomicI64>,
    pub(crate) reports: Reports,
    pub(crate) charged: Arc<Mutex<Charged>>,
    pub(crate) settings: Settings,
    begun: bool,
    turn: u32,
    taken: u32,
    continuations: u32,
    own: Usage,
    transcript: Vec<Message>,
    active: Option<ActiveTurn>,
}

impl ExternalRunSession {
    #[allow(
        clippy::too_many_arguments,
        reason = "internal constructor from run_task"
    )]
    pub(crate) fn new(
        run: RunId,
        parent: Option<RunId>,
        agent: Arc<str>,
        call: Option<Arc<str>>,
        model: String,
        instructions: Option<String>,
        reasoning: Option<ReasoningEffort>,
        input: UserContent,
        working_dir: Option<PathBuf>,
        resumed: bool,
        plugins: Vec<ActivePlugin>,
        limits: Limits,
        store: Store,
        record: RunRecord,
        events: Option<mpsc::Sender<RunEvent>>,
        steering: mpsc::UnboundedReceiver<Prompt>,
        cancel: CancellationToken,
        clock: Clock,
        history: Vec<Message>,
        prelude: Vec<Message>,
        with_input: Vec<Entry>,
        last_seq: Arc<AtomicI64>,
        reports: Reports,
        charged: Arc<Mutex<Charged>>,
        turns_before: u32,
        settings: Settings,
    ) -> Self {
        Self {
            run,
            parent,
            agent,
            call,
            model,
            instructions,
            reasoning,
            input,
            working_dir,
            resumed,
            plugins,
            limits,
            store,
            record,
            events,
            steering,
            cancel,
            clock,
            history,
            prelude,
            with_input,
            last_seq,
            reports,
            charged,
            settings,
            begun: false,
            turn: turns_before,
            taken: 0,
            continuations: 0,
            own: Usage::default(),
            transcript: Vec::new(),
            active: None,
        }
    }

    pub fn run_id(&self) -> &RunId {
        &self.run
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn instructions(&self) -> Option<&str> {
        self.instructions.as_deref()
    }

    pub fn reasoning(&self) -> Option<ReasoningEffort> {
        self.reasoning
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
        &self.cancel
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    pub fn turn_number(&self) -> u32 {
        self.turn
    }

    pub fn transcript(&self) -> &[Message] {
        &self.transcript
    }

    /// Emits [`RunEvent::RunStart`] and persists the initial user message
    /// (plus any prelude and `with_input` plugin entries).
    pub async fn begin(&mut self) -> Result<(), StoreError> {
        if self.begun {
            return Ok(());
        }
        self.begun = true;
        self.emit(RunEvent::RunStart {
            run: self.run.clone(),
            parent: self.parent.clone(),
            agent: self.agent.clone(),
            call: self.call.clone(),
        })
        .await;
        let started_at = (self.clock)();
        let first = Message::User(UserMessage {
            content: self.input.clone(),
            timestamp: started_at,
        });
        let mut start = std::mem::take(&mut self.prelude);
        start.push(first);
        let mut entries: Vec<Entry> = start.iter().map(message_entry).collect();
        entries.extend(std::mem::take(&mut self.with_input));
        self.persist_entries(entries, &Usage::default(), 0).await?;
        let mut transcript = std::mem::take(&mut self.history);
        transcript.extend(start);
        self.transcript = transcript;
        Ok(())
    }

    /// Loads previously persisted `Entry::Plugin` JSON records for `plugin`
    /// on this run (for example, an external CLI's session/conversation ID).
    pub async fn load_plugin_records(
        &mut self,
        plugin: &str,
    ) -> Result<Vec<Value>, StoreError> {
        let raw = self.store.records(&self.run.0, plugin).await?;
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
        let seq = self
            .store
            .append_charged(
                &self.run.0,
                &[Entry::Plugin {
                    plugin: plugin.to_owned(),
                    body: body.to_string(),
                }],
                TurnUsage::default(),
                &[],
            )
            .await?;
        self.last_seq.fetch_max(seq, Ordering::SeqCst);
        Ok(seq)
    }

    /// Starts a new turn, emitting [`RunEvent::TurnStart`].
    pub async fn start_turn(&mut self) {
        if self.active.is_some() {
            return;
        }
        self.turn += 1;
        self.taken += 1;
        let turn = self.turn;
        self.active = Some(ActiveTurn {
            turn,
            blocks: Vec::new(),
            results: Vec::new(),
            open_tools: HashMap::new(),
        });
        self.emit(RunEvent::TurnStart {
            run: self.run.clone(),
            turn,
        })
        .await;
    }

    /// Appends a streamed assistant text delta to the current turn.
    pub async fn text_delta(&mut self, delta: &str) {
        if delta.is_empty() {
            return;
        }
        self.start_turn().await;
        if let Some(active) = self.active.as_mut() {
            match active.blocks.last_mut() {
                Some(AssistantBlock::Text(text)) => text.text.push_str(delta),
                _ => active.blocks.push(AssistantBlock::Text(TextContent {
                    text: delta.to_owned(),
                    text_signature: None,
                })),
            }
        }
        self.emit(RunEvent::TextDelta {
            run: self.run.clone(),
            parent: self.parent.clone(),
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
        if let Some(active) = self.active.as_mut() {
            match active.blocks.last_mut() {
                Some(AssistantBlock::Thinking(thinking)) => {
                    thinking.thinking.push_str(delta);
                }
                _ => active.blocks.push(AssistantBlock::Thinking(
                    ThinkingContent {
                        thinking: delta.to_owned(),
                        thinking_signature: None,
                        redacted: Some(false),
                    },
                )),
            }
        }
        self.emit(RunEvent::ThinkingDelta {
            run: self.run.clone(),
            delta: delta.to_owned(),
        })
        .await;
    }

    /// Records the start of an external tool call and emits
    /// [`RunEvent::ToolStart`].
    pub async fn tool_start(&mut self, call_id: &str, tool: &str, args: Value) {
        self.start_turn().await;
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
        if let Some(active) = self.active.as_mut() {
            active
                .blocks
                .push(AssistantBlock::ToolCall(MessageToolCall {
                    id: call_id.to_owned(),
                    name: tool.to_owned(),
                    arguments,
                    arguments_error: None,
                }));
            active
                .open_tools
                .insert(call_id.to_owned(), tool.to_owned());
        }
        self.emit(RunEvent::ToolStart {
            run: self.run.clone(),
            call_id: call_id.to_owned(),
            tool: Arc::from(tool),
            args,
            parent: None,
        })
        .await;
    }

    /// Emits a live progress update for an in-flight external tool call.
    pub async fn tool_update(&mut self, call_id: &str, partial: ToolOutput) {
        self.emit(RunEvent::ToolUpdate {
            run: self.run.clone(),
            call_id: call_id.to_owned(),
            partial: Arc::new(partial),
            parent: None,
        })
        .await;
    }

    /// Records completion of an external tool call and emits
    /// [`RunEvent::ToolEnd`].
    pub async fn tool_end(
        &mut self,
        call_id: &str,
        tool: &str,
        output: ToolOutput,
        is_error: bool,
    ) {
        let resolved_tool = self
            .active
            .as_mut()
            .and_then(|active| active.open_tools.remove(call_id))
            .unwrap_or_else(|| tool.to_owned());
        let result_msg = ToolResultMessage {
            tool_call_id: call_id.to_owned(),
            tool_name: resolved_tool,
            content: output.content.clone(),
            details: output.details.clone(),
            meter: None,
            is_error,
            timestamp: (self.clock)(),
        };
        if let Some(active) = self.active.as_mut() {
            active.results.push(result_msg);
        }
        self.emit(RunEvent::ToolEnd {
            run: self.run.clone(),
            call_id: call_id.to_owned(),
            output: Arc::new(output),
            is_error,
            parent: None,
        })
        .await;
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
        stop_reason: MessageStop,
        error_message: Option<String>,
    ) -> Result<(), StoreError> {
        let Some(mut active) = self.active.take() else {
            return Ok(());
        };
        // Guarantee every started tool call has a matching ToolEnd and
        // ToolResultMessage so the transcript and UI stay balanced.
        let dangling: Vec<(String, String)> =
            active.open_tools.drain().collect();
        for (call_id, tool_name) in dangling {
            let output = ToolOutput::text(CANCELLED);
            active.results.push(ToolResultMessage {
                tool_call_id: call_id.clone(),
                tool_name,
                content: output.content.clone(),
                details: None,
                meter: None,
                is_error: true,
                timestamp: (self.clock)(),
            });
            self.emit(RunEvent::ToolEnd {
                run: self.run.clone(),
                call_id,
                output: Arc::new(output),
                is_error: true,
                parent: None,
            })
            .await;
        }
        let mut new_messages = Vec::new();
        if !active.blocks.is_empty() || error_message.is_some() {
            let assistant = AssistantMessage {
                content: active.blocks,
                model: self.model.clone(),
                response_id: None,
                usage: usage.clone(),
                stop_reason,
                error_message,
                timestamp: (self.clock)(),
            };
            new_messages.push(Message::Assistant(assistant));
        }
        new_messages
            .extend(active.results.into_iter().map(Message::ToolResult));
        self.own += &usage;
        let entries: Vec<Entry> =
            new_messages.iter().map(message_entry).collect();
        self.persist_entries(entries, &usage, 1).await?;
        self.transcript.extend(new_messages);
        self.emit(RunEvent::TurnEnd {
            run: self.run.clone(),
            turn: active.turn,
            usage,
        })
        .await;
        Ok(())
    }

    /// Drains one queued steering message from the user, if any, persisting
    /// it to the store and emitting [`RunEvent::Steered`].
    pub async fn next_steer(&mut self) -> Result<Option<Prompt>, StoreError> {
        let Ok(prompt) = self.steering.try_recv() else {
            return Ok(None);
        };
        let content =
            Prompt::content(vec![prompt.text.clone()], prompt.images.clone());
        let message = Message::User(UserMessage {
            content,
            timestamp: (self.clock)(),
        });
        self.persist_entries(
            vec![message_entry(&message)],
            &Usage::default(),
            0,
        )
        .await?;
        self.transcript.push(message);
        self.emit(RunEvent::Steered {
            run: self.run.clone(),
            text: prompt.text.clone(),
            request: prompt.request.clone(),
        })
        .await;
        Ok(Some(prompt))
    }

    /// Offers the stop to registered plugins (`PluginRun::before_stop`).
    /// If a plugin requests continuation, persists its continuation message,
    /// emits [`RunEvent::Continued`], and returns the prompt text to send.
    pub async fn check_before_stop(
        &mut self,
    ) -> Result<Option<String>, StoreError> {
        let last_assistant = self
            .transcript
            .iter()
            .rev()
            .find_map(|msg| match msg {
                Message::Assistant(a) => Some(a.clone()),
                _ => None,
            })
            .unwrap_or_else(|| AssistantMessage {
                content: Vec::new(),
                model: self.model.clone(),
                response_id: None,
                usage: Usage::default(),
                stop_reason: MessageStop::Stop,
                error_message: None,
                timestamp: (self.clock)(),
            });
        let mut continued: Option<(Arc<str>, String)> = None;
        let mut failures: Vec<(Arc<str>, String)> = Vec::new();
        for plugin in &mut self.plugins {
            match plugin.run.before_stop(&last_assistant, &plugin.ctx).await {
                Ok(StopDecision::Stop) => {}
                Ok(StopDecision::Continue(message)) => {
                    continued = Some((plugin.ctx.plugin().into(), message));
                    break;
                }
                Err(error) => failures
                    .push((plugin.ctx.plugin().into(), describe(&error))),
            }
        }
        for (plugin, message) in failures {
            self.emit(RunEvent::PluginError {
                run: self.run.clone(),
                plugin,
                message,
            })
            .await;
        }
        let Some((by, text)) = continued else {
            return Ok(None);
        };
        self.continuations += 1;
        let message = Message::User(UserMessage {
            content: UserContent::Text(text.clone()),
            timestamp: (self.clock)(),
        });
        self.persist_entries(
            vec![message_entry(&message)],
            &Usage::default(),
            0,
        )
        .await?;
        self.transcript.push(message);
        self.emit(RunEvent::Continued {
            run: self.run.clone(),
            plugin: by,
            message: text.clone(),
        })
        .await;
        Ok(Some(text))
    }

    /// Finishes the run: flushes any active turn, records the ending in the
    /// store, emits [`RunEvent::RunEnd`], runs every plugin's `finish`, and
    /// returns the [`RunResult`].
    pub async fn finish(
        mut self,
        stop: StopReason,
    ) -> Result<RunResult, StoreError> {
        if !self.begun {
            self.begin().await?;
        }
        if self.active.is_some() {
            let (msg_stop, msg_err) = match &stop {
                StopReason::Cancelled => (MessageStop::Aborted, None),
                StopReason::Error(err) => {
                    (MessageStop::Error, Some(err.clone()))
                }
                _ => (MessageStop::Stop, None),
            };
            self.end_turn(Usage::default(), msg_stop, msg_err).await?;
        }
        let total = self.total();
        let text = last_text(&self.transcript);
        let (status, error) = match &stop {
            StopReason::Stop => (Status::Done, None),
            StopReason::Limit(_) => (Status::Limit, None),
            StopReason::Cancelled => (Status::Cancelled, None),
            StopReason::Error(message) => {
                (Status::Failed, Some(message.as_str()))
            }
        };
        self.save_charged().await?;
        self.record
            .end(Ending {
                status,
                result: Some(text.clone()),
                error: error.map(str::to_owned),
            })
            .await?;
        self.emit(RunEvent::RunEnd {
            run: self.run.clone(),
            parent: self.parent.clone(),
            stop: stop.clone(),
            cost: total.cost.total,
        })
        .await;
        let finished = FinishedRun {
            transcript: &self.transcript,
            stop: &stop,
            usage: &total,
            text: &text,
        };
        for plugin in &mut self.plugins {
            plugin.run.finish(&finished, &plugin.ctx).await;
        }
        let _ = self.save_charged().await;
        let finish_reports =
            std::mem::take(&mut *self.reports.lock().expect("not poisoned"));
        let usage = self.total();
        Ok(RunResult {
            transcript: self.transcript,
            stop,
            usage,
            text,
            last_seq: self.last_seq.load(Ordering::SeqCst),
            request: self.settings,
            finish_reports,
        })
    }

    fn total(&self) -> Usage {
        let mut total = self.own.clone();
        total += &self.charged.lock().expect("not poisoned").total;
        total
    }

    async fn persist_entries(
        &mut self,
        entries: Vec<Entry>,
        usage: &Usage,
        turns: u32,
    ) -> Result<(), StoreError> {
        let mut combined = usage.clone();
        let (unsaved, by) =
            self.charged.lock().expect("not poisoned").take_unsaved();
        combined += &unsaved;
        let plugins: Vec<(Arc<str>, TurnUsage)> = by
            .iter()
            .map(|(plugin, u)| (plugin.clone(), turn_usage(u, 0)))
            .collect();
        let plugin_refs: Vec<(&str, TurnUsage)> =
            plugins.iter().map(|(p, u)| (&**p, *u)).collect();
        let tu = turn_usage(&combined, turns);
        if entries.is_empty()
            && turns == 0
            && combined == Usage::default()
            && plugin_refs.is_empty()
        {
            return Ok(());
        }
        match self
            .store
            .append_charged(&self.run.0, &entries, tu, &plugin_refs)
            .await
        {
            Ok(last) => {
                self.last_seq.fetch_max(last, Ordering::SeqCst);
                Ok(())
            }
            Err(error) => {
                self.charged
                    .lock()
                    .expect("not poisoned")
                    .untake(&unsaved, by);
                Err(error)
            }
        }
    }

    async fn save_charged(&mut self) -> Result<(), StoreError> {
        let unsaved = {
            let charged = self.charged.lock().expect("not poisoned");
            charged.unsaved != Usage::default()
                || !charged.unsaved_by.is_empty()
        };
        if !unsaved {
            return Ok(());
        }
        self.persist_entries(Vec::new(), &Usage::default(), 0).await
    }

    async fn flush_reports(&mut self) {
        let reports =
            std::mem::take(&mut *self.reports.lock().expect("not poisoned"));
        for (plugin, body) in reports {
            self.send_event(RunEvent::PluginReport {
                run: self.run.clone(),
                plugin,
                body,
            })
            .await;
        }
    }

    async fn send_event(&mut self, event: RunEvent) {
        if let Some(tx) = &self.events {
            let _ = tx.send(event).await;
        }
    }

    async fn emit(&mut self, event: RunEvent) {
        self.flush_reports().await;
        for plugin in &mut self.plugins {
            plugin.run.on_event(&event, &plugin.ctx).await;
        }
        self.flush_reports().await;
        self.send_event(event).await;
    }
}

fn message_entry(message: &Message) -> Entry {
    let role = match message {
        Message::User(_) => "user",
        Message::Assistant(_) => "assistant",
        Message::ToolResult(_) => "toolResult",
    };
    Entry::Message {
        role: role.to_owned(),
        body: serde_json::to_string(message).expect("message serializes"),
    }
}

fn last_text(transcript: &[Message]) -> String {
    transcript
        .iter()
        .rev()
        .find_map(|message| match message {
            Message::Assistant(assistant) => Some(assistant.text()),
            _ => None,
        })
        .unwrap_or_default()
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
        async fn run(
            &self,
            mut session: ExternalRunSession,
        ) -> Result<RunResult, StoreError> {
            session.begin().await?;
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
                .tool_end(
                    "call-1",
                    "Read",
                    ToolOutput::text("hello world"),
                    false,
                )
                .await;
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
            session.end_turn(usage, MessageStop::Stop, None).await?;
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
    }
}
