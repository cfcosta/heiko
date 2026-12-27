//! `Agent` and `Run` (`docs/reference/api.md`).
//!
//! An [`Agent`] is a value: a model, instructions, tools, plugins and
//! limits, immutable once built and cheap to clone. [`Agent::start`]
//! starts a [`Run`], one execution with its own event stream, steering
//! and cancellation.

use std::{
    fmt,
    sync::{Arc, atomic::AtomicI64},
};

use async_trait::async_trait;
use futures_util::{Stream, stream};
use heiko_ai::{
    llm::{Llm, LlmError},
    message::{
        AssistantBlock,
        AssistantMessage,
        ImageContent,
        InputBlock,
        Message,
        TextContent,
        ToolResultMessage,
        Usage,
        UserContent,
    },
    responses::request::{
        Lineage,
        ReasoningEffort,
        Settings,
        Speed,
        ToolDefinition,
    },
    retry::RetryPolicy,
};
use heiko_store::{Entry, NewRun, RunKind, Status, Store, StoreError};
use schemars::JsonSchema;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::{sync::mpsc, task::JoinHandle};
use tokio_util::sync::CancellationToken;

use crate::{
    context::{estimate_context_tokens, estimate_message_tokens},
    event::{RunEvent, StopReason},
    limits::Limits,
    plugin::{FinishedRun, Plugin, RunPlan, RunShared},
    record::{Ending, RunRecord},
    runner::{
        ActivePlugin,
        Clock,
        LoopTool,
        Runner,
        Toolbox,
        is_nested_in,
        system_clock,
    },
    schema::to_strict,
    tool::{AgentTool, RunId, ToolCtx, ToolError, ToolOutput, ToolSource},
    validation::ArgumentSchema,
};

/// How many events a run may get ahead of its subscriber before it
/// waits. A slow subscriber holds up its own run and no other.
const EVENT_BUFFER: usize = 64;

/// Why a run could not produce an outcome.
#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    /// The model provider could not open a session.
    #[error("model provider: {0}")]
    Llm(#[from] LlmError),
    #[error("store: {0}")]
    Store(#[from] StoreError),
    /// A tool's argument schema is not a valid JSON schema.
    #[error("tool {tool} has an invalid schema: {message}")]
    Schema { tool: String, message: String },
    /// The schema of a typed run's output type has no strict form.
    #[error("the output type has no strict schema: {0}")]
    OutputSchema(String),
    /// A typed run's final message is not a value of the output type.
    #[error(
        "the final message is not a valid output ({message}); the run stopped with {stop:?}",
        stop = outcome.stop
    )]
    Output {
        /// The run as it ended; its text is the message that failed.
        outcome: Box<Outcome>,
        message: String,
    },
    /// A plugin's `start` failed; the run did not start.
    #[error("plugin {plugin} could not start the run: {message}")]
    Plugin { plugin: String, message: String },
    /// The run's task panicked.
    #[error("the run's task panicked")]
    Panicked,
}

/// Why a sub-agent's call gave its caller no answer.
#[derive(Debug, thiserror::Error)]
pub enum SubAgentError {
    #[error("a sub-agent can only be called from a run")]
    NotInRun,
    #[error(transparent)]
    Agent(#[from] AgentError),
    /// The child stopped before finishing.
    #[error(
        "{name} ended with {stop:?} before finishing; its last message: {text}"
    )]
    Stopped {
        name: String,
        stop: StopReason,
        text: String,
    },
}

/// What a run starts from: the user's message, the images sent with it,
/// and optionally the workflow the run belongs to. Runs started by a run
/// (sub-agents) inherit its workflow; so do forks, unless their input
/// names one.
#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    pub text: String,
    /// Images that go to the model with the text, after it.
    pub images: Vec<ImageContent>,
    pub workflow: Option<String>,
}

impl Input {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            images: Vec::new(),
            workflow: None,
        }
    }

    /// Sends `images` with the text.
    pub fn images(mut self, images: Vec<ImageContent>) -> Self {
        self.images = images;
        self
    }

    /// Groups the run under `id`, for [`Store::workflow_cost`].
    pub fn workflow(mut self, id: impl Into<String>) -> Self {
        self.workflow = Some(id.into());
        self
    }

    fn prompt(&self) -> Prompt {
        Prompt {
            text: self.text.clone(),
            images: self.images.clone(),
            request: None,
        }
    }
}

impl From<String> for Input {
    fn from(text: String) -> Self {
        Self::new(text)
    }
}

impl From<&str> for Input {
    fn from(text: &str) -> Self {
        Self::new(text)
    }
}

impl From<&String> for Input {
    fn from(text: &String) -> Self {
        Self::new(text.clone())
    }
}

/// A message from the person to a run going on: text, and the images
/// sent with it ([`Run::steer`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Prompt {
    pub text: String,
    pub images: Vec<ImageContent>,
    /// Identifies this message for delivery feedback, when submitted by an interface.
    pub request: Option<String>,
}

impl Prompt {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            images: Vec::new(),
            request: None,
        }
    }

    /// Sends `images` with the text.
    pub fn images(mut self, images: Vec<ImageContent>) -> Self {
        self.images = images;
        self
    }

    /// The user message the run reads: the texts in order, then the
    /// images. Text alone, it is plain text.
    pub(crate) fn content(
        texts: Vec<String>,
        images: Vec<ImageContent>,
    ) -> UserContent {
        if images.is_empty() && texts.len() == 1 {
            return UserContent::Text(
                texts.into_iter().next().unwrap_or_default(),
            );
        }
        UserContent::Blocks(
            texts
                .into_iter()
                .map(|text| {
                    InputBlock::Text(TextContent {
                        text,
                        text_signature: None,
                    })
                })
                .chain(images.into_iter().map(InputBlock::Image))
                .collect(),
        )
    }
}

impl From<String> for Prompt {
    fn from(text: String) -> Self {
        Self::new(text)
    }
}

impl From<&str> for Prompt {
    fn from(text: &str) -> Self {
        Self::new(text)
    }
}

impl From<&String> for Prompt {
    fn from(text: &String) -> Self {
        Self::new(text.clone())
    }
}

/// The result of a finished run.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub run: RunId,
    /// The text of the last assistant message.
    pub text: String,
    pub stop: StopReason,
    /// The model's usage over the run, cost included.
    pub usage: Usage,
    /// The `seq` of the run's last stored entry.
    last_seq: i64,
    /// The settings its last request went with: what an idle compaction
    /// sends with ([`Resumed::compact_idle`]), to read its prompt cache.
    pub request: Settings,
    /// Reports plugins emitted during `finish`, after `RunEnd` went out
    /// on the event stream (e.g., clearing a band or updating a view).
    pub finish_reports: Vec<(Arc<str>, serde_json::Value)>,
}

impl Outcome {
    /// The point the run ended at, to fork from.
    pub fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            run: self.run.clone(),
            seq: self.last_seq,
        }
    }
}

/// A point in a run's transcript: its entries up to `seq`. Forks start
/// from one.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Checkpoint {
    run: RunId,
    seq: i64,
}

