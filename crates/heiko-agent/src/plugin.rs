//! Plugins: extensions an agent gets from other crates
//! (`docs/reference/plugins.md`).
//!
//! A [`Plugin`] is shared by every run of an agent. It adds tools, and
//! for each run it prepares a [`RunPlan`] and returns a [`PluginRun`]
//! that holds that run's state. The loop calls a run's plugins one at a
//! time, in registration order, so a `PluginRun` needs no locks.
//!
//! The seams follow the WebSocket delta rule: a run's settings change
//! in [`Plugin::start`], before its session opens. The one exception is
//! [`PluginRun::before_request`], which may change the reasoning effort;
//! every change costs the next request a full, uncached resend.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use heiko_ai::{
    call::End,
    llm::{EventStream, Llm, LlmError, LlmSession},
    message::{AssistantMessage, InputSource, Message, Timestamp, Usage},
    responses::request::{ReasoningEffort, Settings},
    retry::{AttemptBudget, RetryPolicy},
};
use heiko_store::{Entry, Store, StoreError, TurnUsage};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

pub use crate::error::PluginError;
use crate::{
    event::{RunEvent, StopReason},
    runner::{Clock, respond},
    tool::{AgentTool, RunId, ToolOutput, ToolSource},
    validation::ArgumentSchema,
};

/// The record `body` holds, when it reads as `R`. One that does not is
/// skipped, and said once per plugin: a record the plugin can no longer
/// read must not stop a run.
pub fn read_record<R: serde::de::DeserializeOwned>(
    plugin: &str,
    body: &Value,
) -> Option<R> {
    match serde_json::from_value(body.clone()) {
        Ok(record) => Some(record),
        Err(error) => {
            static LOGGED: Mutex<std::collections::BTreeSet<String>> =
                Mutex::new(std::collections::BTreeSet::new());
            if LOGGED
                .lock()
                .expect("not poisoned")
                .insert(plugin.to_owned())
            {
                eprintln!("{plugin}: skipped a record it cannot read: {error}");
            }
            None
        }
    }
}

/// The records among `bodies` that read as `R`, in order
/// ([`read_record`]).
pub fn read_records<R: serde::de::DeserializeOwned>(
    plugin: &str,
    bodies: &[Value],
) -> Vec<R> {
    bodies
        .iter()
        .filter_map(|body| read_record(plugin, body))
        .collect()
}

/// A tool call as plugins see it.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub args: Value,
    /// For a nested call (`ToolCtx::call`), the id of the call that made
    /// it. Nested calls never reach the transcript, so a plugin that
    /// keeps a ledger of the transcript's calls skips them.
    pub parent: Option<String>,
}

/// Whether a tool call may run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow,
    /// Refuses the call; the reason becomes the error result the model
    /// sees.
    Block(String),
}

/// An extension of an agent. Added with `Agent::plugin`.
#[async_trait]
pub trait Plugin: Send + Sync + 'static {
    /// Names the plugin in events, errors and stored records.
    fn name(&self) -> &str;

    /// Tools the plugin adds to the agent. Read once, by `Agent::plugin`.
    fn tools(&self) -> Vec<Arc<dyn AgentTool>> {
        Vec::new()
    }

    /// Tools resolved by name when a tool calls them, which may come and
    /// go while runs go on: an MCP server's. They are never declared to
    /// the model. Read once, by `Agent::plugin`.
    fn tool_source(&self) -> Option<Arc<dyn ToolSource>> {
        None
    }

    /// Prepares one run and returns the plugin's state for it.
    ///
    /// Runs before the run opens its session, in registration order, so
    /// a later plugin sees what an earlier one set in `plan`. An error
    /// fails the run with `AgentError::Plugin`.
    async fn start(
        &self,
        plan: &mut RunPlan,
        ctx: &PluginCtx,
    ) -> Result<Box<dyn PluginRun>, PluginError> {
        let _ = (plan, ctx);
        Ok(Box::new(()))
    }

    /// Prepares the plugin's part in an idle compaction of a run
    /// ([`Trigger::Idle`], [`crate::agent::Resumed::compact_idle`]): no
    /// input, no turn, and the settings the run's last request went
    /// with, which nothing changes. The run's transcript is offered for
    /// a rewrite, and every plugin taking part hears of one. `None`, the
    /// default, keeps the plugin out: one that rewrites an idle run, or
    /// keeps what a rewrite drops, takes part.
    async fn start_idle(
        &self,
        plan: &RunPlan,
        ctx: &PluginCtx,
    ) -> Result<Option<Box<dyn PluginRun>>, PluginError> {
        let _ = (plan, ctx);
        Ok(None)
    }
}

/// A plugin's part in one run. Every method does nothing by default.
#[async_trait]
pub trait PluginRun: Send {
    /// Runs before a tool call, after its arguments were validated. May
    /// change the arguments, which are then validated again, or block
    /// the call; the reason becomes the result the model sees. An error
    /// blocks the call too. The first plugin that blocks wins.
    async fn before_tool(
        &mut self,
        call: &mut ToolCall,
        ctx: &PluginCtx,
    ) -> Result<Decision, PluginError> {
        let _ = (call, ctx);
        Ok(Decision::Allow)
    }

    /// Runs after a tool call, with whether it failed and what the model
    /// had seen when it made the call, and may change its output. An
    /// error is reported as `RunEvent::PluginError`, and the output goes
    /// on as the plugin left it.
    async fn after_tool_result(
        &mut self,
        view: &ToolResultView<'_>,
        output: &mut ToolOutput,
        ctx: &PluginCtx,
    ) -> Result<(), PluginError> {
        let _ = (view, output, ctx);
        Ok(())
    }

    /// Sees every run event, in order.
    async fn on_event(&mut self, event: &RunEvent, ctx: &PluginCtx) {
        let _ = (event, ctx);
    }