impl Checkpoint {
    /// A checkpoint at `seq` in a stored run, such as one read back from
    /// the store: a fork from it inherits the run's entries up to `seq`.
    pub fn at(run: RunId, seq: i64) -> Self {
        Self { run, seq }
    }

    pub fn run(&self) -> &RunId {
        &self.run
    }

    /// The `seq` of the last entry the checkpoint includes.
    pub fn seq(&self) -> i64 {
        self.seq
    }
}

/// The result of a typed run: the final message as a value, and the run.
#[derive(Debug, Clone, PartialEq)]
pub struct Typed<T> {
    pub value: T,
    pub outcome: Outcome,
}

impl<T: Serialize> Typed<T> {
    /// The value as JSON, for passing on to another agent.
    pub fn json(&self) -> String {
        serde_json::to_string(&self.value).expect("the value serializes")
    }
}

#[derive(Clone)]
struct AgentInner {
    llm: Arc<dyn Llm>,
    name: Arc<str>,
    model: String,
    context_window: Option<u64>,
    working_dir: Option<std::path::PathBuf>,
    context_mirror_dir: Option<std::path::PathBuf>,
    crew_mirror_dir: Option<std::path::PathBuf>,
    instructions: Option<String>,
    reasoning: Option<ReasoningEffort>,
    speed: Speed,
    /// Each tool, with the index of the plugin that added it.
    tools: Vec<(Arc<dyn AgentTool>, Option<usize>)>,
    /// Plugins, in registration order.
    plugins: Vec<Arc<dyn Plugin>>,
    /// The plugins' tool sources, with each plugin's index.
    sources: Vec<(Arc<dyn ToolSource>, usize)>,
    limits: Limits,
    retry: RetryPolicy,
    warmup: bool,
    clock: Clock,
    /// What drives its runs ([`crate::runner::driver::Loop`]).
    driver: Arc<dyn crate::runner::driver::Loop>,
    /// Optional resolver for external CLI agent runtimes (e.g. Claude Code,
    /// Antigravity CLI) that own their own loop and tools.
    external: Option<Arc<dyn crate::external::ExternalResolver>>,
    /// Optional automatic externalization of oversized inputs/tool outputs.
    symbolic_io: Option<crate::symbolic_io::SymbolicIoConfig>,
}

/// An agent: what to run, not a running thing.
#[derive(Clone)]
pub struct Agent(Arc<AgentInner>);

impl fmt::Debug for Agent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Agent")
            .field("name", &self.0.name)
            .field("model", &self.0.model)
            .field(
                "tools",
                &self
                    .0
                    .tools
                    .iter()
                    .map(|(t, _)| t.name())
                    .collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl Agent {
    pub fn new(llm: impl Llm) -> Self {
        Self(Arc::new(AgentInner {
            llm: Arc::new(llm),
            name: "agent".into(),
            model: "gpt-5.5".into(),
            context_window: None,
            working_dir: None,
            context_mirror_dir: None,
            crew_mirror_dir: None,
            instructions: None,
            reasoning: None,
            speed: Speed::Standard,
            tools: Vec::new(),
            plugins: Vec::new(),
            sources: Vec::new(),
            limits: Limits::default(),
            retry: RetryPolicy::default(),
            warmup: false,
            clock: system_clock(),
            driver: Arc::new(crate::runner::driver::Kernel),
            external: None,
            symbolic_io: None,
        }))
    }

    fn with(self, change: impl FnOnce(&mut AgentInner)) -> Self {
        let mut inner = Arc::unwrap_or_clone(self.0);
        change(&mut inner);
        Self(Arc::new(inner))
    }

    pub fn name(self, name: &str) -> Self {
        self.with(|a| a.name = name.into())
    }

    pub fn model(self, id: &str) -> Self {
        self.with(|a| a.model = id.into())
    }

    pub fn instructions(self, text: impl Into<String>) -> Self {
        let text = text.into();
        self.with(|a| a.instructions = Some(text))
    }

    pub fn reasoning(self, effort: ReasoningEffort) -> Self {
        self.with(|a| a.reasoning = Some(effort))
    }

    pub fn speed(self, speed: Speed) -> Self {
        self.with(|a| a.speed = speed)
    }

    /// Sets the model's context window (in tokens) when the provider supplies
    /// it, so compaction and overflow checks work for non-OpenAI models not
    /// listed in `heiko_ai::model`.
    pub fn context_window(self, window: Option<u64>) -> Self {
        self.with(|a| a.context_window = window)
    }

    /// Sets the workspace working directory for runs launched from this
    /// agent, used by external CLI runtimes.
    pub fn working_dir(self, dir: impl Into<std::path::PathBuf>) -> Self {
        let dir = dir.into();
        self.with(|a| a.working_dir = Some(dir))
    }

    /// Attaches a resolver that can route models to an
    /// [`crate::external::ExternalAgent`] instead of the in-process `Llm`
    /// loop.
    pub fn with_external_resolver(
        self,
        resolver: Arc<dyn crate::external::ExternalResolver>,
    ) -> Self {
        self.with(|a| a.external = Some(resolver))
    }

    /// Enables the Live Context Mirror (`.heiko/context.md`) inside `dir`
    /// for runs launched from this agent.
    pub fn context_mirror_dir(
        self,
        dir: impl Into<std::path::PathBuf>,
    ) -> Self {
        let dir = dir.into();
        self.with(|a| a.context_mirror_dir = Some(dir))
    }

    /// Also mirrors this run's live context read-only into
    /// `<parent_dir>/.heiko/crew/<run_id>/context.md` alongside its own
    /// `.heiko/context.md`.
    pub fn crew_mirror_dir(
        self,
        parent_dir: impl Into<std::path::PathBuf>,
    ) -> Self {
        let parent_dir = parent_dir.into();
        self.with(|a| a.crew_mirror_dir = Some(parent_dir))
    }

    pub fn tool(self, tool: impl AgentTool) -> Self {
        self.with(|a| a.tools.push((Arc::new(tool), None)))
    }

    /// Adds several tools at once, such as a toolkit's.
    pub fn tools(
        self,
        tools: impl IntoIterator<Item = Arc<dyn AgentTool>>,
    ) -> Self {
        self.with(|a| a.tools.extend(tools.into_iter().map(|t| (t, None))))
    }

    /// Adds a plugin (`docs/reference/plugins.md`): its tools join the
    /// agent's, its tool source is asked for tools by name, and each run
    /// starts it after the plugins added before it.
    pub fn plugin(self, plugin: impl Plugin) -> Self {
        self.boxed_plugin(Box::new(plugin))
    }

    /// [`Self::plugin`], for a plugin chosen at run time.
    pub fn boxed_plugin(self, plugin: Box<dyn Plugin>) -> Self {
        self.with(|a| {
            let index = a.plugins.len();
            a.tools
                .extend(plugin.tools().into_iter().map(|t| (t, Some(index))));
            if let Some(source) = plugin.tool_source() {
                a.sources.push((source, index));
            }
            a.plugins.push(Arc::from(plugin));
        })
    }

    pub fn limits(self, limits: Limits) -> Self {
        self.with(|a| a.limits = limits)
    }

    /// How failed responses are retried (`docs/reference/agent-loop.md`,
    /// "Retries"). Defaults to 3 attempts with a 2 s base.
    pub fn retry(self, policy: RetryPolicy) -> Self {
        self.with(|a| a.retry = policy)
    }

    /// Warms each run's session up before its first turn
    /// (`docs/reference/openai-websocket.md`, "Warm-up"): OpenAI prepares
    /// the instructions and tools, and the first turn continues from
    /// that. Off by default.
    pub fn warmup(self, on: bool) -> Self {
        self.with(|a| a.warmup = on)
    }

    /// Drives its runs, its sub-agents' among them, with `driver` in
    /// place of heiko-agent's own loop ([`crate::runner::driver::Kernel`]).
    pub fn with_loop(
        self,
        driver: Arc<dyn crate::runner::driver::Loop>,
    ) -> Self {
        self.with(|a| a.driver = driver)
    }

    /// Replaces the clock that stamps messages, for deterministic tests.
    pub fn clock(self, clock: Clock) -> Self {
        self.with(|a| a.clock = clock)
    }

    /// Automatically externalizes oversized user inputs and top-level tool
    /// outputs into `heiko-artifacts`, keeping compact constant-size handle
    /// metadata in the root context.
    pub fn symbolic_io(
        self,
        config: crate::symbolic_io::SymbolicIoConfig,
    ) -> Self {
        self.with(|a| a.symbolic_io = Some(config))
    }

    /// The settings a run of this agent sends, as its plan left them,
    /// declaring the run's tools the model sees, in the conversation
    /// `lineage`. Tool schemas go in strict form when they convert;
    /// otherwise as they are, with `strict: false`.
    fn settings(
        &self,
        plan: &RunPlan,
        tools: &Toolbox,
        text_format: Option<Value>,
        lineage: Lineage,
    ) -> Settings {
        let tools = tools
            .declared()
            .map(|tool| {
                let (parameters, strict) = match to_strict(tool.parameters()) {
                    Ok(strict) => (strict, true),
                    Err(_) => (tool.parameters().clone(), false),
                };
                ToolDefinition {
                    name: tool.name().to_owned(),
                    description: tool.description().to_owned(),
                    parameters,
                    strict,
                }
            })
            .collect();
        Settings {
            model: self.0.model.clone(),
            instructions: plan.instructions.clone(),
            tools,
            reasoning: plan.reasoning,
            speed: self.0.speed,
            text_format,
            lineage: Some(lineage),
            ..Settings::default()
        }
    }

    /// Starts a run on `input`. Must be called inside a tokio runtime.
    pub fn start(&self, input: impl Into<Input>, store: &Store) -> Run {
        NewSession::reserve().start(self, input, store)
    }

    /// Runs `input` to the end and returns the outcome.
    pub async fn run(
        &self,
        input: impl Into<Input>,
        store: &Store,
    ) -> Result<Outcome, AgentError> {
        self.start(input, store).outcome().await
    }

    /// Runs `input` to the end with the final message constrained to the
    /// JSON schema of `T`, and parses it. Tools stay available; only the
    /// final message must be a `T`.
    pub async fn run_typed<T>(
        &self,
        input: impl Into<Input>,
        store: &Store,
    ) -> Result<Typed<T>, AgentError>
    where
        T: DeserializeOwned + JsonSchema,
    {
        let input = input.into();
        let launch = Launch::root(input.workflow.as_deref());
        self.run_typed_launch(launch, input.prompt(), store).await
    }

    async fn run_typed_launch<T>(
        &self,
        mut launch: Launch,
        input: Prompt,
        store: &Store,
    ) -> Result<Typed<T>, AgentError>
    where
        T: DeserializeOwned + JsonSchema,
    {
        launch.text_format = Some(text_format::<T>()?);
        let outcome = self.launch(launch, input, store).outcome().await?;
        parse_output(outcome)
    }

    fn run_shared(
        &self,
        run: RunId,
        parent: Option<RunId>,
        store: &Store,
        cancel: CancellationToken,
    ) -> RunShared {
        RunShared {
            run,
            parent,
            agent: self.0.name.clone(),
            cancel,
            llm: self.0.llm.clone(),
            store: store.clone(),
            charged: Arc::default(),
            last_seq: Arc::new(AtomicI64::new(-1)),
            clock: self.0.clock.clone(),
            retry: self.0.retry,
            reports: Arc::default(),
        }
    }

    /// Continues from `checkpoint` in a new run of this agent: a fork.
    /// The fork sees the checkpoint's transcript, by reference, and its
    /// input follows it; the forked-from run is left as it was.
    pub fn fork(&self, checkpoint: &Checkpoint) -> Forked {
        Forked {
            agent: self.clone(),
            from: checkpoint.clone(),
            after_turn: 0,
        }
    }

    /// Goes on with `run`, a finished run of this agent, as a chat goes
    /// on: its input follows the run's transcript, in the same run, whose
    /// turns keep counting and whose usage keeps adding up. Limits apply
    /// to the turns of this start alone. Fails with
    /// [`StoreError::StillRunning`] if the run has not finished.
    pub fn resume(&self, run: &RunId) -> Resumed {
        Resumed {
            agent: self.clone(),
            run: run.clone(),
        }
    }

    /// This agent as a tool: each call starts a sub-agent run on the
    /// call's `input`, and its final text is the tool's result.
    ///
    /// The sub-agent run records the calling run as its parent and joins
    /// its workflow. Cancelling the calling run cancels it; its usage
    /// counts toward the calling run's limits and outcome; its events
    /// go to the calling run's subscriber, carrying `parent`. A run that
    /// ends other than by stopping (a limit, a cancel, an error) makes
    /// the call fail.
    pub fn as_tool(&self, name: &str, description: &str) -> SubAgent {
        SubAgent {
            agent: self.clone(),
            fork: false,
            name: name.to_owned(),
            description: description.to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "input": {
                        "type": "string",
                        "description": "The task, with everything needed to do it.",
                    },
                },
                "required": ["input"],
                "additionalProperties": false,
            }),
        }
    }

    /// Starts a child sub-agent run on `input` that outlives the calling tool:
    /// it records the calling run as its parent and joins its workflow, with
    /// its own events, cancel token, and usage. When `fork_from_tool` is
    /// `Some(tool_name)`, the child forks the calling run's transcript and
    /// pending turn prelude.
    pub fn spawn_child(
        &self,
        input: impl Into<String>,
        ctx: &ToolCtx,
        fork_from_tool: Option<&str>,
    ) -> Result<Run, SubAgentError> {
        let Some(scope) = &ctx.scope else {
            return Err(SubAgentError::NotInRun);
        };
        let (fork_seq, prelude) = match fork_from_tool {
            Some(tool_name) => {
                let prelude = fork_prelude(&scope.turn, &scope.call, tool_name);
                (Some(scope.stored), prelude)
            }
            None => (None, Vec::new()),
        };
        let launch = Launch {
            start: Start::New(NewStart {
                prelude,
                ..NewStart::of(RunKind::Subagent {
                    parent: ctx.run.0.to_string(),
                    fork_seq,
                })
            }),
            parent: Some(ctx.run.clone()),
            workflow: scope.workflow.clone(),
            cancel: CancellationToken::new(),
            text_format: None,
            events: Events::Own,
            call: Some(scope.call.clone()),
        };
        Ok(self.launch(launch, Prompt::new(input), &scope.store))
    }

    /// Resumes an existing finished sub-agent `run` on `input`, outliving
    /// the calling tool just like [`Self::spawn_child`].
    pub fn resume_child(
        &self,
        run: &RunId,
        input: impl Into<String>,
        ctx: &ToolCtx,
    ) -> Result<Run, SubAgentError> {
        let Some(scope) = &ctx.scope else {
            return Err(SubAgentError::NotInRun);
        };
        let launch = Launch {
            start: Start::Resume(run.clone()),
            parent: Some(ctx.run.clone()),
            workflow: scope.workflow.clone(),
            cancel: CancellationToken::new(),
            text_format: None,
            events: Events::Own,
            call: Some(scope.call.clone()),
        };
        Ok(self.launch(launch, Prompt::new(input), &scope.store))
    }

    /// Starts a run as `launch` describes it.
    fn launch(&self, launch: Launch, input: Prompt, store: &Store) -> Run {
        let id = match &launch.start {
            Start::Resume(run) => run.clone(),
            Start::New(start) => start.id.clone(),
        };
        let (own_tx, own_rx) = mpsc::channel(EVENT_BUFFER);
        let (events_tx, events) = match launch.events.clone() {
            Events::Own => (Some(own_tx), Some(own_rx)),
            Events::Forward(sender) => (sender, None),
        };
        let (steer_tx, steering) = mpsc::unbounded_channel();
        let cancel = launch.cancel.clone();
        let task = tokio::spawn(run_task(
            self.clone(),
            id.clone(),
            input,
            store.clone(),
            launch,
            events_tx,
            steering,
        ));
        Run {
            id,
            events,
            steer: steer_tx,
            cancel,
            task,
        }
    }
}