    /// Runs before each turn's request, retries and overflow retries
    /// excepted, and may adjust the request settings (such as reasoning
    /// effort) for it and the requests after it. The first plugin that
    /// returns a patch wins. An error is reported as
    /// `RunEvent::PluginError` and changes nothing.
    async fn before_request(
        &mut self,
        view: &RequestView<'_>,
        ctx: &PluginCtx,
    ) -> Result<Option<RequestPatch>, PluginError> {
        let _ = (view, ctx);
        Ok(None)
    }

    /// Offered the transcript between turns, and when a request failed
    /// because the context overflowed. A [`Rewrite`] replaces the working
    /// transcript: the loop checks it, stores it, and sends the next
    /// request in full. The first plugin that rewrites wins; on an
    /// overflow, the request is then retried once. An error is reported
    /// as `RunEvent::PluginError` and counts as no rewrite; on an
    /// overflow that nobody rewrote, it joins the run's error.
    async fn rewrite_context(
        &mut self,
        view: &ContextView<'_>,
        ctx: &PluginCtx,
    ) -> Result<Option<Rewrite>, PluginError> {
        let _ = (view, ctx);
        Ok(None)
    }

    /// Runs, for every plugin, once a rewrite from any plugin replaced the
    /// working transcript, with the transcript it replaced: the last
    /// chance to keep what the rewrite dropped, before the next request.
    /// An error is reported as `RunEvent::PluginError`.
    async fn rewritten(
        &mut self,
        replaced: &[Message],
        rewrite: &Rewrite,
        ctx: &PluginCtx,
    ) -> Result<(), PluginError> {
        let _ = (replaced, rewrite, ctx);
        Ok(())
    }

    /// Runs when the model answered with no tool calls and the run would
    /// stop. [`StopDecision::Continue`] adds its text as a user message
    /// and runs another turn, up to `Limits::max_continuations` times per
    /// run. The first plugin that continues wins. An error is reported
    /// as `RunEvent::PluginError` and counts as `Stop`.
    async fn before_stop(
        &mut self,
        message: &AssistantMessage,
        ctx: &PluginCtx,
    ) -> Result<StopDecision, PluginError> {
        let _ = (message, ctx);
        Ok(StopDecision::Stop)
    }

    /// Runs once the run has ended and its outcome is stored, before the
    /// outcome is returned.
    async fn finish(&mut self, run: &FinishedRun<'_>, ctx: &PluginCtx) {
        let _ = (run, ctx);
    }
}

/// The part in a run of a plugin that keeps no state per run.
#[async_trait]
impl PluginRun for () {}

/// What [`PluginRun::rewrite_context`] is offered.
#[derive(Debug, Clone, Copy)]
pub struct ContextView<'a> {
    pub transcript: &'a heiko_store::Transcript,
    /// The loop's estimate of the transcript's size
    /// (`docs/reference/compaction.md`, "Token estimate").
    pub tokens: u64,
    /// The model's context window, when the model registry knows it.
    pub window: Option<u64>,
    pub trigger: Trigger,
    /// The turn that just ended, or that overflowed.
    pub turn: u32,
    /// The run's own conversation, to ask the model in: a request there
    /// goes on the run's connection with its instructions, tools and
    /// effort, so the part of its input the transcript starts with reads
    /// the prompt cache. A summary of the transcript asked this way
    /// costs a fraction of one asked in a session of its own.
    pub conversation: &'a dyn Conversation,
}

/// The run's own conversation, offered with [`ContextView`].
#[async_trait]
pub trait Conversation: Send + Sync {
    /// Asks the model once for the response to `input`, as a turn of the
    /// run would, without storing anything: the run's retry policy, its
    /// cancellation, every attempt's usage charged to the run as
    /// `ctx`'s plugin's. As [`PluginCtx::ask`], the final response can
    /// still be a failed one.
    async fn ask(
        &self,
        input: &[Message],
        ctx: &PluginCtx,
    ) -> Result<AssistantMessage, AskError>;
}

impl std::fmt::Debug for dyn Conversation + '_ {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Conversation")
    }
}

/// What [`PluginRun::after_tool_result`] is offered.
#[derive(Debug, Clone, Copy)]
pub struct ToolResultView<'a> {
    pub call: &'a ToolCall,
    /// Whether the call failed; its output is then the error.
    pub is_error: bool,
    /// The working transcript before the turn that made the call.
    pub transcript: &'a [Message],
    /// The assistant message that made the call.
    pub message: &'a AssistantMessage,
}

/// What [`PluginRun::before_request`] is offered.
#[derive(Debug, Clone, Copy)]
pub struct RequestView<'a> {
    /// The transcript about to be sent.
    pub transcript: &'a [Message],
    pub model: &'a str,
    /// The effort the request would go out with; `None` leaves it to
    /// the model.
    pub effort: Option<ReasoningEffort>,
    /// The turn the request is for.
    pub turn: u32,
}

/// Per-turn request adjustments returned by [`PluginRun::before_request`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequestPatch {
    /// When `Some(effort)`, updates the session's reasoning effort to
    /// `effort` (`Some(None)` resets back to the model's default).
    pub reasoning: Option<Option<ReasoningEffort>>,
}

impl RequestPatch {
    /// Sets the session's reasoning effort to `effort`.
    pub fn reasoning(effort: ReasoningEffort) -> Self {
        Self {
            reasoning: Some(Some(effort)),
        }
    }

    /// Resets the session's reasoning effort back to the model's default.
    pub fn default_reasoning() -> Self {
        Self {
            reasoning: Some(None),
        }
    }
}

pub use heiko_store::{Slot, Trigger};

/// A new working transcript, from [`PluginRun::rewrite_context`].
///
/// The loop rejects a rewrite, as a `PluginError`, unless it is not
/// empty, ends with the message the transcript ends with (the one the
/// next request answers), and keeps every tool call paired with its
/// result.
#[derive(Debug, Clone, PartialEq)]
pub struct Rewrite {
    /// Select original messages in order and insert only new or changed rows.
    pub slots: Vec<Slot>,
    /// Whether the rewrite drops conversation from the context: a
    /// summary, or lines standing for older messages. Pruning, which
    /// keeps the conversation and cuts tool output, does not. A plugin
    /// that keeps what a conversation said (memory) saves it before a
    /// rewrite that drops it.
    pub drops_conversation: bool,
    /// Stored with the rewrite. A resumed session gets it back from
    /// [`RunPlan::last_rewrite`] when the rewrite is the latest.
    pub details: Value,
}