/// An agent about to continue from a checkpoint. See [`Agent::fork`].
#[derive(Debug, Clone)]
pub struct Forked {
    agent: Agent,
    from: Checkpoint,
    after_turn: u32,
}

impl Forked {
    /// The checkpoint ends the parent's `turn`th turn: the fork's turns
    /// count on from it, as the conversation does. Without it they count
    /// from 1.
    pub fn after_turn(mut self, turn: u32) -> Self {
        self.after_turn = turn;
        self
    }

    /// Starts the fork on `input`. Unless the input names a workflow,
    /// the fork joins the workflow of the run it forks from.
    pub fn start(&self, input: impl Into<Input>, store: &Store) -> Run {
        let input = input.into();
        self.agent
            .launch(self.launch(&input), input.prompt(), store)
    }

    /// Runs the fork to the end. Takes the fork by value, so
    /// `agent.fork(&cp).run(..)` can be collected and awaited later.
    pub async fn run(
        self,
        input: impl Into<Input>,
        store: &Store,
    ) -> Result<Outcome, AgentError> {
        self.start(input, store).outcome().await
    }

    pub async fn run_typed<T>(
        self,
        input: impl Into<Input>,
        store: &Store,
    ) -> Result<Typed<T>, AgentError>
    where
        T: DeserializeOwned + JsonSchema,
    {
        let input = input.into();
        let launch = self.launch(&input);
        self.agent
            .run_typed_launch(launch, input.prompt(), store)
            .await
    }

    fn launch(&self, input: &Input) -> Launch {
        let start = NewStart {
            inherit_workflow: input.workflow.is_none(),
            turns_before: self.after_turn,
            ..NewStart::of(RunKind::Fork {
                parent: self.from.run.0.to_string(),
                fork_seq: self.from.seq,
            })
        };
        Launch::starting(Start::New(start), input.workflow.as_deref())
    }
}

/// An agent about to go on with a finished run. See [`Agent::resume`].
#[derive(Debug, Clone)]
pub struct Resumed {
    agent: Agent,
    run: RunId,
}

impl Resumed {
    /// Starts the run again on `input`.
    pub fn start(&self, input: impl Into<Input>, store: &Store) -> Run {
        let input = input.into();
        let launch = Launch::starting(
            Start::Resume(self.run.clone()),
            input.workflow.as_deref(),
        );
        self.agent.launch(launch, input.prompt(), store)
    }

    /// Runs it to the end.
    pub async fn run(
        self,
        input: impl Into<Input>,
        store: &Store,
    ) -> Result<Outcome, AgentError> {
        self.start(input, store).outcome().await
    }

    /// Offers the run's transcript for a rewrite while it is idle
    /// ([`crate::plugin::Trigger::Idle`]), on a session opened with `request`, the
    /// settings its last request went with ([`Outcome::request`]): a
    /// plugin asking in [`crate::plugin::ContextView::conversation`] then reads the
    /// prompt cache that request left, while it lasts. Only the plugins
    /// that take part start ([`Plugin::start_idle`]). It adds no message
    /// and leaves the run as it was, finished: it stores the rewrite, if
    /// one came, and what plugins charged. `events` gets what the
    /// rewrite emits, and `cancel` stops it; a rewrite not stored by then
    /// never is.
    ///
    /// `None` when no plugin rewrote the transcript. Fails with
    /// [`StoreError::StillRunning`] if the run is going on.
    pub async fn compact_idle(
        &self,
        request: Settings,
        store: &Store,
        events: Option<mpsc::Sender<RunEvent>>,
        cancel: CancellationToken,
    ) -> Result<Option<Compacted>, AgentError> {
        let agent = &self.agent;
        let id = &self.run;
        let record = store
            .run(&id.0)
            .await?
            .ok_or_else(|| StoreError::UnknownRun(id.0.to_string()))?;
        if record.status == Status::Running {
            return Err(StoreError::StillRunning(id.0.to_string()).into());
        }
        let (mut history, last_rewrite) =
            messages(store.transcript(&id.0).await?)?;
        keep_own_reasoning(&mut history, &request.model);
        let shared = agent.run_shared(id.clone(), None, store, cancel.clone());
        let mut plan = RunPlan::new(
            String::new(),
            Vec::new(),
            request.instructions.clone(),
            request.reasoning,
            request.model.clone(),
            record.kind.clone(),
            record.workflow_id.map(Into::into),
        );
        plan.set_inherited_tokens(estimate_context_tokens(&history));
        let mut plugins = Vec::new();
        for plugin in &agent.0.plugins {
            let ctx = shared.ctx(plugin.name());
            plan.set_records(plugin_records(store, id, plugin.name()).await?);
            plan.set_last_rewrite(
                last_rewrite
                    .as_ref()
                    .filter(|(by, _)| by == plugin.name())
                    .map(|(_, details)| details.clone()),
            );
            let started =
                plugin.start_idle(&plan, &ctx).await.map_err(|error| {
                    AgentError::Plugin {
                        plugin: plugin.name().to_owned(),
                        message: crate::error::describe(&error),
                    }
                })?;
            if let Some(run) = started {
                plugins.push(ActivePlugin { run, ctx });
            }
        }
        if plugins.is_empty() {
            return Ok(None);
        }
        // Its own conversation, never a fork's parent's.
        let request = Settings {
            lineage: Some(Lineage {
                path: id.0.to_string(),
                parent: None,
            }),
            ..request
        };
        let session = agent.0.llm.open(request).await?;
        let (_steer, steering) = mpsc::unbounded_channel();
        let runner = Runner {
            // Idle, the run has ended already: nothing here ends it.
            record: RunRecord::running(store.clone(), id.clone()),
            run: id.clone(),
            parent: None,
            agent: agent.0.name.clone(),
            call: None,
            tools: Arc::new(Toolbox::new(Vec::new(), agent.0.sources.clone())),
            plugins,
            limits: agent.0.limits,
            session,
            store: store.clone(),
            events,
            steering,
            cancel,
            clock: agent.0.clock.clone(),
            history,
            prelude: Vec::new(),
            with_input: Vec::new(),
            reports: shared.reports,
            last_seq: shared.last_seq,
            charged: shared.charged,
            workflow: None,
            children: Arc::default(),
            retry: agent.0.retry,
            warmup: false,
            idle: true,
            turns_before: u32::try_from(record.turns).unwrap_or(u32::MAX),
            context_window: agent.0.context_window,
            context_mirror: None,
            symbolic_io: agent.0.symbolic_io.clone(),
            context_blocks: 0,
        };
        Ok(agent
            .0
            .driver
            .compact_idle(crate::runner::driver::IdleRun(runner))
            .await?)
    }
}

/// What [`Resumed::compact_idle`] did: the plugin that rewrote the
/// transcript, and the transcript's estimated tokens before and after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compacted {
    pub plugin: Arc<str>,
    pub tokens_before: u64,
    pub tokens_after: u64,
}

/// An agent as a tool. See [`Agent::as_tool`].
pub struct SubAgent {
    agent: Agent,
    /// Whether each call forks the calling run.
    fork: bool,
    name: String,
    description: String,
    parameters: Value,
}

#[async_trait]
impl AgentTool for SubAgent {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        Ok(self.ask(args, ctx).await?)
    }
}

impl SubAgent {
    /// Each call forks the calling run instead of starting blank. The
    /// sub-agent inherits the caller's stored transcript, then the turn
    /// that made the call with an output for each of its calls (see
    /// `fork_prelude`), then its input.
    pub fn forking(mut self) -> Self {
        self.fork = true;
        self
    }

    fn launch_for(
        &self,
        ctx: &ToolCtx,
        scope: &crate::tool::RunScope,
        cancel: CancellationToken,
        events: Events,
    ) -> Launch {
        let (fork_seq, prelude) = if self.fork {
            let prelude = fork_prelude(&scope.turn, &scope.call, &self.name);
            (Some(scope.stored), prelude)
        } else {
            (None, Vec::new())
        };
        Launch {
            start: Start::New(NewStart {
                prelude,
                ..NewStart::of(RunKind::Subagent {
                    parent: ctx.run.0.to_string(),
                    fork_seq,
                })
            }),
            parent: Some(ctx.run.clone()),
            workflow: scope.workflow.clone(),
            cancel,
            text_format: None,
            events,
            call: Some(scope.call.clone()),
        }
    }

    /// Runs the child to its end, and answers with its last text.
    async fn ask(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, SubAgentError> {
        let Some(scope) = ctx.scope.clone() else {
            return Err(SubAgentError::NotInRun);
        };
        let input = args["input"].as_str().unwrap_or_default().to_owned();
        let launch = self.launch_for(
            &ctx,
            &scope,
            ctx.cancel.child_token(),
            Events::Forward(scope.events.clone()),
        );
        let outcome = self
            .agent
            .launch(launch, Prompt::new(input), &scope.store)
            .outcome()
            .await?;
        *scope.children.lock().expect("not poisoned") += &outcome.usage;
        match &outcome.stop {
            StopReason::Stop => Ok(ToolOutput {
                details: Some(json!({ "run": outcome.run.0.as_ref() })),
                ..ToolOutput::text(outcome.text)
            }),
            stop => Err(SubAgentError::Stopped {
                name: self.name.clone(),
                stop: stop.clone(),
                text: outcome.text,
            }),
        }
    }
}

impl fmt::Debug for SubAgent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SubAgent")
            .field("name", &self.name)
            .field("agent", &self.agent)
            .finish()
    }
}

/// How a run relates to the rest of its workflow.
struct Launch {
    start: Start,
    parent: Option<RunId>,
    workflow: Option<Arc<str>>,
    cancel: CancellationToken,
    /// The `text.format` of a typed run.
    text_format: Option<Value>,
    events: Events,
    /// The parent's tool call that starts the run: a sub-agent's.
    call: Option<Arc<str>>,
}

/// A new run, or a stored one going on: a resumed run is as it was
/// stored, so it takes nothing a new one is given.
enum Start {
    New(NewStart),
    /// Go on with this stored run.
    Resume(RunId),
}

/// A fresh identity for resources that must exist before the first
/// turn. Starting consumes the reservation. Dropping it writes no run.
pub struct NewSession(NewStart);

impl NewSession {
    pub fn reserve() -> Self {
        Self(NewStart::of(RunKind::Root))
    }
    pub fn id(&self) -> &RunId {
        &self.0.id
    }
    pub fn start(
        self,
        agent: &Agent,
        input: impl Into<Input>,
        store: &Store,
    ) -> Run {
        let input = input.into();
        agent.launch(
            Launch::starting(Start::New(self.0), input.workflow.as_deref()),
            input.prompt(),
            store,
        )
    }
}

struct NewStart {
    id: RunId,
    kind: RunKind,
    /// Whether the run joins its parent run's workflow.
    inherit_workflow: bool,
    /// Turns it starts after: a fork's, from its parent.
    turns_before: u32,
    /// Messages it stores as its own before its input.
    prelude: Vec<Message>,
}

impl NewStart {
    fn of(kind: RunKind) -> Self {
        Self {
            id: RunId(uuid::Uuid::now_v7().to_string().into()),
            kind,
            inherit_workflow: false,
            turns_before: 0,
            prelude: Vec::new(),
        }
    }
}

/// Where a run's events go.
#[derive(Clone)]
enum Events {
    /// To its own subscriber, through [`Run::events`].
    Own,
    /// To its parent's subscriber, if the parent still has one.
    Forward(Option<mpsc::Sender<RunEvent>>),
}

impl Launch {
    fn root(workflow: Option<&str>) -> Self {
        Self::starting(Start::New(NewStart::of(RunKind::Root)), workflow)
    }

    fn starting(start: Start, workflow: Option<&str>) -> Self {
        Self {
            start,
            parent: None,
            workflow: workflow.map(Into::into),
            cancel: CancellationToken::new(),
            text_format: None,
            events: Events::Own,
            call: None,
        }
    }
}

/// The Responses `text.format` that constrains the final message to
/// `T`: its schema in strict form, named after the type.
fn text_format<T: JsonSchema>() -> Result<Value, AgentError> {
    let schema = serde_json::to_value(schemars::schema_for!(T))
        .expect("a generated schema is valid JSON");
    let strict = to_strict(&schema)
        .map_err(|error| AgentError::OutputSchema(error.to_string()))?;
    Ok(json!({
        "type": "json_schema",
        "name": format_name(&T::schema_name()),
        "schema": strict,
        "strict": true,
    }))
}