fn problem(error: heiko_store::StoreError) -> String {
    match error {
        heiko_store::StoreError::CorruptHistory(problem) => problem,
        other => other.to_string(),
    }
}

impl Rewrite {
    /// Preview a plugin edit, for example to offer it to the next plugin.
    pub fn apply_to(
        &self,
        before: &heiko_store::Transcript,
    ) -> Result<heiko_store::Transcript, String> {
        Ok(self.projection(before).map_err(problem)?.materialize(None))
    }

    pub(crate) fn projection<'a>(
        &'a self,
        before: &'a heiko_store::Transcript,
    ) -> Result<heiko_store::Projection<'a>, StoreError> {
        let Some(last) = self.slots.last() else {
            return Err(StoreError::CorruptHistory("it is empty".into()));
        };
        if !matches!(last, Slot::Keep(i) if before.len().checked_sub(1)==Some(*i))
        {
            return Err(StoreError::CorruptHistory(
                "it does not end with the transcript's last message".into(),
            ));
        }
        before.projection(&self.slots)
    }

    /// Compose a cascade of plugin edits while retaining original row IDs.
    pub fn after(mut self, previous: Self) -> Result<Self, String> {
        self.slots = heiko_store::project(
            &self.slots,
            previous.slots.into_iter(),
            |message| Slot::insert(message.clone()),
        )
        .map_err(|e| e.to_string())?;
        self.drops_conversation |= previous.drops_conversation;
        Ok(self)
    }
}

/// Whether a run may stop. See [`PluginRun::before_stop`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopDecision {
    Stop,
    /// Runs another turn, with this text as the user's message.
    Continue(String),
}

/// A run as it ended, for [`PluginRun::finish`].
#[derive(Debug, Clone, Copy)]
pub struct FinishedRun<'a> {
    pub transcript: &'a [Message],
    pub stop: &'a StopReason,
    /// The run's usage, including its plugins.
    pub usage: &'a Usage,
    /// The last assistant text committed by this start, empty if it produced none.
    pub text: &'a str,
}

/// What a run starts with. Plugins may change it in [`Plugin::start`];
/// nothing changes it once the run's session is open.
#[derive(Clone)]
pub struct RunPlan {
    pub(crate) traces: Option<crate::context_mirror::TraceWriter>,
    pub(crate) input: String,
    pub(crate) source: InputSource,
    /// The images sent with the input, which follow it in the run's
    /// first user message.
    pub images: Vec<heiko_ai::message::ImageContent>,
    /// Texts put before the input, in the run's first user message, in
    /// order. Unlike the instructions, they differ from run to run
    /// without costing the prompt cache the instructions.
    pub context: Vec<String>,
    pub instructions: Option<String>,
    pub reasoning: Option<ReasoningEffort>,
    model: String,
    records: Vec<Value>,
    last_rewrite: Option<Value>,
    inherited_tokens: u64,
    tools: Vec<Arc<dyn AgentTool>>,
    /// Per tool: the plugin that added it, and its schema once compiled.
    owners: Vec<PlanTool>,
    /// The plugin being started, which owns the tools it adds.
    starting: Option<usize>,
    /// Records stored in the same write as the run's input, by the index
    /// of the plugin that keeps them ([`Self::record_with_input`]).
    with_input: Vec<(usize, Value)>,
}

/// What the loop keeps of a [`RunPlan`] tool besides the tool.
#[derive(Clone)]
pub(crate) struct PlanTool {
    /// The index of the plugin that added it, among the agent's plugins.
    pub owner: Option<usize>,
    pub schema: Option<Arc<ArgumentSchema>>,
}

impl std::fmt::Debug for RunPlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunPlan")
            .field("input", &self.input)
            .field("context", &self.context)
            .field("instructions", &self.instructions)
            .field("reasoning", &self.reasoning)
            .field("model", &self.model)
            .field(
                "tools",
                &self
                    .tools
                    .iter()
                    .map(|tool| tool.name())
                    .collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl RunPlan {
    /// Write inference traces within this session, independently of checkout access.
    pub fn trace_writer(&self) -> Option<crate::context_mirror::TraceWriter> {
        self.traces.clone()
    }

    /// The task after any preceding startup plugins have run.
    pub fn input(&self) -> &str {
        &self.input
    }

    /// A generated task cannot speak for a person. Non-person inputs keep
    /// their existing attribution, including any inbox event card.
    pub fn replace_input(&mut self, text: String) {
        if self.source == InputSource::Person && self.input != text {
            self.source = InputSource::Heiko;
        }
        self.input = text;
    }

    pub(crate) fn new(
        prompt: crate::agent::Prompt,
        instructions: Option<String>,
        reasoning: Option<ReasoningEffort>,
        model: String,
    ) -> Self {
        Self {
            input: prompt.text,
            source: prompt.source,
            images: prompt.images,
            context: Vec::new(),
            traces: None,
            instructions,
            reasoning,
            model,
            records: Vec::new(),
            last_rewrite: None,
            inherited_tokens: 0,
            tools: Vec::new(),
            owners: Vec::new(),
            starting: None,
            with_input: Vec::new(),
        }
    }

    /// The instruction block and its receipt become durable with the same input.
    /// If another plugin rejects startup, a retry must still add this block.
    pub fn add_tool_instructions(
        &mut self,
        text: impl AsRef<str> + Into<String>,
    ) {
        let digest = context_digest(text.as_ref());
        if InstructionReceipt::latest(self.records())
            == Some(InstructionReceipt::Context(&digest))
        {
            return;
        }
        self.context.push(text.into());
        self.record_with_input(serde_json::json!(InstructionReceipt::Context(
            &digest
        )));
    }

    /// Stores `record` as the plugin being started's in the same write as
    /// the run's input, so no heiko closing stores the input without it:
    /// what has to hold from the run's first entry on, as where it works.
    pub fn record_with_input(&mut self, record: Value) {
        if let Some(plugin) = self.starting {
            self.with_input.push((plugin, record));
        }
    }

    /// The records [`Self::record_with_input`] kept, by plugin index.
    pub(crate) fn take_with_input(&mut self) -> Vec<(usize, Value)> {
        std::mem::take(&mut self.with_input)
    }

    /// Adds a tool for this run only, as heiko-mcp adds the servers' direct
    /// tools. The tool counts as the plugin's being started: its calls
    /// get that plugin's context. A tool of the same name already in the
    /// plan is replaced, in its place. A `Nested` tool is callable from
    /// tools and not declared; any other is declared. The run's tools
    /// are fixed once its session opens.
    pub fn add_tool(&mut self, tool: Arc<dyn AgentTool>) {
        let owner = self.starting;
        self.push_tool(tool, owner, None);
    }

    /// The run's tools: the agent's, then the ones plugins added so far.
    pub fn tools(&self) -> &[Arc<dyn AgentTool>] {
        &self.tools
    }

    /// Converts every [`Exposure::Direct`] tool currently in the plan to
    /// [`Exposure::Nested`], except any tool named in `keep_direct`,
    /// keeping its owning plugin and compiled schema intact so it
    /// remains callable from tools (`codemode`) without being declared
    /// in `Settings::tools`.
    pub fn nest_direct_tools_except(&mut self, keep_direct: &[String]) {
        for tool in &mut self.tools {
            if tool.exposure() == crate::tool::Exposure::Direct
                && !tool.whole()
                && !keep_direct.iter().any(|name| name == tool.name())
            {
                *tool = crate::tool::with_exposure(
                    Arc::clone(tool),
                    crate::tool::Exposure::Nested,
                );
            }
        }
    }

    pub(crate) fn push_tool(
        &mut self,
        tool: Arc<dyn AgentTool>,
        owner: Option<usize>,
        schema: Option<Arc<ArgumentSchema>>,
    ) {
        let entry = PlanTool { owner, schema };
        match self.tools.iter().position(|t| t.name() == tool.name()) {
            Some(at) => {
                self.tools[at] = tool;
                self.owners[at] = entry;
            }
            None => {
                self.tools.push(tool);
                self.owners.push(entry);
            }
        }
    }

    /// The plan's tools with what the loop keeps of each.
    pub(crate) fn take_tools(&mut self) -> Vec<(Arc<dyn AgentTool>, PlanTool)> {
        std::mem::take(&mut self.tools)
            .into_iter()
            .zip(std::mem::take(&mut self.owners))
            .collect()
    }

    pub(crate) fn set_starting(&mut self, plugin: Option<usize>) {
        self.starting = plugin;
    }

    /// The model the run asks.
    pub fn model(&self) -> &str {
        &self.model
    }

    /// The run's requested reasoning effort, if one was configured.
    pub fn reasoning(&self) -> Option<ReasoningEffort> {
        self.reasoning
    }

    /// This plugin's records in this session, oldest first.
    pub fn records(&self) -> &[Value] {
        &self.records
    }

    /// The last context rewrite, when it belongs to this plugin.
    pub fn last_rewrite(&self) -> Option<&Value> {
        self.last_rewrite.as_ref()
    }

    /// Estimated tokens in the session before this prompt, zero on first use.
    pub fn inherited_tokens(&self) -> u64 {
        self.inherited_tokens
    }

    pub(crate) fn set_inherited_tokens(&mut self, tokens: u64) {
        self.inherited_tokens = tokens;
    }

    pub(crate) fn set_records(&mut self, records: Vec<Value>) {
        self.records = records;
    }

    pub(crate) fn set_last_rewrite(&mut self, details: Option<Value>) {
        self.last_rewrite = details;
    }
}

/// Usage that plugins charged to a run.
#[derive(Debug, Default)]
pub(crate) struct Charged {
    /// Everything charged, which counts toward the run's limits.
    pub total: Usage,
    /// What the store does not have yet; the loop writes it with the
    /// next turn.
    pub unsaved: Usage,
    /// [`Self::unsaved`] by plugin, in the order each first charged.
    pub unsaved_by: Vec<(Arc<str>, Usage)>,
    /// Charges the run has not emitted as [`RunEvent::PluginCharged`]
    /// yet.
    pub unreported: Vec<(Arc<str>, Usage)>,
}

impl Charged {
    pub(crate) fn including(&self, own: &Usage) -> Usage {
        let mut total = own.clone();
        total += &self.total;
        total
    }

    fn add(&mut self, plugin: &Arc<str>, usage: &Usage) {
        self.total += usage;
        self.unsaved += usage;
        add_to(&mut self.unsaved_by, plugin, usage);
        self.unreported.push((plugin.clone(), usage.clone()));
    }

    /// What the store does not have yet, in all and by plugin, taken to
    /// be written.
    pub(crate) fn take_unsaved(&mut self) -> (Usage, Vec<(Arc<str>, Usage)>) {
        (
            std::mem::take(&mut self.unsaved),
            std::mem::take(&mut self.unsaved_by),
        )
    }

    /// Whether anything charged is not in the store yet.
    pub(crate) fn has_unsaved(&self) -> bool {
        self.unsaved != Usage::default() || !self.unsaved_by.is_empty()
    }

    /// Puts back what [`Self::take_unsaved`] took, when it could not be
    /// written, for the next write. What it took was charged before
    /// anything charged since, so it goes first.
    pub(crate) fn untake(&mut self, all: &Usage, by: Vec<(Arc<str>, Usage)>) {
        self.unsaved += all;
        let since = std::mem::replace(&mut self.unsaved_by, by);
        for (plugin, usage) in since {
            add_to(&mut self.unsaved_by, &plugin, &usage);
        }
    }
}

fn add_to(
    lines: &mut Vec<(Arc<str>, Usage)>,
    plugin: &Arc<str>,
    usage: &Usage,
) {
    match lines.iter_mut().find(|(name, _)| name == plugin) {
        Some((_, line)) => *line += usage,
        None => lines.push((plugin.clone(), usage.clone())),
    }
}

/// What a plugin can reach during a run.
#[derive(Clone)]
pub struct PluginCtx {
    pub run: RunId,
    pub agent: Arc<str>,
    /// The run's cancellation token. A plugin's own model calls must
    /// observe it.
    pub cancel: CancellationToken,
    /// The agent's model provider, for side requests. Each session a
    /// plugin opens has its own lane.
    pub llm: Arc<dyn Llm>,
    plugin: Arc<str>,
    store: Store,
    charged: Arc<Mutex<Charged>>,
    clock: Clock,
    retry: RetryPolicy,
    reports: Reports,
}

/// Reports plugins made that the run has not emitted yet.
pub(crate) type Reports = Arc<Mutex<Vec<(Arc<str>, Value)>>>;

impl std::fmt::Debug for PluginCtx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginCtx")
            .field("run", &self.run)
            .field("plugin", &self.plugin)
            .finish_non_exhaustive()
    }
}