/// A `text.format` name: 1–64 characters from `[A-Za-z0-9_-]`.
fn format_name(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    if name.is_empty() {
        "output".to_owned()
    } else {
        name
    }
}

/// Parses a typed run's final message.
fn parse_output<T: DeserializeOwned>(
    outcome: Outcome,
) -> Result<Typed<T>, AgentError> {
    match serde_json::from_str(&outcome.text) {
        Ok(value) => Ok(Typed { value, outcome }),
        Err(error) => Err(AgentError::Output {
            outcome: Box::new(outcome),
            message: error.to_string(),
        }),
    }
}

async fn run_task(
    agent: Agent,
    id: RunId,
    input: Prompt,
    store: Store,
    launch: Launch,
    events: Option<mpsc::Sender<RunEvent>>,
    steering: mpsc::UnboundedReceiver<Prompt>,
) -> Result<Outcome, AgentError> {
    let mut tools = Vec::with_capacity(agent.0.tools.len());
    for (tool, owner) in &agent.0.tools {
        tools.push((tool.clone(), *owner, Arc::new(compile(tool.as_ref())?)));
    }
    // A resumed run is reopened as it was stored: its kind, workflow and
    // turns. It goes on on this agent's model, which may be another.
    // Only a new run is created, and only it has a parent run to read
    // its workflow from or fork, and a prelude.
    let (kind, workflow, fork, parent_run, turns_before, mut prelude, before) =
        match launch.start {
            Start::Resume(run) => {
                // How it had ended, to put back if it cannot start.
                let before = store.run(&run.0).await?.map(|before| Ending {
                    status: before.status,
                    result: before.result,
                    error: before.error,
                });
                let record = store.reopen_run(&run.0, &agent.0.model).await?;
                let turns = u32::try_from(record.turns).unwrap_or(u32::MAX);
                (
                    record.kind,
                    record.workflow_id,
                    false,
                    None,
                    turns,
                    Vec::new(),
                    before,
                )
            }
            Start::New(start) => {
                let mut workflow =
                    launch.workflow.as_deref().map(str::to_owned);
                let parent_run = match &start.kind {
                    RunKind::Root => None,
                    RunKind::Fork { parent, .. }
                    | RunKind::Subagent { parent, .. } => Some(parent.clone()),
                };
                if start.inherit_workflow
                    && let Some(parent) = &parent_run
                {
                    let record = store.run(parent).await?;
                    let record = record.ok_or_else(|| {
                        AgentError::Store(StoreError::UnknownRun(
                            parent.clone(),
                        ))
                    })?;
                    workflow = record.workflow_id;
                }
                let fork = matches!(
                    start.kind,
                    RunKind::Fork { .. }
                        | RunKind::Subagent {
                            fork_seq: Some(_),
                            ..
                        }
                );
                store
                    .create_run(&NewRun {
                        id: &id.0,
                        workflow_id: workflow.as_deref(),
                        agent: &agent.0.name,
                        kind: start.kind.clone(),
                        model: &agent.0.model,
                        turns: i64::from(start.turns_before),
                    })
                    .await?;
                (
                    start.kind,
                    workflow,
                    fork,
                    parent_run,
                    start.turns_before,
                    start.prelude,
                    None,
                )
            }
        };
    // From here the run is `running`, and however it stops, its record
    // ends.
    let resumed = before.is_some();
    let record = match before {
        Some(before) => RunRecord::reopened(store.clone(), id.clone(), before),
        None => RunRecord::running(store.clone(), id.clone()),
    };
    let workflow: Option<Arc<str>> = workflow.map(Into::into);

    let shared = agent.run_shared(
        id.clone(),
        launch.parent.clone(),
        &store,
        launch.cancel.clone(),
    );
    // A fork starts from its inherited transcript, a resumed run from
    // its own, and from the latest context rewrite in it, if any.
    let (mut history, last_rewrite) = if fork || resumed {
        let entries = match store.transcript(&id.0).await {
            Ok(entries) => entries,
            Err(error) => {
                return Err(record
                    .fail_to_start(AgentError::Store(error))
                    .await);
            }
        };
        match messages(entries) {
            Ok(loaded) => loaded,
            Err(error) => {
                return Err(record
                    .fail_to_start(AgentError::Store(error))
                    .await);
            }
        }
    } else {
        (Vec::new(), None)
    };
    let call = launch.call;
    keep_own_reasoning(&mut history, &agent.0.model);
    keep_own_reasoning(&mut prelude, &agent.0.model);
    let mut plan = RunPlan::new(
        input.text,
        input.images,
        agent.0.instructions.clone(),
        agent.0.reasoning,
        agent.0.model.clone(),
        kind,
        workflow.clone(),
    );
    plan.set_inherited_tokens(
        estimate_context_tokens(&history)
            + prelude.iter().map(estimate_message_tokens).sum::<u64>(),
    );
    for (tool, owner, schema) in tools {
        plan.push_tool(tool, owner, Some(schema));
    }
    let mut plugins = Vec::with_capacity(agent.0.plugins.len());
    for (index, plugin) in agent.0.plugins.iter().enumerate() {
        plan.set_starting(Some(index));
        let ctx = shared.ctx(plugin.name());
        let records = match plugin_records(&store, &id, plugin.name()).await {
            Ok(records) => records,
            Err(error) => {
                return Err(
                    fail_start(&record, &mut plugins, &history, error).await
                );
            }
        };
        plan.set_records(records);
        plan.set_last_rewrite(
            last_rewrite
                .as_ref()
                .filter(|(by, _)| by == plugin.name())
                .map(|(_, details)| details.clone()),
        );
        match plugin.start(&mut plan, &ctx).await {
            Ok(run) => plugins.push(ActivePlugin { run, ctx }),
            Err(error) => {
                let error = AgentError::Plugin {
                    plugin: plugin.name().to_owned(),
                    message: crate::error::describe(&error),
                };
                return Err(
                    fail_start(&record, &mut plugins, &history, error).await
                );
            }
        }
    }

    plan.set_starting(None);
    let with_input: Vec<Entry> = plan
        .take_with_input()
        .into_iter()
        .map(|(index, body)| Entry::Plugin {
            plugin: agent.0.plugins[index].name().to_owned(),
            body: body.to_string(),
        })
        .collect();
    if let Some(external) = agent
        .0
        .external
        .as_ref()
        .and_then(|resolver| resolver.resolve(&agent.0.model))
    {
        let lineage = Lineage {
            path: id.0.to_string(),
            parent: parent_run.filter(|_| fork),
        };
        let settings = Settings {
            model: agent.0.model.clone(),
            instructions: plan.instructions.clone(),
            tools: Vec::new(),
            reasoning: plan.reasoning,
            speed: agent.0.speed,
            text_format: launch.text_format,
            max_output_tokens: None,
            lineage: Some(lineage),
        };
        let first = first_message(plan.context, plan.input, plan.images);
        let session = crate::external::ExternalRunSession::new(
            crate::external::ExternalRunInit {
                run: id.clone(),
                parent: launch.parent,
                agent: agent.0.name.clone(),
                call,
                model: agent.0.model.clone(),
                instructions: plan.instructions,
                reasoning: plan.reasoning,
                input: first,
                working_dir: agent
                    .0
                    .working_dir
                    .clone()
                    .or_else(|| agent.0.context_mirror_dir.clone()),
                resumed,
                plugins,
                store,
                record: record.clone(),
                events,
                steering,
                cancel: launch.cancel,
                clock: agent.0.clock.clone(),
                history,
                prelude,
                with_input,
                last_seq: shared.last_seq,
                reports: shared.reports,
                charged: shared.charged,
                turns_before,
                settings,
            },
        );
        let result = match external.run(session).await {
            Ok(result) => result,
            Err(error) => return Err(record.fail(error.into()).await),
        };
        return Ok(Outcome {
            run: id,
            text: result.text,
            stop: result.stop,
            usage: result.usage,
            last_seq: result.last_seq,
            request: result.request,
            finish_reports: result.finish_reports,
        });
    }
    // Tools plugins added are compiled now; the run's tools are fixed.
    let mut tools = Vec::new();
    for (tool, entry) in plan.take_tools() {
        let schema = match entry.schema {
            Some(schema) => schema,
            None => match compile(tool.as_ref()) {
                Ok(schema) => Arc::new(schema),
                Err(error) => {
                    return Err(fail_start(
                        &record,
                        &mut plugins,
                        &history,
                        error,
                    )
                    .await);
                }
            },
        };
        tools.push(LoopTool {
            tool,
            schema,
            owner: entry.owner,
        });
    }
    let tools = Arc::new(Toolbox::new(tools, agent.0.sources.clone()));
    let lineage = Lineage {
        path: id.0.to_string(),
        parent: parent_run.filter(|_| fork).filter(|_| {
            last_model(&prelude, &history) == Some(agent.0.model.as_str())
        }),
    };
    let settings = agent.settings(&plan, &tools, launch.text_format, lineage);
    let session = match agent.0.llm.open(settings).await {
        Ok(session) => session,
        Err(error) => {
            let error = AgentError::Llm(error);
            return Err(
                fail_start(&record, &mut plugins, &history, error).await
            );
        }
    };
    let context_blocks = plan.context.len();
    let first = first_message(plan.context, plan.input, plan.images);
    let result = Runner {
        record: record.clone(),
        run: id.clone(),
        parent: launch.parent,
        agent: agent.0.name.clone(),
        call,
        tools,
        plugins,
        limits: agent.0.limits,
        session,
        store,
        events,
        steering,
        cancel: launch.cancel,
        clock: agent.0.clock.clone(),
        history,
        prelude,
        with_input,
        reports: shared.reports,
        last_seq: shared.last_seq,
        charged: shared.charged,
        workflow,
        children: Arc::default(),
        retry: agent.0.retry,
        warmup: agent.0.warmup,
        idle: false,
        turns_before,
        context_window: agent.0.context_window,
        context_mirror: agent.0.context_mirror_dir.as_deref().map(|dir| {
            let mirror = crate::context_mirror::ContextMirror::new(dir);
            match agent.0.crew_mirror_dir.as_deref() {
                Some(parent_dir) => mirror.with_crew_mirror_path(
                    crate::context_mirror::crew_mirror_path(parent_dir, &id.0),
                ),
                None => mirror,
            }
        }),
        symbolic_io: agent.0.symbolic_io.clone(),
        context_blocks,
    };
    let result = match agent
        .0
        .driver
        .run(crate::runner::driver::LoopRun(result), first)
        .await
    {
        Ok(result) => result,
        // A store write failed on the way: the run fails, unless its
        // ending was stored before.
        Err(error) => return Err(record.fail(error.into()).await),
    };
    Ok(Outcome {
        run: id,
        text: result.text,
        stop: result.stop,
        usage: result.usage,
        last_seq: result.last_seq,
        request: result.request,
        finish_reports: result.finish_reports,
    })
}

/// Fails a run that could not start: its record, then the `finish` of
/// each plugin that started, with the failure as the run's stop.
async fn fail_start(
    record: &RunRecord,
    plugins: &mut [ActivePlugin],
    transcript: &[Message],
    error: AgentError,
) -> AgentError {
    let stop = StopReason::Error(error.to_string());
    let error = record.fail_to_start(error).await;
    let finished = FinishedRun {
        transcript,
        stop: &stop,
        usage: &Usage::default(),
        text: "",
    };
    for plugin in plugins {
        plugin.run.finish(&finished, &plugin.ctx).await;
    }
    error
}

/// A tool's compiled argument schema.
fn compile(tool: &dyn AgentTool) -> Result<ArgumentSchema, AgentError> {
    ArgumentSchema::new(tool.parameters()).map_err(|error| AgentError::Schema {
        tool: tool.name().to_owned(),
        message: error.to_string(),
    })
}

/// A plugin's records along the run's fork chain, parsed.
async fn plugin_records(
    store: &Store,
    run: &RunId,
    plugin: &str,
) -> Result<Vec<Value>, AgentError> {
    let bodies = store.records(&run.0, plugin).await?;
    bodies
        .iter()
        .map(|body| serde_json::from_str(body))
        .collect::<Result<_, _>>()
        .map_err(|error| AgentError::Store(StoreError::Json(error)))
}

/// The run's first user message: the plan's context, then its input,
/// then the images sent with it. With no context and no images, it is
/// the input alone, as plain text.
fn first_message(
    context: Vec<String>,
    input: String,
    images: Vec<ImageContent>,
) -> UserContent {
    Prompt::content(
        context.into_iter().chain(std::iter::once(input)).collect(),
        images,
    )
}

/// What a forking sub-agent stores before its input: its caller's turn,
/// which the caller stores only once its tools are done, and an output
/// for each of that turn's calls, so the sub-agent sees the whole batch
/// and knows its own part in it. `call` is one of them, or a call one of
/// them made, as a script does. `tool` is the sub-agent's tool name:
/// calls to it are its siblings.
fn fork_prelude(
    turn: &AssistantMessage,
    call: &str,
    tool: &str,
) -> Vec<Message> {
    let outputs = turn.content.iter().filter_map(|block| match block {
        AssistantBlock::ToolCall(each) => {
            let text = if each.id == call {
                "You are the sub-agent running this call. Your task \
                 follows: do that task alone, then answer with what you \
                 did."
            } else if is_nested_in(call, &each.id) {
                "You are a sub-agent this call started. Your task follows: \
                 do that task alone, then answer with what you did."
            } else if each.name == tool {
                "Another sub-agent runs this call."
            } else {
                "This call's result is not available to you."
            };
            Some(Message::ToolResult(ToolResultMessage {
                tool_call_id: each.id.clone(),
                tool_name: each.name.clone(),
                content: vec![InputBlock::Text(TextContent {
                    text: text.to_owned(),
                    text_signature: None,
                })],
                details: None,
                meter: None,
                is_error: false,
                timestamp: turn.timestamp,
            }))
        }
        _ => None,
    });
    std::iter::once(Message::Assistant(turn.clone()))
        .chain(outputs)
        .collect()
}