/// The parts of a run every plugin context shares.
#[derive(Clone)]
pub(crate) struct RunShared {
    pub run: RunId,
    pub agent: Arc<str>,
    pub cancel: CancellationToken,
    pub llm: Arc<dyn Llm>,
    pub store: Store,
    pub charged: Arc<Mutex<Charged>>,
    pub clock: Clock,
    pub retry: RetryPolicy,
    pub reports: Reports,
}

impl RunShared {
    pub(crate) fn ctx(&self, plugin: &str) -> PluginCtx {
        PluginCtx {
            run: self.run.clone(),
            agent: self.agent.clone(),
            cancel: self.cancel.clone(),
            llm: self.llm.clone(),
            plugin: plugin.into(),
            store: self.store.clone(),
            charged: self.charged.clone(),
            clock: self.clock.clone(),
            retry: self.retry,
            reports: self.reports.clone(),
        }
    }
}

impl PluginCtx {
    /// The plugin this context belongs to.
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// The run's clock, which stamps its messages: a plugin that makes
    /// messages stamps them with it.
    pub fn now(&self) -> Timestamp {
        (self.clock)()
    }

    /// Whether this context's provider accepts an output token ceiling
    /// on side requests.
    pub fn supports_output_token_limit(&self) -> bool {
        self.llm.supports_output_token_limit()
    }

    /// Asks the model once, outside the run's conversation: a session of
    /// its own (so its own lane, and the run's continuation untouched),
    /// with the run's retry policy, observing the run's cancellation.
    /// Every attempt's usage is charged to the run.
    ///
    /// Returns the final response, which can still be a failed one (a
    /// fatal error, or a retryable one past the policy): check its
    /// `stop_reason`. An error means no response at all: the session did
    /// not open, the run was cancelled, or the stream broke.
    pub async fn ask(
        &self,
        mut settings: Settings,
        input: &[Message],
    ) -> Result<AssistantMessage, AskError> {
        self.ask_with(
            SideSession::New(self.llm.as_ref(), &mut settings),
            input,
            None,
        )
        .await
    }

    /// Asks the model with admission and usage reporting for each provider
    /// attempt. The observer may reject an attempt before any session or
    /// request is opened. A permit is held only while that attempt runs.
    pub async fn ask_observed(
        &self,
        mut settings: Settings,
        input: &[Message],
        observer: &dyn AskObserver,
    ) -> Result<AssistantMessage, AskError> {
        self.ask_with(
            SideSession::New(self.llm.as_ref(), &mut settings),
            input,
            Some(observer),
        )
        .await
    }

    async fn ask_with(
        &self,
        session: SideSession<'_>,
        input: &[Message],
        observer: Option<&dyn AskObserver>,
    ) -> Result<AssistantMessage, AskError> {
        Asking {
            session,
            input,
            observer,
            permit: None,
            cancel: &self.cancel,
            now: &|| self.now(),
            charge: &|usage| self.charge(usage),
        }
        .run(self.retry)
        .await
    }

    /// Asks the model once in the run's own conversation (see
    /// [`ContextView::conversation`]): on `session`, the run's, with the
    /// run's retry policy, observing the run's cancellation. Every
    /// attempt's usage is charged to the run. As [`Self::ask`], the
    /// final response can still be a failed one.
    pub(crate) async fn ask_on(
        &self,
        session: &mut dyn LlmSession,
        input: &[Message],
    ) -> Result<AssistantMessage, AskError> {
        self.ask_with(SideSession::Borrowed(session), input, None)
            .await
    }

    /// Charges usage, cost included, to the run: it counts toward the
    /// run's limits and outcome, and is stored with the run's totals and
    /// as this plugin's cost. The run emits it as
    /// [`RunEvent::PluginCharged`] before its next event.
    pub fn charge(&self, usage: &Usage) {
        self.charged
            .lock()
            .expect("not poisoned")
            .add(&self.plugin, usage);
    }

    /// Reports what the plugin decided, for interfaces: the run emits it
    /// as [`RunEvent::PluginReport`] before its next event. Only
    /// subscribers see it; store what should outlast the run with
    /// [`Self::record`].
    pub fn report(&self, body: Value) {
        self.reports
            .lock()
            .expect("not poisoned")
            .push((self.plugin.clone(), body));
    }

    /// This plugin's records in this session,
    /// oldest first: what [`RunPlan::records`] had at the start, plus
    /// what the run recorded since, and what others (an interface)
    /// stored for the plugin with the run meanwhile.
    pub async fn records(&self) -> Result<Vec<Value>, StoreError> {
        self.store
            .records(&self.run.0, &self.plugin)
            .await?
            .iter()
            .map(|body| serde_json::from_str(body).map_err(StoreError::Json))
            .collect()
    }

    /// Authorized externalized symbolic I/O handles recorded for this run
    /// in storage order.
    pub async fn symbolic_artifacts(
        &self,
    ) -> Result<Vec<crate::symbolic_io::ExternalizedHandle>, StoreError> {
        let raw = self
            .store
            .records(&self.run.0, crate::symbolic_io::RECORD_PLUGIN)
            .await?;
        let mut handles = Vec::with_capacity(raw.len());
        for body in raw {
            if let Ok(handle) = serde_json::from_str(&body) {
                handles.push(handle);
            }
        }
        Ok(handles)
    }

    /// Reports `record` and stores it with the run, in one call: what an
    /// interface shows of a plugin, live and from history alike (ADR
    /// 0017). The report goes out even when the record cannot be stored,
    /// and a record that is missing is said on stderr: an interface folds
    /// what it has. [`Self::try_publish`] says so to the caller instead.
    pub async fn publish(&self, record: &impl serde::Serialize) {
        if let Err(error) = self.try_publish(record).await {
            eprintln!("{}: a record could not be stored: {error}", self.plugin);
        }
    }

    /// [`Self::publish`], failing when the record is not stored.
    pub async fn try_publish(
        &self,
        record: &impl serde::Serialize,
    ) -> Result<(), StoreError> {
        let body = serde_json::to_value(record)?;
        self.report(body.clone());
        self.record(&body).await
    }

    /// Reports every record in `bodies` and stores them all in one atomic
    /// store transaction. Empty slices are a no-op.
    pub async fn publish_all(&self, bodies: &[Value]) {
        if let Err(error) = self.try_publish_all(bodies).await {
            eprintln!("{}: a record could not be stored: {error}", self.plugin);
        }
    }

    /// [`Self::publish_all`], failing when the batch is not stored.
    pub async fn try_publish_all(
        &self,
        bodies: &[Value],
    ) -> Result<(), StoreError> {
        if bodies.is_empty() {
            return Ok(());
        }
        let mut entries = Vec::with_capacity(bodies.len());
        for body in bodies {
            self.report(body.clone());
            entries.push(Entry::Plugin {
                plugin: self.plugin.to_string(),
                body: serde_json::to_string(body)?,
            });
        }
        self.store
            .append_turn(&self.run.0, &entries, TurnUsage::default())
            .await?;
        Ok(())
    }

    /// Stores a record for this plugin with the run. The model never sees
    /// it. Later turns see it in [`RunPlan::records`].
    pub async fn record(
        &self,
        record: &impl serde::Serialize,
    ) -> Result<(), StoreError> {
        let entry = Entry::Plugin {
            plugin: self.plugin.to_string(),
            body: serde_json::to_string(record)?,
        };
        self.store
            .append_turn(&self.run.0, &[entry], TurnUsage::default())
            .await?;
        Ok(())
    }
}

/// Asks the model once outside any run: what a plugin's host half asks
/// with (ADR 0044), as [`PluginCtx::ask`] does inside one. A session of
/// its own, `retry`'s policy, and `cancel` observed; every attempt's
/// usage goes to `charge`, which books it where the caller keeps it. As
/// [`PluginCtx::ask`], the final response can still be a failed one.
pub async fn ask_outside(
    llm: &dyn Llm,
    mut settings: Settings,
    input: &[Message],
    retry: RetryPolicy,
    cancel: &CancellationToken,
    charge: &(dyn Fn(&Usage) + Sync),
) -> Result<AssistantMessage, AskError> {
    Asking {
        session: SideSession::New(llm, &mut settings),
        input,
        observer: None,
        permit: None,
        cancel,
        now: &crate::runner::system_time,
        charge,
    }
    .run(retry)
    .await
}

enum SideSession<'a> {
    New(&'a dyn Llm, &'a mut Settings),
    Open(Box<dyn LlmSession>),
    Borrowed(&'a mut dyn LlmSession),
}

struct Asking<'a> {
    session: SideSession<'a>,
    input: &'a [Message],
    observer: Option<&'a dyn AskObserver>,
    permit: Option<Box<dyn AskPermit + 'a>>,
    cancel: &'a CancellationToken,
    now: &'a (dyn Fn() -> Timestamp + Sync),
    charge: &'a (dyn Fn(&Usage) + Sync),
}

impl Asking<'_> {
    fn report(&mut self, report: AskReport) {
        if let Some(usage) = report.usage() {
            (self.charge)(usage);
        }
        if let Some(permit) = self.permit.take() {
            permit.report(report);
        }
    }

    async fn prepare(
        &mut self,
        budget: &AttemptBudget,
    ) -> Result<(), AskError> {
        if let Some(observer) = self.observer {
            self.permit = Some(
                observer
                    .admit(budget.number(), self.cancel)
                    .await
                    .map_err(AskError::Admission)?,
            );
        }
        if !self.cancel.is_cancelled()
            && let SideSession::New(llm, settings) = &mut self.session
        {
            self.session =
                SideSession::Open(llm.open(std::mem::take(*settings)).await?);
        }
        Ok(())
    }

    async fn run(
        mut self,
        retry: RetryPolicy,
    ) -> Result<AssistantMessage, AskError> {
        if let SideSession::New(llm, settings) = &self.session
            && settings.max_output_tokens.is_some()
            && !llm.supports_output_token_limit()
        {
            return Err(AskError::OutputLimitUnsupported);
        }
        let mut budget = AttemptBudget::new(retry);
        if self.observer.is_some() {
            budget = budget.observed();
        }
        let cancel = self.cancel;
        let reply = respond::drive(&mut self, budget, cancel).await?;
        let (report, error) = match reply.end {
            End::Response | End::ContextOverflow => {
                let message =
                    reply.answer.finish().expect("validated terminal");
                self.report(AskReport::Finished(message.usage.clone()));
                return Ok(message);
            }
            End::Cancelled | End::Deadline => {
                (AskReport::Cancelled, AskError::Cancelled)
            }
            End::Invalid { reported, .. } => (
                AskReport::BrokeGrammar(reported.map(|value| *value)),
                AskError::BrokeGrammar,
            ),
            End::MissingTerminal => {
                (AskReport::NoTerminal, AskError::NoTerminal)
            }
            End::Cut => unreachable!("side requests have no steering"),
        };
        self.report(report);
        Err(error)
    }
}