/// The model of the last assistant message a run inherits: its
/// prelude's, else its history's.
fn last_model<'a>(
    prelude: &'a [Message],
    history: &'a [Message],
) -> Option<&'a str> {
    history
        .iter()
        .chain(prelude)
        .rev()
        .find_map(|message| match message {
            Message::Assistant(assistant) => Some(assistant.model.as_str()),
            _ => None,
        })
}

/// Drops the reasoning of the assistant messages another model wrote,
/// and keeps the rest of them: reasoning goes back only to the model
/// that wrote it, as a fork or a resumed run on another model would
/// otherwise send it.
fn keep_own_reasoning(messages: &mut [Message], model: &str) {
    for message in messages {
        if let Message::Assistant(assistant) = message
            && assistant.model != model
        {
            assistant
                .content
                .retain(|block| !matches!(block, AssistantBlock::Thinking(_)));
        }
    }
}

/// The latest context rewrite in a transcript: the plugin that made it,
/// and its details.
type LatestRewrite = (String, Value);

/// The messages of a stored transcript, and the latest context rewrite
/// in it, if any: the plugin that made it, and its details.
///
/// A context entry is followed by the messages it rewrote the transcript
/// to.
fn messages(
    entries: Vec<Entry>,
) -> Result<(Vec<Message>, Option<LatestRewrite>), StoreError> {
    let mut rewrite = None;
    let mut messages = Vec::with_capacity(entries.len());
    for entry in entries {
        match entry {
            Entry::Message { body, .. } => {
                messages.push(serde_json::from_str(&body)?);
            }
            Entry::Context { plugin, body, .. } => {
                rewrite = Some((plugin, serde_json::from_str(&body)?));
            }
            // `Store::transcript` leaves plugin records out.
            Entry::Plugin { .. } => {}
        }
    }
    Ok((messages, rewrite))
}

/// One execution of an agent.
pub struct Run {
    id: RunId,
    events: Option<mpsc::Receiver<RunEvent>>,
    steer: mpsc::UnboundedSender<Prompt>,
    cancel: CancellationToken,
    task: JoinHandle<Result<Outcome, AgentError>>,
}

impl Run {
    pub fn id(&self) -> RunId {
        self.id.clone()
    }

    /// The run's events, in order, until `RunEnd`.
    pub fn events(&mut self) -> impl Stream<Item = RunEvent> + '_ {
        stream::poll_fn(move |cx| match &mut self.events {
            Some(events) => events.poll_recv(cx),
            None => std::task::Poll::Ready(None),
        })
    }

    /// Queues a user message for the run, with any images sent with it.
    /// A response being streamed is cut short for it (what had finished
    /// is kept, and its tool calls run); otherwise it is added after the
    /// current tool batch.
    pub fn steer(&self, message: impl Into<Prompt>) {
        let _ = self.steer.send(message.into());
    }

    /// Cancels the run. Running tools see the cancellation token.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// A handle that steers and cancels the run from elsewhere, such as a
    /// UI, while a task reads its events.
    pub fn control(&self) -> RunControl {
        RunControl {
            id: self.id.clone(),
            steer: self.steer.clone(),
            cancel: self.cancel.clone(),
        }
    }

    /// Waits for the run to end. Events not yet read are dropped, so a
    /// run nobody listens to never waits for a subscriber.
    pub async fn outcome(mut self) -> Result<Outcome, AgentError> {
        self.events = None;
        match (&mut self.task).await {
            Ok(result) => result,
            Err(_) => Err(AgentError::Panicked),
        }
    }
}

/// Steers and cancels a run without owning it; see [`Run::control`].
/// Cheap to clone. Does nothing once the run has ended.
#[derive(Clone)]
pub struct RunControl {
    id: RunId,
    steer: mpsc::UnboundedSender<Prompt>,
    cancel: CancellationToken,
}

impl RunControl {
    /// A control handle not attached to any live run, for tests that drive
    /// sub-agent lifecycle state directly.
    pub fn detached(id: RunId) -> Self {
        let (steer, _) = mpsc::unbounded_channel();
        Self {
            id,
            steer,
            cancel: CancellationToken::new(),
        }
    }

    pub fn id(&self) -> RunId {
        self.id.clone()
    }

    /// Like [`Run::steer`].
    pub fn steer(&self, message: impl Into<Prompt>) {
        let _ = self.steer.send(message.into());
    }

    /// Like [`Run::cancel`].
    pub fn cancel(&self) {
        self.cancel.cancel();
    }
}

impl fmt::Debug for RunControl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RunControl")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for Run {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Run")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A caller's turn with one call for each `(id, tool)`.
    fn calling(calls: &[(String, &str)]) -> AssistantMessage {
        AssistantMessage {
            content: calls
                .iter()
                .map(|(id, name)| {
                    AssistantBlock::ToolCall(heiko_ai::message::ToolCall {
                        id: id.clone(),
                        name: (*name).to_owned(),
                        arguments: Default::default(),
                        arguments_error: None,
                    })
                })
                .collect(),
            model: "m".into(),
            response_id: None,
            usage: Usage::default(),
            stop_reason: heiko_ai::message::StopReason::ToolUse,
            error_message: None,
            timestamp: 0,
        }
    }

    /// What a sub-agent started by `call` reads as each call's output.
    fn told(turn: &AssistantMessage, call: &str) -> Vec<String> {
        fork_prelude(turn, call, "spawn")[1..]
            .iter()
            .map(|message| match message {
                Message::ToolResult(result) => {
                    heiko_ai::message::text_of(&result.content)
                }
                other => panic!("an output: {other:?}"),
            })
            .collect()
    }

    /// A script's `spawn` has an id of its own, which is no call of the
    /// turn. Its sub-agent was told that no output was available, and
    /// never that it was the sub-agent.
    #[test]
    fn a_sub_agent_a_script_starts_is_told_it_is_one() {
        let turn = calling(&[
            ("call_1".into(), "codemode"),
            ("call_10".into(), "codemode"),
        ]);
        assert_eq!(
            told(&turn, "call_1/0"),
            [
                "You are a sub-agent this call started. Your task follows: \
                 do that task alone, then answer with what you did.",
                "This call's result is not available to you.",
            ]
        );
    }

    /// Whichever call of a turn starts a sub-agent, itself or through
    /// calls nested in it, that one call's output says so and no other's.
    #[hegel::test(test_cases = 200)]
    fn one_call_tells_a_sub_agent_that_it_is_its_own(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let tools: Vec<&str> = tc.draw(
            gs::vecs(gs::sampled_from(vec!["spawn", "codemode", "read"]))
                .min_size(1)
                .max_size(12),
        );
        let calls: Vec<(String, &str)> = tools
            .iter()
            .enumerate()
            .map(|(n, tool)| (format!("call_{n}"), *tool))
            .collect();
        let own = tc.draw(gs::integers::<usize>().max_value(calls.len() - 1));
        let path: Vec<u32> =
            tc.draw(gs::vecs(gs::integers::<u32>().max_value(20)).max_size(3));
        let call = path.iter().fold(calls[own].0.clone(), |id, n| {
            crate::runner::nested_id(&id, *n)
        });
        for (n, text) in told(&calling(&calls), &call).iter().enumerate() {
            assert_eq!(text.starts_with("You are "), n == own, "{n}: {text}");
        }
    }
}