impl respond::Caller for Asking<'_> {
    type Error = AskError;

    async fn send(
        &mut self,
        budget: &AttemptBudget,
    ) -> Result<EventStream, AskError> {
        let cancel = self.cancel;
        let prepared = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(AskError::Cancelled),
            result = self.prepare(budget) => result,
        };
        // A grant or an open can complete in the poll that cancels us.
        if cancel.is_cancelled() {
            self.report(AskReport::Cancelled);
            return Err(AskError::Cancelled);
        }
        if let Err(error) = prepared {
            self.report(AskReport::OpenFailed);
            return Err(error);
        }
        let session = match &mut self.session {
            SideSession::Open(session) => session.as_mut(),
            SideSession::Borrowed(session) => *session,
            SideSession::New(..) => unreachable!("already opened"),
        };
        Ok(session.respond_with(self.input, (self.now)(), budget))
    }

    async fn retry(
        &mut self,
        _attempt: u32,
        _delay: std::time::Duration,
        previous: &AssistantMessage,
    ) {
        self.report(AskReport::Finished(previous.usage.clone()));
    }
}

/// Only a terminal response includes final SDK usage. A malformed
/// response can still carry a partial charge.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(
    tag = "outcome",
    content = "reported_usage",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum AskReport {
    Finished(Usage),
    BrokeGrammar(Option<Usage>),
    Cancelled,
    NoTerminal,
    OpenFailed,
}

impl AskReport {
    pub fn usage(&self) -> Option<&Usage> {
        match self {
            Self::Finished(usage) | Self::BrokeGrammar(Some(usage)) => {
                Some(usage)
            }
            Self::BrokeGrammar(None)
            | Self::Cancelled
            | Self::NoTerminal
            | Self::OpenFailed => None,
        }
    }

    pub fn is_final(&self) -> bool {
        matches!(self, Self::Finished(_))
    }
}

/// Admits each provider attempt of an observed side request.
#[async_trait]
pub trait AskObserver: Send + Sync {
    async fn admit(
        &self,
        attempt: u32,
        cancel: &CancellationToken,
    ) -> Result<Box<dyn AskPermit + '_>, String>;
}

/// Reports one admitted attempt. Implement `Drop` to release its slot,
/// including when the ask future is abandoned before reporting.
pub trait AskPermit: Send {
    fn report(self: Box<Self>, report: AskReport);
}

/// Why [`PluginCtx::ask`] got no response at all.
#[derive(Debug, thiserror::Error)]
pub enum AskError {
    #[error("the model provider does not support an output token limit")]
    OutputLimitUnsupported,
    #[error("side request admission rejected: {0}")]
    Admission(String),
    /// The session did not open.
    #[error(transparent)]
    Open(#[from] LlmError),
    #[error("the request was cancelled")]
    Cancelled,
    #[error("the response broke the event grammar")]
    BrokeGrammar,
    #[error("the response ended without a terminal event")]
    NoTerminal,
    /// There is no model to ask: outside a run, the person is not signed
    /// in.
    #[error("no model to ask: {0}")]
    Unavailable(String),
}

/// A digest of `text`, the context a plugin gave a run, as the plugin's
/// record of it keeps it: the run is given the text again only when it
/// changed. Stored in runs' records, so its form does not change.
fn context_digest(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("fnv1a64:{hash:016x}:{}", text.len())
}

#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "digest", rename_all = "snake_case")]
enum InstructionReceipt<'a> {
    Context(&'a str),
    ContextCleared,
}

impl<'a> InstructionReceipt<'a> {
    fn latest(records: &'a [Value]) -> Option<Self> {
        use serde::Deserialize;
        records
            .iter()
            .rev()
            .find_map(|record| Self::deserialize(record).ok())
    }
}

/// Plugins that install a tool catalog must restore it after compaction.
pub struct ToolInstructions;

#[async_trait]
impl PluginRun for ToolInstructions {
    async fn rewritten(
        &mut self,
        _before: &[heiko_ai::message::Message],
        rewrite: &Rewrite,
        ctx: &PluginCtx,
    ) -> Result<(), PluginError> {
        if rewrite.drops_conversation {
            ctx.record(&InstructionReceipt::ContextCleared).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use hegel::generators as gs;

    use super::*;

    /// The digest is stored in runs' records: its form is pinned.
    #[test]
    fn a_context_digest_is_fnv1a_with_the_length() {
        assert_eq!(context_digest(""), "fnv1a64:cbf29ce484222325:0");
        assert_eq!(context_digest("a"), "fnv1a64:af63dc4c8601ec8c:1");
    }

    #[test]
    fn instructions_follow_the_input_and_are_restored_after_a_rewrite() {
        let start = |records: Vec<Value>, text: &str| {
            let mut plan =
                RunPlan::new("go".into(), None, None, "model".into());
            plan.set_starting(Some(2));
            plan.set_records(records);
            plan.add_tool_instructions(text);
            plan
        };
        let mut attempt = start(vec![], "first");
        assert_eq!(attempt.context, ["first"]);
        let [(2, receipt)]: [(usize, Value); 1] =
            attempt.take_with_input().try_into().unwrap()
        else {
            panic!("expected one receipt for the plugin that added its tools")
        };
        let mut records = vec![receipt, serde_json::json!({"kind":"usage"})];
        let mut same = start(records.clone(), "first");
        assert!(same.context.is_empty());
        assert!(same.take_with_input().is_empty());
        assert_eq!(start(records.clone(), "second").context, ["second"]);
        records.push(serde_json::json!(InstructionReceipt::ContextCleared));
        assert_eq!(start(records, "first").context, ["first"]);
    }

    #[derive(Debug, Clone, Copy)]
    enum Step {
        /// A plugin, by index, charges this many input tokens.
        Charge(usize, u64),
        /// The loop takes what is unsaved to write it.
        Take,
        /// The write failed: the loop puts back what it took last.
        Untake,
    }

    hegel::pretty_print_as_debug!(Step);

    const PLUGINS: [&str; 3] = ["a", "b", "c"];

    /// Usage by plugin, as `Charged::unsaved_by` holds it.
    type Lines = Vec<(Arc<str>, Usage)>;

    fn usage(input: u64) -> Usage {
        Usage {
            input,
            ..Usage::default()
        }
    }

    #[hegel::composite]
    fn step(tc: &hegel::TestCase) -> Step {
        match tc.draw(gs::integers::<u8>().max_value(3)) {
            0 | 1 => Step::Charge(
                tc.draw(gs::integers::<usize>().max_value(PLUGINS.len() - 1)),
                tc.draw(gs::integers::<u64>().min_value(1).max_value(9)),
            ),
            2 => Step::Take,
            _ => Step::Untake,
        }
    }

    /// The property's shrunk case: `a` charges, the loop takes it, `b`
    /// charges, and the write fails. `a` charged first and stays first.
    #[test]
    fn a_failed_write_puts_its_charges_back_first() {
        let (a, b): (Arc<str>, Arc<str>) = ("a".into(), "b".into());
        let mut charged = Charged::default();
        charged.add(&a, &usage(1));
        let (all, by) = charged.take_unsaved();
        charged.add(&b, &usage(1));
        charged.untake(&all, by);
        assert_eq!(charged.unsaved_by, [(a, usage(1)), (b, usage(1))]);
        assert_eq!(charged.unsaved, usage(2));
    }

    /// Unsaved charges by plugin keep the order each plugin first
    /// charged, through any takes and failed writes: what a failed write
    /// puts back was charged before anything charged since, so it comes
    /// first. The model is the unsaved charges as a list, in charge
    /// order, folded by plugin.
    #[hegel::test(test_cases = 300)]
    fn charges_keep_the_order_each_first_charged(tc: hegel::TestCase) {
        let steps = tc.draw(gs::vecs(step()).max_size(12));
        let names: Vec<Arc<str>> = PLUGINS.iter().map(|&n| n.into()).collect();
        let mut charged = Charged::default();
        // The unsaved charges in the order they were made, and the ones
        // the last take holds.
        let mut model: Vec<(usize, u64)> = Vec::new();
        let mut taken: Option<(Usage, Lines)> = None;
        let mut taken_model: Vec<(usize, u64)> = Vec::new();
        for step in steps {
            match step {
                Step::Charge(plugin, input) => {
                    charged.add(&names[plugin], &usage(input));
                    model.push((plugin, input));
                }
                Step::Take => {
                    taken = Some(charged.take_unsaved());
                    taken_model = std::mem::take(&mut model);
                }
                Step::Untake => {
                    if let Some((all, by)) = taken.take() {
                        charged.untake(&all, by);
                        let since = std::mem::take(&mut model);
                        model = std::mem::take(&mut taken_model);
                        model.extend(since);
                    }
                }
            }
            let mut folded: Lines = Vec::new();
            for &(plugin, input) in &model {
                add_to(&mut folded, &names[plugin], &usage(input));
            }
            assert_eq!(charged.unsaved_by, folded);
        }
    }

    /// What a write does with the charges it took.
    #[derive(Debug, Clone, Copy)]
    enum Write {
        Charge(usize, u64, u32),
        Take,
        Saved,
        Failed,
    }

    hegel::pretty_print_as_debug!(Write);

    /// A charge's usage: `input` tokens costing `cost`/1024 dollars, so
    /// sums of costs are exact.
    fn priced(input: u64, cost: u32) -> Usage {
        let usd = f64::from(cost) / 1024.0;
        Usage {
            input,
            total_tokens: input,
            cost: heiko_ai::message::UsageCost {
                input: usd,
                total: usd,
                ..Default::default()
            },
            ..Usage::default()
        }
    }

    #[hegel::composite]
    fn write(tc: &hegel::TestCase) -> Write {
        match tc.draw(gs::integers::<u8>().max_value(4)) {
            0 | 1 => Write::Charge(
                tc.draw(gs::integers::<usize>().max_value(PLUGINS.len() - 1)),
                tc.draw(gs::integers::<u64>().max_value(1 << 20)),
                tc.draw(gs::integers::<u32>().max_value(1 << 20)),
            ),
            2 => Write::Take,
            3 => Write::Saved,
            _ => Write::Failed,
        }
    }

    /// Plugin charges are conserved when store writes fail: through any
    /// charges, takes and writes that succeed or fail, everything charged
    /// is what the store saved, plus what a write in flight holds, plus
    /// what is unsaved, and the unsaved charges by plugin add up to the
    /// unsaved total. The model is the saved usage, kept apart.
    #[hegel::test(test_cases = 300)]
    fn charges_are_conserved_when_writes_fail(tc: hegel::TestCase) {
        let writes = tc.draw(gs::vecs(write()).max_size(16));
        let names: Vec<Arc<str>> = PLUGINS.iter().map(|&n| n.into()).collect();
        let mut charged = Charged::default();
        let mut saved = Usage::default();
        let mut in_flight: Option<(Usage, Lines)> = None;
        for write in writes {
            match write {
                Write::Charge(plugin, input, cost) => {
                    charged.add(&names[plugin], &priced(input, cost));
                }
                Write::Take if in_flight.is_none() => {
                    in_flight = Some(charged.take_unsaved());
                }
                Write::Saved => {
                    if let Some((all, _)) = in_flight.take() {
                        saved += &all;
                    }
                }
                Write::Failed => {
                    if let Some((all, by)) = in_flight.take() {
                        charged.untake(&all, by);
                    }
                }
                Write::Take => {}
            }
            let mut held = saved.clone();
            if let Some((all, by)) = &in_flight {
                let mut lines = Usage::default();
                for (_, usage) in by {
                    lines += usage;
                }
                assert_eq!(&lines, all, "a take's lines add up to it");
                held += all;
            }
            held += &charged.unsaved;
            assert_eq!(held, charged.total, "after {write:?}");
            let mut lines = Usage::default();
            for (_, usage) in &charged.unsaved_by {
                lines += usage;
            }
            assert_eq!(lines, charged.unsaved, "after {write:?}");
        }
    }
}
