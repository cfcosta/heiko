# Plugins

- Status: implemented in `heiko_agent::plugin`; compaction is a plugin.
  The first four plugins are not built yet.
- Date: 2026-09-28

A plugin extends an agent from its own crate. It can add tools, shape a
run before it starts, check tool calls, rewrite the context between
turns, hold the run back from stopping, and act when the run ends.

This document defines those seams and checks them against the first
four plugins.

## Principles

- **Plugins are crates, linked at compile time.** heiko-agent is a
  library ([0001](../decisions/0001-library-not-product.md)). There is
  no dynamic loading, no discovery, no settings file and no command
  surface. A plugin is a value that the caller builds and passes to
  `Agent::plugin`.
- **The delta rule decides where each seam sits.** A run's
  instructions, tools and reasoning are fixed for the whole run, and any
  edit to the transcript forces one full resend
  ([openai-websocket.md](openai-websocket.md)). So:
  - settings change before the run opens its session. The one
    exception is the reasoning effort, which `before_request` may
    change before any turn. No model keeps its cache across such a
    change, so the next request goes in full and uncached;
  - a context rewrite replaces the working transcript and is stored,
    and it is not re-applied as a per-turn view (pi's `context` event).
    One rewrite costs one full resend, and the turns after it are deltas
    again;
  - every other seam leaves the request alone.
- **The run is the unit of state.** A plugin is shared by every run of
  an agent. For each run it creates a `PluginRun`, which holds that
  run's state and is called with `&mut self`, one call at a time. No
  plugin needs a lock keyed by run id.
- **Plugins pay their own way.** A plugin that calls a model reports the
  usage, and the usage counts toward the run's limits and outcome, as a
  sub-agent's does.
- **Built-ins use the same seams.** Compaction becomes the first plugin
  of the context seam. If the built-in cannot be written against a seam,
  the seam is wrong.

## The interfaces

### `Plugin`: one per agent

```rust
#[async_trait]
pub trait Plugin: Send + Sync + 'static {
    /// Names the plugin in events, errors and stored records.
    fn name(&self) -> &str;

    /// Tools the plugin adds to the agent. Read once, by `Agent::plugin`.
    fn tools(&self) -> Vec<Arc<dyn AgentTool>> {
        Vec::new()
    }

    /// Tools resolved by name when a tool calls one (see "Nested
    /// calls"). Read once, by `Agent::plugin`.
    fn tool_source(&self) -> Option<Arc<dyn ToolSource>> {
        None
    }

    /// Prepares one run and returns the plugin's state for it. Runs
    /// before the run opens its session, in registration order, so a
    /// later plugin sees what an earlier one set. An error fails the run
    /// with `AgentError::Plugin`.
    async fn start(
        &self,
        plan: &mut RunPlan,
        ctx: &PluginCtx,
    ) -> Result<Box<dyn PluginRun>, PluginError>;

    /// Prepares the plugin's part in an idle compaction (see "Idle
    /// compaction" below), or keeps it out: `None`, the default.
    async fn start_idle(
        &self,
        plan: &RunPlan,
        ctx: &PluginCtx,
    ) -> Result<Option<Box<dyn PluginRun>>, PluginError>;
}
```

`Agent::plugin(p)` adds `p.tools()` to the agent, keeps
`p.tool_source()`, and keeps `p`. It is the only way to extend an
agent.

### `RunPlan`: the only place settings change

```rust
pub struct RunPlan {
    /// The user's input. A plugin may rewrite it.
    pub input: String,
    /// Context put in front of the input, in one user message, in
    /// plugin order. The instructions stay the same across runs, so
    /// OpenAI's prompt cache still hits them.
    pub context: Vec<String>,
    pub instructions: Option<String>,
    pub reasoning: Option<ReasoningEffort>,
    // Read-only, through methods:
    // model(), kind() (root, fork or sub-agent), workflow(),
    // records(): this plugin's records along the fork chain, oldest
    //   first (see `PluginCtx::record`);
    // last_rewrite(): the details of the latest context rewrite the run
    //   inherits, when this plugin made it;
    // tools(): the run's tools so far (see "Nested calls").
}

impl RunPlan {
    /// Adds a tool for this run only (see "Nested calls").
    pub fn add_tool(&mut self, tool: Arc<dyn AgentTool>);
}
```

After every `start` has run, the loop builds the settings from the plan
and opens the session. Nothing changes them afterwards.

### `PluginRun`: one per plugin per run

Every method has a default that does nothing, so a plugin implements
only what it uses. The loop calls plugins in registration order; in
heiko, that is the registry's order, which each plugin declares (below,
"Declarations").

```rust
#[async_trait]
pub trait PluginRun: Send {
    /// May change the arguments (validated again) or block the call.
    /// An error blocks the call too. The first block wins.
    async fn before_tool(&mut self, call: &mut ToolCall, ctx: &PluginCtx)
        -> Result<Decision, PluginError> { Ok(Decision::Allow) }

    /// May change the output. The view holds the call (`view.call`),
    /// whether it failed, the transcript before its turn and the
    /// assistant message that made it. An error is reported as a
    /// `PluginError`.
    async fn after_tool_result(&mut self, view: &ToolResultView<'_>,
        output: &mut ToolOutput, ctx: &PluginCtx) -> Result<(), PluginError> { Ok(()) }

    /// Every run event, in order.
    async fn on_event(&mut self, event: &RunEvent, ctx: &PluginCtx) {}

    /// Called before each turn's request (not before its retries), with
    /// the transcript about to be sent, the model and the current
    /// effort. Returning an effort sets it for this request and the ones
    /// after it. The first plugin that picks one wins.
    async fn before_request(&mut self, view: &RequestView<'_>,
        ctx: &PluginCtx) -> Result<Option<ReasoningEffort>, PluginError> {
        Ok(None)
    }

    /// Offered the transcript at each turn boundary, and again on a
    /// context overflow. Returning a rewrite replaces the working
    /// transcript (see "Context rewrites").
    async fn rewrite_context(&mut self, view: &ContextView<'_>,
        ctx: &PluginCtx) -> Result<Option<Rewrite>, PluginError> { Ok(None) }

    /// Called on every plugin once a rewrite replaced the transcript,
    /// with the transcript it replaced: the last chance to keep what it
    /// dropped (heiko-memory saves notes here).
    async fn rewritten(&mut self, replaced: &[Message], rewrite: &Rewrite,
        ctx: &PluginCtx) -> Result<(), PluginError> { Ok(()) }

    /// Called when the model has answered with no tool calls and the run
    /// would stop. `Continue(text)` adds `text` as a user message and
    /// runs another turn, at most `Limits::max_continuations` times per
    /// run (default 3).
    async fn before_stop(&mut self, message: &AssistantMessage,
        ctx: &PluginCtx) -> Result<StopDecision, PluginError> {
        Ok(StopDecision::Stop)
    }

    /// Called once the run has ended and been stored, before its outcome
    /// is returned.
    async fn finish(&mut self, run: &FinishedRun<'_>, ctx: &PluginCtx) {}
}

pub enum StopDecision {
    Stop,
    Continue(String),
}

pub struct FinishedRun<'a> {
    pub transcript: &'a [Message],
    pub stop: &'a StopReason,
    pub usage: &'a Usage,
    pub text: &'a str,
}
```

### `PluginCtx`: what a plugin can reach

```rust
pub struct PluginCtx {
    pub run: RunId,
    pub parent: Option<RunId>,
    pub agent: Arc<str>,
    /// The run's token. Plugin model calls must observe it.
    pub cancel: CancellationToken,
    /// The agent's provider, for side requests such as distilling notes.
    /// Each request opens its own session and lane.
    pub llm: Arc<dyn Llm>,
    // private: usage sink, store handle, event sender, plugin name
}

impl PluginCtx {
    /// The plugin's name.
    pub fn plugin(&self) -> &str;
    /// The run's clock, for stamping messages a plugin makes.
    pub fn now(&self) -> Timestamp;
    /// The run's retry policy, for a plugin's own model requests.
    pub fn retry_policy(&self) -> RetryPolicy;
    /// Whether the provider accepts an output token ceiling on side requests.
    pub fn supports_output_token_limit(&self) -> bool;
    /// Asks the model once outside the run's conversation: its own
    /// session and lane, the run's retry policy and cancellation, every
    /// attempt's usage charged to the run. Compaction's summaries go
    /// through it.
    pub async fn ask(&self, settings: Settings, input: &[Message])
        -> Result<AssistantMessage, AskError>;
    /// The same side request, with admission before the first open and
    /// before each retry. Each admitted attempt reports usage and its
    /// end state, then releases its permit before retry backoff.
    pub async fn ask_observed(
        &self, settings: Settings, input: &[Message], observer: &dyn AskObserver
    ) -> Result<AssistantMessage, AskError>;
    /// Adds usage (cost included) to the run's total, which limits
    /// check, and to this plugin's own cost (`Store::plugin_costs`).
    /// The run emits it as `RunEvent::PluginCharged` before its next
    /// event.
    pub fn charge(&self, usage: &Usage);
    /// Reports `record` and stores it with the run, in one call: what
    /// an interface shows of a plugin, live and from history alike
    /// (ADR 0017). Plugins use it for everything they report. A record
    /// that is not stored is said on stderr.
    pub async fn publish(&self, record: &impl Serialize);
    /// `publish`, failing when the record is not stored.
    pub async fn try_publish(&self, record: &impl Serialize)
        -> Result<(), StoreError>;
    /// Stores a record for this plugin in the run's transcript. The
    /// model never sees it. Forks and resumed runs get it back in
    /// `RunPlan::records`.
    pub async fn record(&self, record: &impl Serialize)
        -> Result<(), StoreError>;
    /// The plugin's records along the run's fork chain as stored now:
    /// its own since the start, and any an interface stored for it
    /// meanwhile (heiko-goal's pause, extend and clear).
    pub async fn records(&self) -> Result<Vec<Value>, StoreError>;
}

/// Reads one of `plugin`'s records as its type. A body that does not
/// decode is `None`, and said on stderr once per plugin.
pub fn read_record<R: DeserializeOwned>(plugin: &str, body: &Value)
    -> Option<R>;
/// The bodies that decode, in order.
pub fn read_records<R: DeserializeOwned>(plugin: &str, bodies: &[Value])
    -> Vec<R>;
```

A plugin's records are one `#[serde(tag = "kind")]` enum, which its
agent half publishes and its UI fold reads.

`AskObserver::admit(attempt, cancel)` receives a 1-based attempt number
and returns a `Box<dyn AskPermit>` or a rejection string. Rejection becomes
`AskError::Admission` without opening a session or sending a request.
`AskPermit::report(&mut self, usage, end)` runs once for an admitted attempt;
`AskAttemptEnd` is `Finished`, `Cancelled`, `BrokeGrammar`, `NoTerminal`,
or `OpenFailed`. `Finished` includes terminal provider errors that may be
retried. A permit's `Drop` releases its slot even if the future is dropped
before `report`. Usage is charged to the run when the provider supplies it,
including on retryable errors. A partial stream may have no usage to report;
its report then carries default `Usage`, without a fabricated charge.

`Settings::max_output_tokens: Option<u32>` adds an optional field to the
generic Responses request builder; `None` omits it. The current OpenAI
ChatGPT route strips this field and reports
`supports_output_token_limit() == false`. Both `ask` and `ask_observed`
return `AskError::OutputLimitUnsupported` for `Some(...)` on an unsupported
provider, before observer admission or session open. A provider that opts
in may accept a ceiling, but it is not a hard dollar cap.

## Context rewrites

```rust
pub struct ContextView<'a> {
    pub transcript: &'a [Message],
    /// The loop's estimate (compaction.md, "Token estimate").
    pub tokens: u64,
    /// The model's context window, if known.
    pub window: Option<u64>,
    pub trigger: Trigger,
    pub turn: u32,
    /// The run's own conversation: `conversation.ask(input, ctx)` sends
    /// `input` on the run's session, so it goes on the run's connection
    /// with its instructions, tools and effort, and the part of `input`
    /// the transcript starts with reads the prompt cache.
    pub conversation: &'a dyn Conversation,
}

pub enum Trigger {
    /// After a turn, before the next request.
    TurnEnd,
    /// Before the first request of a run that starts on a transcript
    /// it inherited or goes on with: on another model, it may not fit.
    Start,
    /// The last request failed with `context_length_exceeded`.
    Overflow,
    /// The run is idle, and its prompt cache is about to lapse.
    Idle,
}

pub struct Rewrite {
    /// The new working transcript.
    pub messages: Vec<Message>,
    /// Plugin state to store with the rewrite: a summary, a ledger.
    pub details: Value,
}
```

- **At a turn boundary,** plugins are asked in order. The first one to
  return a rewrite wins that boundary, and the others are not asked
  again until the next one. Each plugin decides its own threshold,
  cooldown and cost.
- **On overflow,** plugins are asked in order, and the first rewrite
  wins, as between turns. The request is then retried once. Plugins are
  offered the context in the order they were added, so add cheap ones
  (pruning) before compaction (in heiko, `heiko-fast-compaction` comes
  before the tree and the summary among heiko-luau-plugins' built-ins); one that cannot free enough should
  decline and leave the overflow to the summary. The loop does not re-estimate after a rewrite: the
  estimate anchors on the last reported usage, which a kept message can
  still carry, so "fits the window" would not be reliable.
- **The loop checks every rewrite.** Every kept tool result must have
  its call, every kept call must have its result, and the last message
  must stay (it is the one the next request answers). A rewrite that
  fails the check is dropped and reported as an event, and the run goes
  on with the old transcript.
- **Storage.** A rewrite is stored in one write, as a `context` entry
  with the plugin's details, a layout that points at the messages it
  kept, and what it did (tokens before and after, and its trigger),
  followed by only the messages it made or changed
  ([storage.md](storage.md)). Loading a transcript replays the
  rewrites.
  Compaction's rewrite is a `context` entry from `heiko-luau-plugins`,
  naming `heiko-compaction`, whose first message is the summary.
- **Resuming.** A fork gets the details of the latest rewrite it
  inherits from `RunPlan::last_rewrite`, when its plugin made it. A
  Luau plugin keeps what it needs in its state instead, which a fork
  inherits: compaction resumes its summary and file lists from there,
  and fast pruning its ledger. No plugin heiko comes with reads
  `last_rewrite` now.
- **Events.** `ContextRewritten { run, plugin, tokens_before,
  tokens_after, trigger }` marks each rewrite.
- **Idle compaction.** `Resumed::compact_idle(request, store, events,
  cancel)` offers a finished run's transcript for a rewrite with
  `Trigger::Idle`, and stops. `request` is the settings the run's last
  request went with (`Outcome::request`): the session opens with them,
  so a summary asked in `ContextView::conversation` reads the cache
  that request left. Only plugins whose `start_idle` returns a run take
  part, and `plan` shows them the run as stored, with no input; no
  plugin's `start` runs, so nothing a start does (an effort picked, a
  memory search, a record) happens, and the settings stay the last
  request's. heiko-luau-plugins takes part, for heiko-compaction and
  heiko-memory: one summarizes, the other keeps what the summary drops. The rewrite is stored as any
  is; no message is added, the run stays finished, and its events are
  only the rewrite's (`ContextRewritten`, and what plugins charged,
  reported or failed at). Cancelling it stores nothing that was not
  stored. See [compaction.md](compaction.md), "Idle compaction".

## Where each seam sits in the loop

```
start run
  ├─ Plugin::start (each, in order)    ← RunPlan: input, context, settings
  ├─ open session with the plan's settings, store the input
  ├─ inherited or resumed transcript? rewrite_context(Start)
  └─ loop
       ├─ before_request (each)          → the turn's effort
       ├─ respond                        (overflow → rewrite_context(Overflow), retry once)
       ├─ tool calls: before_tool → run → after_tool_result
       ├─ store the turn
       ├─ no calls? before_stop (each) → Continue(text) adds a user message
       ├─ limits / cancel / steering
       └─ rewrite_context(TurnEnd)       → store, rewritten (each), next request goes in full
  ├─ store the outcome
  └─ PluginRun::finish (each)

compact an idle run
  ├─ Plugin::start_idle (each, in order; None keeps it out)
  ├─ open session with the last request's settings
  └─ rewrite_context(Idle)              → store, rewritten (each)
```

`on_event` sees every event throughout.

## The shared decider client: `heiko-decide`

Three of the four plugins ask the decider (TypeSafe's System One model) for
decisions, so the client is its own small crate, not code copied three
times. It is built: `crates/plugins/heiko-decide`. Plugins take an `impl Decider`
(the trait), so tests answer with `heiko_decide::fake::FakeDecider` and
production uses the HTTP client, `heiko_decide::TypeSafe`.

heiko-decide is a plugin too (ADR 0045). The kernel names no decider: heiko-decide
keeps the TypeSafe key (`typesafe-key` in heiko's config directory), and
gives the plugins that declare its service (`heiko_decide::SERVICE`,
`heiko.decide`) the client, counted (`Metered`), while there is a key
(`HostHalf::provide`). Its section of the Models screen, and its own
page (`heiko_decide::key_page`, which other plugins' buttons link to), take
the key in a secret field and show what the decider did this session. Another
plugin's view reads whether a key is saved with `heiko_decide::keyed`, from
heiko-decide's data. Tests give it a decider in place of TypeSafe's with
`Host::with_service(heiko_decide::Upstream(decide))`.

- **API.** One call: `POST https://api.typesafe.ai/v1/systemone` with
  `{ model, state, questions }`. The answers come back under the
  question ids, with `usage { input_tokens, output_tokens }`.
- **Types.** One Rust type per question kind:
  - `Choice`: pick one option, with a probability for each and a
    confidence;
  - `Score`: ordered levels (at most 10), with probabilities and a
    confidence;
  - `Predicate`: the probability that a yes/no statement is true.
    A request is a builder over a shared state, so several questions go
    in one round trip, as TypeSafe's docs recommend.
- **Answers are checked when read** (`Response::predicate`, `choice`,
  `score`): a missing answer, one of the wrong kind, or a probability
  outside `[0, 1]` is an error, never a default.
- **Limits.** The client does not estimate tokens: TypeSafe's limits
  (64k per request, 32k for the state plus the longest question) are
  the plugin's to respect, as fast compaction does with its own
  budgets. Text only.
- **Errors.** Transport errors leave the URL out, and error statuses
  drop the body, which can echo the request.
- **Retries.** 429, 503 and 529 are retried, honoring `retry-after`,
  under heiko-ai's `RetryPolicy`.
- **Cost.** Input tokens only; output is free. The decider 1.13 costs $0.042
  per million input tokens. The client returns `Usage` with the cost
  filled in, which a plugin passes to `ctx.charge`.
- **Key.** Given explicitly, or read with `from_env()` from
  `TYPESAFE_API_KEY`. It never shows in `Debug`.
- **TLS.** rustls with `ring` and Mozilla's roots, as for OpenAI: no
  system certificate store.
- **Confidence.** Every answer exposes `confidence` (Choice and Score)
  or its probability (Predicate). Plugins take thresholds as settings and
  have a low-confidence fallback. They never act on an unsure answer
  as if it were sure.

## A plugin's UI

`heiko-agent`'s `Plugin` has no UI. In this repository, each plugin has
two halves (`heiko-ui-plugin`). Its `UiPlugin` folds what it publishes
(`PluginCtx::publish`) into its state for the run, live and from
history alike, and adds its pages and contributions to the interface
at extension points. Its `HostHalf` builds its agent plugin for a run,
and keeps what the plugin needs on the host. `heiko-plugins` lists the
plugins, the one place they are named; `heiko-ui` gives each its host
half (`Registry::host`), installs them, and builds a run's plugins only
through that registry
([0030](../decisions/0030-host-halves-are-crates.md)). `heiko-ui-remote`,
the kernel, names and links none: a process that installs nothing, a
phone, has none ([0046](../decisions/0046-the-phone-draws-what-the-computer-builds.md)),
and `tests/core_names_no_plugin.rs` checks that neither its sources
outside their tests nor heiko-phone's name a plugin crate, a plugin's
name or its tools, and that neither links one.

A phone draws each plugin view from what the computer builds for it
(`Workspace::build_view` of a `ViewKey`): it asks for the views it drew
without, the computer pushes those whose answer changed, and the phone
asks again for every view it has after a snapshot and whenever it
reaches the computer again, since what was pushed while it was away
reached nobody. Once a phone's last connection closes, the phone
server says it left (`ServerEvent::Left`) and the computer builds no
view for it until it asks again (`Workspace::forget_phone`). `heiko-ui`'s `tests/plugins_model.rs` checks it, with the
rest of how plugins compose (see [testing](testing.md#heiko-ui)).

A slot (`heiko_ui_plugin::slots`, ADR 0045) is a role one plugin fills,
such as `heiko.vcs` or `heiko.forge`. Each plugin's `HostHalf::fill` offers
what it can fill; `hosted::fills` gathers every offer. When several
plugins can fill a slot, the first in the slot's order fills it: the
order `heiko-plugins` declares with `Registry::slot_order`, then by name,
never the registration order. The Plugins screen lists such slots under
Roles; picking another plugin there sets the UI state's
`slots::PICKS` key for the slot, which the host applies at once
(`Fills::pick`) and again from `ui.json` as it starts, and which phones
show like any UI state.

### Declarations

Each plugin declares itself in one place, `UiPlugin::declaration`
(`heiko_ui_plugin::Declaration`, ADR 0045):

- `after` / `before`: the plugins it comes after or before. The
  registry puts plugins in that order, the rest by name
  (`declare::order`), so the order `heiko-plugins` lists them in never
  counts; a cycle panics as the registry is built, naming two plugins
  in it. A name not in the registry orders nothing.
  `heiko-plugins/tests/declared.rs` checks that every name is one of
  heiko's and that the order keeps them all. That order is the order of
  every hook, of each plugin's part of a prompt, and of contributions
  among equals.
- `seams`: where it steps into a run (`Seam`: `tools`, `start`,
  `start_idle`, `before_request`, `before_tool`, `after_tool`,
  `on_event`, `rewrite`, `rewritten`, `before_stop`, `finish`). The
  registry wraps every agent plugin a host half gives
  (`HostHalf::agent_plugins`, `run_tools`) in the kernel's gate
  (`gate::gate`), which calls only those. `start` is always called, for
  the plugin's part in the run; what it changes of the plan counts only
  with `Seam::Start`.
- `fills`: the slots it can fill. `Fills::fill` refuses any other, and
  says so.
- `services`: the host services it takes, by name
  (`services::names`, such as `heiko.decide` or `heiko.workspace-dir`). The
  host offers each named service with `Services::offer`; the registry
  hands each plugin's host half a view (`Services::scoped`, through
  `RunCtx` and `HostCx`) without the services it did not declare, and
  says once which one it reached. The kernel's own values
  (`Services::with`: the home and config directories, saved settings,
  jobs) go to every plugin.
- `provides`, `tools`, `store`, `network`, `secrets`, `reads`: what else
  it reaches. For a plugin built into heiko these are statements, not
  fences.

The registry puts the declaration's reach in the plugin's catalog
entry (`PluginInfo::reach`), and the Plugins screen shows it on the
plugin's About tab: its seams, then each kind of reach it declares.

A plugin gives other plugins a service with `HostHalf::provide`, called
each time the host builds its context or a run's, so what it gives can
change (heiko-decide gives `heiko.decide` only while a key is saved);
`Provide::offer` refuses a name the declaration does not list in
`provides`. A slot the host needs before any host state is made
(`heiko.store`, which every host state is made with) is filled by
`HostHalf::fill_early`, from the half alone, and read with
`hosted::early_fills`; the rest by `HostHalf::fill`. The slots so far:
`heiko.vcs` (heiko-vcs), `heiko.forge` (heiko-github, through heiko-luau-plugins), `heiko.notify`
(heiko-notify), `heiko.title` (heiko-titles), `heiko.store` (heiko-sqlite) and
`heiko.provider` (heiko-chatgpt) and `heiko.compaction` (heiko-compaction-chain;
the gate turns off the rewrites of a plugin it does not name).
heiko-titles and heiko-compaction-chain are Luau (ADR 0050):
heiko-luau-plugins fills their slots for them. A plugin's setup step may come first
(`SetupAt::Model`), be `required`, and say how its link to a service
stands (`SetupView::link`), which the handshake above it draws.

A plugin declares the kinds of heiko's own repository it keeps
(`UiPlugin::repo_kinds`, `heiko_ui_plugin::kinds::KindHost`): the
directory beside the clones', one repository or one per folder, the
files one starts with, whether its runs are kept in (only the plugin's
own launcher, and no commands without one) and which plugins its runs
leave out. The host lists them as it starts and makes one on
`Conversations::make_repo`; heiko-agents keeps agents' repositories and
heiko-luau-plugins the plugins repository.

- **The host half.** A plugin whose host half brings what the
  interface does not need keeps it in a crate of its own,
  `heiko-<plugin>-host`: heiko-codemode (Luau), heiko-luau-plugins, heiko-vcs
  (jj-lib, gix), heiko-mcp (rmcp), heiko-tools (the tools). The plugin's crate keeps its records, their fold, its
  views and the shapes they read (`details` modules, heiko-mcp's
  `info`). heiko-direnv keeps its behind a default `host` feature; the rest,
  which are light, beside their `UiPlugin`. `heiko-ui-remote` depends on
  no plugin crate at all, so neither it nor a phone links one.

- **The fold.** `UiPlugin::State` implements `Fold`: its `Record` is
  the plugin's record enum, `apply(&mut self, record, run)` folds one,
  and `rewritten(&mut self, details, run)` folds the details of the
  context rewrite a run's history starts at (`REWRITE`). The registry
  decodes each body; one that does not decode is skipped, and said
  once per plugin. `()` folds nothing.
- **Host and window state.** `HostHalf::Host: PluginHost` is made once
  with `new(cx: &HostCx)`; any `Default` type is one. What a window
  keeps of a plugin (drafts, open sections, what an action answered) is
  its UI state, as data (ADR 0045): `ViewCx::ui_value` reads it and
  `Handle::set_ui` writes it, and `UiPlugin::reply` gets the plugin's
  `Handle` to keep an answer there.
- **Views and actions.** A plugin draws nothing itself (ADR 0045):
  every contribution, page, settings pane, popover and part of a card
  is a `tree::Node`, plain data the interface draws with its own
  pieces and widgets, on the computer and the phone alike. A view
  reads its `ViewCx` and returns the tree; it asks for nothing. The
  tree has the pieces the project's screens are drawn with (ADR 0075),
  each drawn by the kit piece of the boards it names: `Badge` (a
  count; `hot` when it needs the person), `Pill` (a word in an
  outline; `mono` for a code), `Status` (a state as its icon:
  working, done, met, stopped, ask, ready, flagged, held, goal or
  idle, with a count beside it when there is more than one; a state
  is never a word), `Bars` (a measure of 20 bars, calm or hot, with
  thresholds marked and labels under them), `Num`, `Say` (what is
  said to the person, as the chat's prose), `Figure`, `Change` (a
  change, an issue or a rule as one row, its id in a tag when
  `named`; several in a `Card` are one list), `RuleRow`, `Server` and `Tool`, `Note`, `Setting`, `Search`,
  `Ask` (a question that waits on the person, under the call that
  asks it: its text in the body face, its `answers` side by side, one
  under the other and each the whole width on a phone, then the rest)
  and `Step` (a call made inside another, ADR 0060); in Luau,
  `ui.badge(text, hot)`, `ui.pill(text, mono)`, `ui.status(state,
  count, label)`, `ui.bars(lit, { total, look, marks, labels })`,
  `ui.num`, `ui.say`, `ui.figure`, `ui.change(title, opts)`,
  `ui.rule_row(rule)`, `ui.server(server)`, `ui.tool(name)`,
  `ui.note(note)`, `ui.setting(label, children)`, `ui.search(id,
  opts)`, `ui.ask(text, answers, children)` and `ui.step`. A view's `status`, its line in the run's list
  of plugins, is words: `ui.status_line(text, detail)`. A button's
  kind is `primary` (the one thing to do), `plain` (the default) or
  `ghost` (a word in a bar or a row); its size is `small` (24 px, in
  a row or a card's foot), `medium` (the default: 28 px, in a bar or
  on a page) or `large` (30 px; a finger's 44 px on a phone). A
  `wide` button takes the whole width (`ui.button(label, action,
  args, kind, icon, size, wide)`).
  `Gap` is room between two pieces one under the other, `small`,
  `medium` or `large` (`ui.gap(size)`); a `Header` after other pieces
  has room over it already. A `Header` first in a page's tree is the
  page's bar: its `meta` (numbers, a `Status` with its total, or a
  `Row` of an icon and its total) and `actions` at the right; that of
  a page a Luau plugin draws too. In a `Stack`, rows that carry their
  own rule (`Note`, `RuleRow`, `Server`, `Setting`) touch. A `Row`
  of a `Status` or an `Icon` and then one piece of words (`Text`,
  `Rich`, `Mono`, `Toned` or a `Stack`) keeps the words beside the
  mark, wrapping there, never under it. On a phone `Segments` stay on
  one line that scrolls sideways, as `Tabs` do; wider, they wrap. A
  `Modal` lies over the screen it is drawn on, also where that screen
  is only part of the window (the phone preview, a phone's system
  bar). `Tabs` may
  have pieces `before` them on their row, the tabs at its right, such
  as the search of the list they filter (`ui.tabs(id, tabs, { before
  = { ui.search(...) } })`). `Bars` may have `labels`, small print under
  them, each from the bar at its index
  (`ui.bars(lit, { marks = { 16 }, labels = { { at = 16, text = "compacts" } } })`).
  `Segments` is a labelled choice: its choices side by side in one
  outline, the picked one raised, a click carrying out its action with
  its arguments and the choice's `value` (`ui.segments(choices,
  picked, action, args)`, a choice a string or `{ label, value }`).
  A tool call is a row of the chat (ADR 0064, ADR 0074): the tool's
  plugin gives a `Step` (`points::CARD`, a Luau tool's `step`) with its
  `subject`, its `receipt` (counts, a diff's `+N −M`, stamps or a
  measure) and its `body`: one of the forms the host draws, folds and
  cuts short with `+ N more` (`Code`, `Matches`, `Diff`, `Names`,
  `Output`, `Record`), or a `Tree` the plugin draws itself for a body
  the person works in. The host draws the tool's name, the subject and
  the folding. Of the receipt the line shows a diff's size and a stamp
  in a warning or danger tone; counts, measures and stamps that say all
  is well are not drawn there. A Luau plugin's view lays the same
  fields over a call's step, live, with `calls[call_id] = { subject,
  receipt, action, waits, line }` (`heiko-todo`'s receipt that
  says an issue was undone, and its undo on the issue's last call), and
  draws `badge` beside any call's line and `body` under it. `line =
  false` takes the line away: only the `body` shows, a note in the
  call's place, and with no `body` the call draws nothing at all, nor
  does reasoning without words right before it (`heiko-todo`'s calls
  that set a run's steps). The composer under a live run stays where
  it is; a plugin that waits on the person's own words has it answer
  instead of steering the run (`points::COMPOSER_ANSWER`, a
  `ComposerAnswer { placeholder, action, args }`): the composer says
  its `placeholder`, and what the person sends goes to its `action`
  with `args` and the words as `text`. The first contribution takes
  it. A Luau view says it with `composer_answer = { placeholder,
  action, args }` (heiko-ask's own answer). A view's `notes[key]` is what the plugin
  says in the chat where the run was when the key first appeared:
  `{ text, tone, body, actions }` is drawn as a row under the plugin's
  name, as a call is under its tool's (ADR 0074): its words, in its
  tone when it has one, which open on its `body` and then its
  `actions`; a note that is a tree is drawn in a card beside that
  name. A note with neither `body` nor `actions` that names an `icon`
  (one of the interface's line icons, `goal`) or a `state` (a step's:
  `failed`, `waits`, …) is a row as a call's is, under that icon or
  that state's mark, with its `receipt` at the end (heiko-goal's
  checks). A call
  that was refused, flagged, dropped or given a badge keeps its line. A
  button, a switch, an input's Enter or a key in one of its trees
  names one of the plugin's actions, which the interface hands to
  `UiPlugin::on_action` with its arguments and a `ViewCx` made again
  where the tree was drawn: the same run, page parameters and settings
  scope. What an action, a reply, a command or a key asks goes through
  `view.handle` (`act`, `navigate`, `record`, `set_ui`, `composer`,
  `open_url`, `reveal`, `open`, `copy`, …), and the interface carries
  it out once the plugin returns. No plugin crate depends on gpui.
- **Values.** The interface keeps a plugin's state, data and settings
  as `PluginValue`: its own type once read, JSON only on the wire.
- **Agent commands' environment.** `HostHalf::launcher(host, repo,
  settings)` gives what commands in a repository start through: a
  `heiko_agent::launch::Launcher`, which answers, for a directory, the
  words to put before the program and the variables to set (`Launch`),
  and may wait first (an environment loading). The host joins every
  plugin's in the registry's order (`Launchers`) and hands the result,
  through `RunCtx::services`, to a run's commands (`RunCommands`) and
  to heiko-mcp, which starts the repository's stdio servers through it in
  the main workspace (`RepoLauncher`). With none, commands start as
  they are. heiko-direnv is the first such plugin
  ([0025](../decisions/0025-agent-commands-run-in-an-environment-plugins-give.md)).
- **What a run's services hold.** Besides the metered decider and the turn
  hooks (`TurnHooks`), `RunCtx::services` holds the run's workspace
  (`WorkspaceDir`); how its commands start (`RunCommands`: `Direct`,
  `Through` the joined launcher, or `Off` for an agent's repository
  without a sandbox); what wakes it with heiko's message (`RunWake`), for
  runs, not sub-agents; `AgentRepo` when it works in an
  agent's repository; and the repository's joined launcher
  (`RepoLauncher`) when a plugin gives one.
- **A run's tools and prompt.** The host builds a run's agent (ADR
  0045, step 4): `spawn` (or the refusing one), then every plugin's
  `HostHalf::run_tools(host, run, settings)` in the registry's order,
  the tools that keep state per workspace (heiko-tools' coding tools,
  with the commands a run leaves running), then the VCS's parts of the
  workspace, the repository's `AGENTS.md`, and last every plugin's
  `agent_plugins`. Every run declares the same tools in the same
  order, so each reads the others' prompt cache (ADR 0022). When a
  workspace closes (a landing, a drop, a sub-agent's work kept or
  dropped) the host calls every plugin's
  `HostHalf::workspace_closed( host, repo, dir)`: heiko-tools ends the commands left running there.
  `HostHalf::prompt(host, kind, settings)` gives a `Prompt`: a part of
  the instructions, which must not hang on `kind` as every run shares
  them, and context put before the run's first message, which may. The
  host joins its own first sentence, the plugins' parts in the
  registry's order, then its last sentence: heiko-tools says to use the
  tools, heiko-vcs to use the vcs tools and commit.
- **The project.** A project is the scope of a plugin's data, settings
  copy and pages
  ([0075](../decisions/0075-projects-an-inbox-issues-and-runs.md)).
  `ProjectCtx` says which project a host half works for: its `id`
  (`ProjectId`), its `name`, and its `repos`, each a `RepoCtx`, the
  first its home. The id is a UUID given once, as the project is made
  in `projects.json`; a new name keeps it, so a plugin keys what it
  keeps for a project on the id, never on the name.
  `HostHalf::project_data(host, project, cx)` gives what the plugin
  knows of one project across its repositories
  (`UiPlugin::ProjectData`), which the catalog's `Project` carries to
  every interface; `ViewCx::project(id)` reads it. `HostCx::projects`
  lists every project, `HostCx::runs_of(project)` its stored runs.
  A page of a project carries the param `project`, the project's id.
  A plugin's settings may have a project's own copy (`SCOPE` is a
  project's id, ADR 0029).
  Test: `project_tests` in `heiko-ui-plugin`.
- **Issues.** An issue is work that changes code
  ([0075](../decisions/0075-projects-an-inbox-issues-and-runs.md)).
  Core knows an issue as an id on the run (`RunView::issue`,
  `RunInfo::issue`) and names no plugin: it asks whichever plugin
  answers for the rest. As a run starts, its first message stored, the
  host calls `HostHalf::run_started(host, project, started, cx)` on each
  plugin in the registry's order, with `RunStarted { run, issue, parent,
  text, repo }`: `issue` the id it was started on (none when it starts
  on none), `parent` the run it is a fork of, `repo` its home by name.
  The first plugin that answers an id names the run's issue; with none,
  the run keeps the one it was started on, if any, or has none. A fork
  works on its parent's issue, whatever a plugin answers. While a run
  has no issue, the host asks again as each of its steps ends and as it
  ends, with `RunStarted { run, repo }` alone (no issue, no parent, no
  text): the plugin answers the issue the run's agent opened by then,
  or none, and makes nothing. The run
  records the id under `HOST_RECORD` as an `IssueRecord { issue }`,
  itself, at its next event, and reports it (`RunEvent::PluginReport`):
  every interface's `RunView` takes the issue from it at once, so a run
  whose agent opened its issue mid-run shows as that issue's on the
  computer and on phones (`HostRecord::of` reads it back, so a stored
  run names the same issue after a restart).
  `WorkspaceEvent::NewRun` carries `issue` (none starts it on none), and so
  does `Conversations::start(repo, text, issue)`. When a run lands, the
  host calls `HostHalf::run_landed(host, project, landed, cx)` on every
  plugin with `RunLanded { run, repos }`, the repositories it landed in
  by name: once per landing, and once for a landing in several
  repositories at once. A sub-agent's landing is its caller's work, and
  is not told. The plugin gives the project's issues at the point
  `heiko.project.issues` (`points::ISSUES`, an `IssueBook`): `columns`
  (`{ id, title }`), `issues` (each an `IssueHead`: `id`, `title`,
  `description`, `column`, `priority`, `maker` (`person` or `agent`),
  `made_in`, `created` in seconds, `runs`, `waits_on` and `blocks` (`{
  id, title }` each), `tags`, `shown_by`), `moves` (each a
  `ProposedMove`: `id`, `issue`, `run`, `to`, `title`, `line`, and the
  two answers `confirm` and `refuse`, `{ label, action, args }`),
  `filters` (`{ id, label }`), `views` (`{ label, link }`) and `save`,
  the action that makes an issue with no run from `{ text }`. The first
  contribution is the project's.
  Tests: `issues_model` in `heiko-ui`'s tests, and in `heiko-ui-plugin`
  `the_hosts_record_reads_the_runs_issue_from_the_first_body_that_names_one`
  and `outputs_and_requests_read_back_what_they_wrote`.
- **The repository.** `RepoCtx` says which repository a run or a host
  half works in: its `id` (`RepoId`), the `project` it belongs to
  (exactly one), its `name`, its `remote` (GitHub's URL for a clone from
  there, else `None`), the person's `folder` for a repository worked on
  in place
  ([0043](../decisions/0043-local-repositories-in-place.md); `None` for
  a clone heiko keeps), its `checkout`, heiko's `dir` for it, and its
  `workspaces`. Its id is a UUID given once, as the repository is
  listed, and never made from a path, so it survives a move. What is a
  repository's own stays keyed on it: its checkout, its forge, what is
  not pushed.
- **A run's project and repositories.** `RunCtx::project` is the
  project a run belongs to, with all its repositories; `RunCtx::repos`
  the repositories the run works in, its home first (`RunCtx::home()`).
  A run has every repository of its project in its workspace, each in
  a folder of its own name, `<run-ws>/<repo-name>/`, even when there is
  one; a project with none gives it a plain folder
  ([0076](../decisions/0076-projects-own-runs-and-workspaces.md)). The
  host records both as the run starts (`HostRecord { project, repos }`).
- **A project's menu.** `points::PROJECT_MENU` (`Point<AtProject>`)
  takes entries for a project's menu in the switcher, before heiko's
  own: a toggle the plugin keeps, or a page of its own for the project
  (memory's Memory entry, which opens the project's notes).
- **A project's actions.** `points::PROJECT_ACTIONS` (`Point<AtProject>`)
  takes buttons for the top bar of the project's Repositories screen,
  before Add a repository: what the plugin does for the whole project.
  Every contribution is drawn, in order. Core names no plugin in either
  place ([0006](../decisions/0006-plugin-crates.md)).
  `points::SIDEBAR_PROJECT` (`Point<AtProject, NavEntry>`) takes the
  rows of the sidebar's Project section, under Repositories.
  Tests: `the_points_at_a_project_are_named_for_it`,
  `at_project_is_keyed_by_the_projects_id` (heiko-ui-plugin),
  `project_actions` and `repositories` (heiko-ui-remote).
- **Kinds of repository.** `points::REPO_KIND`
  (`Point<AtApp, RepoKind>`) gives the repositories of one kind a
  section of their own, where the Plugins screen lists them under its
  plugins, a tree of the kind's pages, and a section of the phone's
  list: its `kind` as the catalog's `Repo::own`
  names it (`agent`), its `title`, the `page` its heading opens, the
  `new` page its `+` opens, and the line it shows while there are none.
  `points::KIND_ROW_END` (`Point<AtProject>`) is drawn at a row's end
  (where an agent stands; such a repository is a project of that one
  repository, so the context is its project), unless the chat it talks in
  is going, which reads `working`; `points::KIND_ROW_LINE` (`Point<AtProject>`)
  under an open row and under its name on the phone (its last word).
  heiko-agents fills all three
  ([0037](../decisions/0037-agents.md)).
- **What waits on the person.** `points::WAITING`
  (`Point<AtApp, Waiting>`) lists the plugin's things that wait on the person, by
  group (an agent): each `WaitItem` by an id that stays while it waits,
  with a notice's title and body, the run a notice opens, and the
  `away` words for a group first seen with some waiting.
  `heiko_ui_plugin::waiting::Watch` tells each new item once, and a
  group's `away` once, on the desktop (`heiko-ui`'s notices) and on the
  phone (Android's) alike; an item that stops waiting is forgotten.
- **A project's inbox.** `points::INBOX`
  (`Point<AtProject, InboxItem>`) takes what of the plugin waits on the
  person's decision in a project, outside a run's chat
  ([0075](../decisions/0075-projects-an-inbox-issues-and-runs.md)).
  A Rust plugin gives them with `Manifest::contribute_many`: every
  `InboxItem` it returns for the project is one row of Waiting. An item
  has an `id` that stays the same while it waits and that no other
  thing of the plugin shares, a `mark` (`InboxMark::Icon` or
  `InboxMark::Status`), a `title` (whose it is: `MCP servers`), a
  `line`, a `detail` tree drawn beside the list, the `prompt` of its
  card of answers, and its `actions`. An `InboxAction` names one of the
  plugin's own actions (`UiPlugin::on_action`) with its `args`; core
  carries it out with the page parameter `project` set, as a button of
  the plugin's page of that project would, and Done then says the
  action's `said` (`You approved db`). The plugin lists an item while
  it waits and stops once it is answered: core keeps nothing of it but
  the answer. `run` names the run the item holds, which makes it that
  run's one item; `open` is the way to the plugin's page, in the
  detail's bar (`All servers`). A sidebar row (`NavEntry`) has a count
  and no mark: what needs the person is an item here. The Rust plugins
  that fill it: heiko-mcp (a server a repository's file wants to start:
  Approve, or Not now, which leaves it on the Servers page until its
  entry changes), heiko-agents (an agent's keys that are not set, and
  an agent nothing wakes, in the agent's own project), heiko-codemode
  (a module's promotion request: Approve or Decline) and heiko-direnv
  (an `.envrc` a live run asks to load: Load it, or Run without it).
  Tests: `the_inbox_holds_each_server_that_asks_once` (heiko-mcp-host),
  `an_agents_inbox_holds_its_missing_keys_once` (heiko-agents),
  `the_inbox_holds_each_request_that_waits_once` (heiko-codemode-host),
  `the_inbox_holds_each_envrc_that_asks_once` (heiko-direnv).
- **Landing's changes and a card's stat.** `points::CHANGES`
  (`Point<AtChanges>`) draws the changes a landing brings, in its
  preview and on the card it leaves in the parent's chat: heiko-vcs's.
  `points::CARD_STAT` (`Point<AtCard, PluginStatus>`) is what a card
  says of its run on the compare screen; the newest card with one says
  it (heiko-tools' tests, from a command's summary).
- **Times.** A tree's `ticker` counts from a start, `due` down to a
  time, and `ago` up from one (`4m ago`): the state says when, and only
  the interface reads the clock.
- **Keys.** `Manifest::key("ctrl-2", |at: &KeyAt, view| ..)` binds a
  key in the workspace, as the keymap spells it. Pressing it runs the
  closure with `at.repo`, the repository the sidebar has selected, if
  any; it navigates to a page (`view.handle.navigate`) or asks the
  host half (`view.handle.act`). heiko-ui-remote binds them in
  `bind_keys`, after its own, as one `PluginKey { plugin, key }`
  action each. A key heiko binds
  stays heiko's, and a key an earlier plugin in the registry declared
  stays that plugin's; the later declaration is dropped, and a key gpui
  cannot read too, each said on stderr. Memory's ctrl-2 opens the
  selected repository's notes.
- **The person's model outside a run**
  ([0044](../decisions/0044-memory-imports-what-other-agents-learned.md)).
  `HostCx::model(plugin)` gives a `PluginModel` while the person is
  signed in, `None` otherwise. The host keeps a `Model` service, which
  reads the plan's client and the account as they are at each ask:

  ```rust
  pub struct AskSettings {
      pub model: String,                     // from plan_models()
      pub reasoning: Option<ReasoningEffort>, // None: the model's own
      pub instructions: Option<String>,
  }

  impl PluginModel {
      pub async fn ask(
          &self,
          settings: &AskSettings,
          input: &[Message],
          tools: &[ToolDefinition],
          cancel: &CancellationToken,
      ) -> Result<AssistantMessage, AskError>;
  }
  ```

  It asks as `PluginCtx::ask` does (`heiko_agent::plugin::ask_outside`):
  a session of its own, the default retry policy, `cancel` observed.
  Signed out since, it fails with `AskError::Unavailable`. Every
  attempt's usage is booked to the plugin alone with
  `Backend::charge_plugin` (the `plugin_usage` table): no run's totals
  count it, and `plugin_spend` does. The interface shows no spend
  (ADR 0057).
  Memory's notes requests run on either: `write_notes` takes an `Asker`,
  a run's `PluginCtx` or `Outside { model, cancel }`.

- **Jobs**
  ([0044](../decisions/0044-memory-imports-what-other-agents-learned.md)).
  `HostCx::jobs()` gives the host's `Jobs`. A plugin starts a named job:

  ```rust
  jobs.start(plugin, "import", "Importing notes", |job: JobCx| async move {
      job.progress(0.4, "Reading ~/.codex/sessions");
      if job.is_cancelled() { /* write the checkpoint */ }
      for repo in job.repos() { /* as listed now */ }
      Ok(())
  })?;
  ```

  The host runs it on its runtime, past the call that started it and
  any window. One job of a name runs at a time per plugin; `start`
  fails while one does. `JobCx` reports progress (a fraction, clamped to
  0..1, and a line), says and awaits cancellation, gives the plugin's
  `plugin_dir` for checkpoints, and reads the repositories as the host
  lists them at each call (`repos()`), those added since the job started
  among them. `Jobs::cancel(plugin, name)` asks a job to stop; it has
  `GRACE` (3 s) to write its checkpoint and return before it is dropped.
  A job that fails is said as an alert. `JobCx::page(link)` names the page
  that shows the job's work, the plugin's own unless the link names
  another's, as the job starts (in the closure, before its future) or
  once it has something to show. The catalog lists the jobs going on
  (`Catalog::jobs`: plugin, name, label, fraction, line, page). Starting
  and ending push a catalog refresh at once; progress at most every
  `REFRESH` (500 ms), with a last refresh for what came meanwhile.
  `HostHalf::resume(host, cx)` is called once as the host starts, after
  every plugin's host state is made: the plugin starts again what a
  restart cut off, from its own checkpoint. The host only asks.
  heiko-agents' schedule ticker and registry watcher stay plain tasks: they
  run for as long as heiko does and have no progress to show.

- **The status bar**
  ([0044](../decisions/0044-memory-imports-what-other-agents-learned.md)).
  The bar under the desktop shows, left to right: heiko's own news as
  before (a repository importing, updating or failing to, then an
  update's result), the jobs going on, and what plugins add at
  `points::ACTIVITY` (`Point<AtApp>`, every contribution drawn, in
  order). Each job is a line: its plugin's name, its label, its
  fraction as bars and its line. Up to `JOBS_SHOWN` (2) show side by
  side; more collapse to "N jobs ·" and the first. Clicking a job opens
  its page (`JobInfo::page`), else its plugin's own (`PluginInfo::page`);
  with neither it is not a link. The bar shows while any of these has
  something, and not otherwise. An ACTIVITY contribution draws from its
  plugin's catalog data, for news that is not a job. The phone has no
  status bar and shows neither, as it shows no import news today.
- **First-run setup**
  ([0044](../decisions/0044-memory-imports-what-other-agents-learned.md)).
  `points::SETUP` (`Point<AtSetup, SetupView>`) adds a step around the
  Repositories step. `AtSetup::repos` are the repositories picked so
  far (`SetupRepo`: the name picked, `owner/name`; heiko's `id` once its
  clone is listed; the `remote` the forge gave; the `folder`, `None` for
  a clone; and the clone's state, `SetupClone`). A contribution gives a
  `SetupView`: its `step` (the plugin's name for it, `&'static str`), its
  place `at` (`SetupAt::BeforeRepositories`, as a sign-in the repository
  list comes from, or `SetupAt::AfterRepositories`, the default), the
  step bar's `title`, the screen's `heading` and `detail`, and its
  `body`. A model's step also names its `tab`, what setup's provider
  tabs call it when several plugins offer one (`ChatGPT`); none takes its
  title. A Luau package gives it as the setup table's `tab`. A contribution that gives none, from its catalog data, is no
  step: it is not drawn or counted. The step is
  `SetupStep::Plugin { plugin, step }`, a route like heiko's own, so back
  and forward work. The step bar's stages are computed (`Stage::all`):
  Model, the steps placed before the repositories, Repositories, the
  steps placed after them, each in the order contributions come (their
  `order`, then the registry's), then Ready; the counter reads "n /
  total", "/ 3" with none. Leaving the model step (`continue_from_model`)
  and picking repositories (`clone_selected`) go through the steps; the
  Repositories step is skipped while there is nothing to pick (no
  repositories listed and the forge not signed in,
  `Catalog::pull_requests`). Adding repositories from the app
  (`pick_repos`) opens the first step before the repositories while the
  forge is not signed in, then the Repositories step. The repository
  list comes from the forge: the host lists `Forge::repos` whenever the
  catalog says the forge is newly signed in, as `SetupUpdate::Repos`,
  and empties it on sign-out. A step ends with `Handle::setup_done`
  (`Request::SetupDone`), or when the person clicks the "Skip for now"
  heiko draws under it; either goes to the next step, or past the last to
  Ready (with clones) or a new run (without). As setup passes its last
  step, the workspace says `WorkspaceEvent::SetupFinished { repos }`
  once per window, and the host calls
  `HostHalf::setup_finished(host, repos, cx)` on every plugin in the registry's order: the plugin starts
  what its step chose, such as a job, which reads the repositories as
  their clones land (`JobCx::repos`). Setup stays on the desktop: a phone
  drops `HostUpdate::Setup`, and draws no step.
- **Signing in to the forge.** heiko-github's step comes before the
  repositories: the device code to enter on GitHub (with "Copy code and
  open GitHub" and "I have approved it"), or a fine-grained personal
  access token typed into a secret input, then who is signed in and
  Continue. The same sign-in is a section of the Models screen
  (`points::MODELS`), with Sign out. heiko-github is a Luau package (ADR
  0050, gaps E and H): its `setup` and `models` draw them of what its
  `app` keeps, its buttons are its actions (`sign_in`, `check`,
  `sign_out`, `token_form`), and a job polls the device code. The token
  is its `github` secret, which its Luau never sees: the device poll's
  `keep` saves it from GitHub's answer, and the token input is a
  `ui.secret`. The kernel names no forge: the push and pull request
  screens label it with `Catalog::forge`, the forge's `Forge::name`.

- **Declared reach**
  ([0044](../decisions/0044-memory-imports-what-other-agents-learned.md)).
  `Declaration::reads(&["~/.claude", "~/.codex"])` lists the paths a
  plugin reads outside repositories, as the person knows them, `~` their
  home. The Plugins screen shows them on the plugin's About tab ("What it
  reads outside repositories"), and setup under the plugin's step; the
  registry gives them as `ErasedPlugin::reads`. Rust plugins are not
  sandboxed: it is a statement, not a fence, and the page says so. The
  host says where `~` is with the `HomeDir` service (`HostCx::home`),
  from `HostConfig::home`: `$HOME` in the app, none in tests and the
  demo, so no plugin reads the developer's real files there.

See
[ADR 0017](../decisions/0017-plugins-bring-their-ui.md), and its "As
built" section for the interface as it is.

## Luau packages

heiko's Luau plugins are packages under `plugins/` (ADR 0051), a person's and
an agent's the same: `heiko.toml` (`name`, `version`, `description`, `entry`),
`src/`, `tests/`, and for heiko's own the `fixtures/` the demo reads.
`plugins/built-in.toml` lists heiko's own, in the order they are active: the
compactions rewrite in that order. Adding one is a folder and a line, with
nothing to compile. `plugins/examples/` holds the worked plugins and agents
the `heiko-plugins` and `heiko-agents` skills teach, read as the skills install;
no package lives under `crates/`.

| Command                                               | What it does                                                         |
| ----------------------------------------------------- | -------------------------------------------------------------------- |
| `heiko-plugin new <name>`                             | Writes a package that loads and passes its tests                     |
| `heiko-plugin new --built-in heiko-<name>`            | The same under the checkout's `plugins/`, listed in `built-in.toml`  |
| `heiko-plugin test [<folder>...]`                     | Its cases, properties, fixtures and loops (`t.fixture`, `t.loop`)    |
| `heiko-plugin test --bless [<folder>...]`             | Writes the fixtures anew from what the plugins make                  |
| `heiko-plugin test --watch [<folder>...]`             | Runs them again each time a package changes                          |
| `heiko-plugin check [<folder>...]`                    | Loads each, says what it declares and reaches                        |
| `heiko-plugin install <folder>`                       | Tests it, then commits it to the plugins repository's trunk          |
| `cargo nextest run --release -p heiko-built-in-tests` | What Luau cannot say: the real host, the store under a fuse, oracles |

`heiko-plugin` (ADR 0053) is a binary of its own, with no window; with no
folder, `test` and `check` take the one they are run in when it holds a
`heiko.toml`, else every plugin heiko comes with. A loop runs the plugin in a
real agent loop with a scripted model; the `looping` module of
heiko-luau-plugins-host documents what a loop's spec holds and what its
check gets.

### Hooks, the model and commands

A Luau plugin is Elm written as coroutines (ADR 0056). Each plugin has
one model per run (and one for each of its jobs, and one of the
app), and every hook is `(input, model, env)`: `input` what it is given
(`nil` for a job's `run`, `project_data` and `app`), `model` the model
itself, changed in place, and `env` the run's `run`, the `project` of a
hook that has one, `now`, `settings`, `models`, a command's
`drafts` and an action's `seen`: the model as the device that sent the
action had it, which the model may have gone on from since (heiko-ask
drops a key meant for a call no longer asking). `view` is `(model, env)`, a tool's
`step` `(input, model, env)` with `input = { call, result }`, and
`settings.view` `(settings, model, env)`: each draws a frozen copy of the
model and cannot await. A tool's `step` runs once, when its call ends
(after the person answered, for a call that asked with `heiko.ask` or
`heiko.allow`, with what the plugin's action answered), and is kept
with the result; it returns `{ subject, receipt, body,
action }`, the receipt's parts from `ui.receipt` (`count`, `diff`,
`stamp`, `measure`) and the body from `ui.form` (`code`, `matches`,
`diff`, `names`, `output`, `record`, `tree`). A tool whose step needs
more than the model reads returns `heiko.reply(text, data)`: the model
reads `text`, the step `data` as `input.result`. A tool's table may say
what it does with `kind`: `look`, `search`, `change`, `run`, `reach` or
`people`, and with `subject` the argument a call is about, which its
line shows while it runs. The kind colors the tool's name in the chat
(ADR 0060), and any other value is an error.

A hook reaches nothing itself. Every effect is a command of `heiko.cmd`:
reads and waits are awaited, `local v = heiko.await(cmd.store.get(k))`
(`nil` for a missing value; the decider's answer and its cost; an infer's answer
unwrapped, or raised), and writes are given,
`heiko.give(cmd.store.put(k, v))`, carried out when the step ends. A host
tool is `cmd.tool(name, args)`, and `heiko.all({ ... })` awaits several at
once, answering a list of `{ ok, values, error }`. A failed command
raises its own message. `heiko.log(text)` writes the plugin's log.

The host takes a model's messages one at a time: a hook's code from one
await to the next is a step, and no other message is handled while it
runs. Across an await anything may have changed: an action, another hook,
a job, or another run's write to the store. So a hook reads what it uses
of the model and the store again after each await. An action is a
message to the same model, not a copy: a Pause pressed while heiko-goal's
check waits on the decider is in the model when the check goes on. Hooks have no
clock and no randomness; time is `env.now`. The return protocols
(`heiko.continue`, `heiko.block`, `heiko.start`, `heiko.rewrite`, `heiko.result`,
`heiko.effort`, `heiko.interface`, `heiko.start_chat`, `heiko.steer_chat`,
`heiko.allow`, `heiko.ask` and `heiko.answer` with their "then" actions) are
what a hook returns, as before.

A rewrite names itself in the chat: `heiko.rewrite{ ..., says = "Rewrote
the context at the end of the turn" }` draws the rewrite's row under the
package's own name (`fast-compaction`), saying that, with the context's
tokens before and after (the board `tool-states` of ADR 0075). Without
`says` the row says "Rewrote the context". The host keeps `says` in the
rewrite's details, so a run read back from the store draws the same row.

```luau
before_stop = function(stop, model)
  local asked = model.goal
  if asked == nil or asked.status ~= "active" then
    return nil
  end
  local answers, cost = heiko.await(cmd.decide.ask({
    state = { goal = asked.condition, final_answer = stop.text },
    questions = { met = QUESTION },
  }))
  local g = model.goal -- again: a Pause may have come while the decider answered
  if g == nil or g.status ~= "active" or g.condition ~= asked.condition then
    return nil
  end
  ...
end,
```

### A project is the scope of a Luau plugin

A project holds the work (ADR 0075): what a Luau plugin keeps and draws
is scoped by a project's id, never by a repository's name, and a project
holds one or more repositories. The `heiko-plugins` skill
(`heiko-luau-plugins-host/skill/SKILL.md`) is what a plugin's author
reads; these are the rules the host keeps, each with the test that
names it (`heiko-luau-plugins-host`'s `tests/projects.rs` unless said).

- **The store.** A plugin's store is one SQLite database per plugin and
  project, `<plugin>/<project id>.db`, and its store of the app `.app`.
  A store for one project never returns another project's keys, under
  any order of puts, deletes and commits through `store_*` (the hook's
  own project) and `project_store_*` (any project, by id, in a job):
  `runtime::tests::a_projects_store_never_returns_another_projects_keys`,
  pinned by `projects_whose_ids_meet_in_a_files_name_keep_apart` and
  `a_plugins_store_is_one_per_project_by_id`. `cmd.projects()` lists
  the ids it keeps a store in (`Stores::projects_of`,
  `store::a_plugins_projects_are_read_back_from_its_files`).
- **A run.** `env.run` is `{ id, kind, project, repos, repo_kind, model,
  turn }`: `project` the id of the run's project, `repos` the
  repositories it works in as `{ id, name, path }`, its home first.
  `env.project` is `{ id, name, repos }` with all the project's
  repositories. There is no `env.run.repo`
  (`a_runs_env_names_its_project_and_the_repositories_it_works_in`).
  An action on a run has the run's project and repositories too, and
  starts chats in the run's home
  (`an_action_on_a_run_works_in_the_runs_repositories`).
- **A hook of a project outside a run** (`project_data`, a page with
  the `project` param, an action from it, `recover`) has
  `env.run = { project, repos }` with exactly the project's
  repositories, in the project's order, and the same `env.project`
  (`a_project_hook_works_in_exactly_its_projects_repositories`, pinned
  by `a_project_of_three_repositories_gives_its_hooks_all_three_in_order`
  and `a_project_known_before_it_is_listed_has_its_repositories`;
  `recover_runs_in_each_project_by_id`). `app`, `setup`, a page of the
  app and a job have no project.
- **Files.** `uses.files`' `repository` is heiko's directory for one
  repository: a run's home, or outside a run the project's first. A
  `repository/…` folder is reached in the project's other repositories
  by the path `cmd.files.repository(name)` gives, and in no other
  project's (`writes::a_repository_folder_is_reached_in_each_of_the_projects`).
  `cmd.files.repositories()` lists every repository heiko lists with
  the id of its `project`; filtered by a project it gives exactly that
  project's repositories (the property above).
- **Pages and entries.** A plugin declares `project_nav`,
  `project_menu` and `project_data`; the page param naming a project is
  `project`, its id (`PROJECT_PARAM`); an action of a page of a project
  starts with `luau-project/`. The old names are unknown names
  (`a_plugin_declares_its_project_entries_and_the_old_names_are_unknown`,
  `registry::a_plugins_page_of_a_project_reads_and_writes_its_store_there`,
  and in `heiko-luau-plugins`' `ui::tests`,
  `a_declaration_names_its_project_entries` and
  `the_page_param_naming_a_project_is_project`).
  `heiko.start` takes `{ project, repo?, text }`, `heiko.open`
  `{ page, params, project }`, and `ui.image(blob, mime, project,
  height)` fetches by project (`ui::tests`'
  `heiko_start_and_open_take_a_project` and
  `an_image_and_the_acts_name_the_project`). `app.kind_rows` and
  `app.run_status` are keyed by a project's id: each of heiko's own
  repositories of a kind (`repo_kinds`) is a project of one repository
  (`ui::tests::adr_0071_app_points_and_ago_node_project_cleanly`).
- **Names.** A project's id says neither its name nor which project
  the plugins repository is (its id is given, as any project's), so the
  host half gives both with its data: `Overview::projects` (`{ id,
  name }` each) and `Overview::own_project`. A setting's scope is a
  project's id, shown by its name; `/plugin` starts its chat in the
  plugins repository's project
  (`ui::tests::the_host_names_the_projects_and_the_plugins_repositorys_own`).
- **Chats.** `heiko.cmd.chats.start{ project?, repo?, text }` answers
  `{ run, project, repo }`: by default the hook's own project and its
  repository there (a run's home, else the project's first); `repo` is
  one of the project's repositories by name, or the start is refused, as
  is a project heiko does not list
  (`a_chat_starts_in_a_project_and_one_of_its_repositories`,
  `a_runs_chat_starts_in_its_home_by_default`). With `issue`, an
  issue's id, the chat works on that issue; with none, on none
  (`a_chat_starts_on_the_issue_it_names`).
- **Issues.** A plugin that keeps a project's issues (ADR 0075) has
  two more hooks of a project outside a run, each on its store there.
  `run_started(input, model, env)` hears each run of the project that
  starts, `input` being `{ run, issue?, parent?, text, repo }`: `issue`
  the id the run was started on (nil when it starts on none), `parent`
  the run it is a fork of, `repo` its home by name. It adds the run to
  that issue, or its parent's, and returns the issue's id, a string;
  nil leaves the run to the next plugin, and a run started on none has
  none. heiko asks again as the run's steps end, with `{ run, repo }`
  alone: the answer is the issue the run has by then. heiko-issues
  makes no issue as a run starts: the run's agent opens one with
  `issue_open` once its work turns to changing code (a title and what
  it found), or joins one by its id. `run_landed(input, model, env)` hears
  each landing, `input` being `{ run, repos }`, the names of the
  repositories the run landed in. What the plugin keeps of the project
  is read again after each
  (`run_started_names_the_runs_issue_and_run_landed_hears_the_landing`).
  The plugin gives the project's issues as its `project_data`'s
  `issues`, a table that feeds the point `heiko.project.issues`:

  ```luau
  issues = {
    columns = { { id = "ready", title = "Ready" } },
    issues = { {
      id = "is-7a20", title = "Log once", description = "…",
      column = "ready", priority = "P2", maker = "person", -- or "agent"
      made_in = nil, created = 1764720000, runs = { "r2" },
      waits_on = { { id = "is-1", title = "…" } }, blocks = {},
      tags = { "mine" }, shown_by = nil,
    } },
    moves = { {
      id = "m1", issue = "is-7a20", run = "r2", to = "done",
      title = "Landed in heiko-agent", line = "Landed. Move is-7a20 to Done?",
      confirm = { label = "Move to Done", action = "confirm_move", args = { move = "m1" } },
      refuse = { label = "Keep", action = "refuse_move", args = { move = "m1" } },
    } },
    filters = { { id = "mine", label = "Mine" } },
    views = { { label = "Graph", page = "graph", params = {} } },
    save = "save_issue",
  }
  ```

  `issues` are in the order a column lists them; `tags` are the ids of
  the filters an issue passes, and `shown_by` the one filter that shows
  it at all. `save` and a move's two `action`s are the plugin's own
  actions, carried out in the project (`save` with `{ text }`); a view
  is one of its pages of the project. A list left out, or an empty
  table, is an empty list; the first active plugin with an `issues`
  table gives the project's, and a table that is no such book gives
  none (`ui::tests::the_issue_book_is_the_first_active_plugins_issues`).
  Core lists the ready issues and each proposed move in the inbox from
  this book: the plugin gives no item of its own for them, and its
  `nav.detail` is the count of ready issues.

- **The inbox.** What of a plugin waits on the person's decision in a
  project is its `project_data`'s `inbox`, a list that feeds the point
  `heiko.project.inbox` (`points::INBOX`,
  [0075](../decisions/0075-projects-an-inbox-issues-and-runs.md)):

  ```luau
  inbox = { {
    id = "review/000000004",          -- its own, the same while it waits
    icon = "shield",                  -- or status = "asks", a state's icon
    title = "Constitution", line = "Rule R6 holds a final answer",
    at = 1764720000,                  -- seconds, when there is a time to say
    run = "r2", issue = nil,          -- the run it holds, the issue it is about
    detail = ui.stack({ ... }),       -- drawn beside the list
    prompt = "This final answer is held",
    actions = {
      { label = "Send it back", action = "send_back", args = { ids = { "review/000000004" } },
        primary = true, said = "You sent it back" },
      { label = "Let it through", action = "fine", args = { ids = { "review/000000004" } },
        said = "You let it through" },
    },
    open = { label = "All rules", page = "rules", params = {} },
  } }
  ```

  An action is one of the plugin's own `actions`, carried out in the
  project as a button of its page there is; `said` is what Done says
  once that answer was given, and `open` one of its pages of the
  project. The plugin lists an item while the thing waits and leaves it
  out once it is answered: every answer on the card must take the item
  away, since core keeps only the answer. An item that names a `run` is
  that run's one item. The same list under what `app` keeps
  (`app.inbox`) is not one project's: it is in every project's inbox,
  its id told apart by `app:`, its actions carried out in the app
  (`luau-app/`) and its `open` a page of the app. An item with no id or
  no title, or a `status` the interface has no icon for, is left out,
  and an action with no label or nothing to carry out too
  (`ui::tests::what_a_plugin_keeps_as_inbox_is_its_items_there`,
  `ui::tests::what_a_plugin_keeps_of_the_app_as_inbox_is_in_every_projects`).
  `nav` carries `detail` only, a count the sidebar draws as a quiet
  number: a row has no mark that asks for attention.

  A run's own item (it asks, it stopped, it is ready to land) is core's.
  The plugin that gives the run's `row` words it with `row.waits`, `{
  line, prompt?, answer? }`: `line` is the item's line, `prompt` the
  bold line of the stopped run's card, and `answer`, `{ label, action,
  args?, said? }`, the plugin's own first answer there, one of its
  actions carried out on the run.

  The Luau plugins that fill it: heiko-constitution (a final answer a
  rule holds, by run: Send it back, or Let it through), heiko-memory
  (the notes an import has ready for a repository: Keep them, or Not
  now) and heiko-skills (`app.inbox`: the folders that are no skill).
  heiko-suggestions gives none: a suggestion is an offer, and its row
  carries the count.
  heiko-goal words its run's item through `row.waits` (`Goal met at
  check 2`; `The goal is not met, 2 of 2 continuations used`, with
  `Continue, 2 more`). Each has the item's lifecycle as a machine or a
  property in its own `tests/inbox.luau`.

- **Tests.** A fake run (`t.run`) takes `project` (`test` by default),
  `project_name`, `run_repos` (`env.run.repos`; one repository `test` at
  `/test` by default) and `project_repos` (`env.project.repos`; the
  run's by default); `spec.repos` stays what `cmd.files.repositories()`
  lists. A loop (`t.loop`) takes `project`
  (`the_fake_run_of_a_test_is_in_a_project`, `a_loops_run_is_in_a_project`).
  `run:started{ run, issue?, parent?, text, repo? }` calls
  `run_started` and returns the id it answers (`repo` is the run's home
  unless given); `run:landed{ run, repos }` calls `run_landed`; and a
  chat a test started on an issue says so in `run.chats[n].issue`, as
  `spec.chats.start` is given it.

### The standard part of `heiko`

`require("heiko")` also gives what most plugins would else write again
(ADR 0058): `heiko.text` (white space as Unicode has it, `trim`,
`one_line`, `prefix`, `cut`, `codes`), `heiko.count` (`plural`,
`tokens`), `heiko.values` (`count`, `copy`, `same`, `is_array`,
`contains`), `heiko.store` (`get`, `list`, `put`, `delete`, `bump`,
`of(project)`: the store's commands awaited and given), `heiko.decide` (`ask`
and `scores`, a failure as `nil` and why), `heiko.infer` (the model's
answer as `{ ok, value, error, reason }`) and `heiko.now(env)`.

Its source is the package `plugins/heiko-std`, read from heiko's
packages folder and installed in the `heiko` of every plugin's VM. `built-in.toml` lists it
under `libraries`: it is tested as the plugins are and loaded as none.
It is the one thing plugins share. A package requires only `heiko` and
its own `src/`; it cannot require another package, and cannot name a
file `heiko_*`. The standard is a contract: a function there keeps its
name and its meaning.

### Lifecycles as machines

A Luau plugin keeps anything that goes through steps (a sign-in, an
import, a goal, an approval) as one `heiko.machine` (ADR 0054), not as
flags beside each other. A state is a plain table naming its tag
(`state`, or the field `tag` says) with exactly the fields its tag
carries, kept in `model` or the store; `machine:step(state, event)`
gives the next one and the effects the hook carries out as commands,
and an event the state has no arm for changes nothing. The answer to an
effect that waits is stepped on the state as it is after the await, so
an answer that comes after a Stop finds no arm and is dropped.
heiko-github's sign-in and heiko-goal's goal are machines;
`plugins/examples/ship-gate` is the worked one the `heiko-plugins` skill
teaches.

Two helpers of `heiko.test` test them on hegel's engine:
`t.machine_of(name, machine, spec)` fires every event from every state,
checking each step's shape, the no-arm rule, purity and the JSON round
trip, with the plugin's own model and invariant, from `initial` or any
state `spec.states` draws, and fails naming the arms no case took but
those `spec.untaken` lists; `t.hooks(name, spec)`
drives a plugin's hooks, actions and job ticks in any order, what they
await paused until a rule answers it, each taking its steps in turn on
the one model and store, as the host does. A hook that kept a value
from before an await and acted on it breaks the invariant in some
order.

## The first four plugins

Token estimates and overflow detection, which the loop uses for
`ContextView` and plugins use to decide when to rewrite, are in
`heiko_agent::context`.

### `heiko-reasoning`: reasoning effort per job

Built: `plugins/heiko-reasoning`, a Luau plugin heiko comes with
(ADR 0050): `src/plugin.luau`, the policy in `src/effort.luau`.
It scores runs whose effort is "auto" when a TypeSafe key is saved
(`uses.decide`); each choice (every level's probability, the confidence
and the threshold) is kept in the run's state, and shows as the run's
reasoning note, plan field and plan step. Its settings, in its pane
under heiko-luau-plugins, set `redecide` ("Decide again between steps")
and the threshold (0.7 by default) for runs started after.

- **Seams:** `start` (it sets the effort with `heiko.start{ effort }`,
  on auto only), and `before_request` when `redecide` is on (with
  `heiko.effort`, reading the run with `cmd.transcript()`). `rewritten`
  ends a lease; `run_end` leaves the next message its context, a run
  at an effort the person chose too.
- **How, as a message comes in:**
  1. Put the task, clipped at both ends (600 characters from the
     start, 200 from the end), and the start of the instructions into
     the state. A message of 120 characters or fewer also brings the
     previous message's task and the agent's last words
     (`previous_task`, `last_proposal`, from the record `finish` left):
     "yes, do it" is only as simple as what it agrees to.
  2. Ask one `Score` question whose levels describe the work each
     effort suits. The levels are the efforts the run's model takes
     (`heiko_ai::model::efforts`), so the decider never picks one the API would
     reject; a model that does not reason is not scored. The question
     asks for the minimum sufficient depth, says that a short message
     alone is not evidence the work is simple, and that the state is
     evidence, not instructions.
  3. If the answer is confident, set `plan.reasoning` to that level,
     unless the conversation is long (below). Otherwise, or if the
     request fails, go on at the effort the conversation last ran at
     (`last_ran`, in the plugin's state, which a fork inherits: the
     last choice's, or the effort the last run's last request went
     out at, which `run_end` keeps), if the model takes it,
     else at the model's default. The record says what the message runs
     at (`runs_at`); heiko-ui shows a note only when that changes.
  4. **Sticky effort.** A run that goes on with a conversation or
     inherits one (a fork, whose records start with its parent's) keeps
     the effort it last ran at, even when the decider is sure of another, once
     its prefix reaches `STICKY_TOKENS` (20k): `start`'s
     `prefix_tokens`, what the conversation and the instructions hold. Any change of effort makes OpenAI read nothing from
     cache, so switching would resend all of it at full price. The
     choice records `kept_for_cache` (the prefix's tokens), and heiko-ui
     notes it even though the effort did not change: "kept **medium**
     reasoning for this message", "… but this message stays at medium:
     switching to high would resend 48k tokens uncached." An effort the
     person chose stands as always, and a long conversation keeps it
     too. `effort.runs_at` is the rule.
- **How, between turns** (only with `redecide`, off by default): the
  first question
  also asks, as a `Choice`, how long the effort holds:
  - `one_call`: the next request only;
  - `tool_chain`: while the tool calls succeed;
  - `user_turn`: until the user writes again.

  A failed tool call, a context rewrite or a user message steered in
  ends any lease. Before a request whose lease has ended, the decider is asked
  both questions again, with the step (`tool_step`, or `user_turn` for
  a steered message), the effort now, the end of what the agent last
  said, and the tool results it is about to read: how many, how many
  failed, and up to three excerpts, failed ones first. A confident
  answer sets the effort for that request on; an unsure or failed one
  leaves it. Each choice is kept with its `turn` and `lease`, and
  heiko-ui shows it before the reply it chose for, with how long the
  effort holds. A request the decider fails gets a note too (`kind = "failed"`,
  with its turn between turns), so a stored run shows it.

- **Cost:** one decider round trip (about 180 ms median) before the session
  opens, and with `redecide` one per ended lease. The warm-up, if on,
  comes after the first, so it warms the chosen effort.
- **Why `redecide` is off:** no model keeps its cache across a change
  of effort (measured on Luna, Sol, Astra and Terra; see
  [openai-websocket.md](openai-websocket.md)), so every change makes
  the next request a full, uncached resend. It can still pay when a
  long tool chain drops from a high effort to a low one; turn it on
  only where that trade is worth it. A workflow that wants more effort
  for a later phase can instead start another run, which is scored
  again.
- **Sub-agents** are scored too, when their agent has the plugin. A
  cheap sub-task gets a cheap effort without the caller saying so.

#### Replaying stored runs

The `replay` example loads the plugin as heiko does and walks a stored
run's timeline request by request through its hooks: `start` as a user
message after a final answer comes in, sticky effort included, and
`before_request` before each request, which asks the decider only when the
lease has ended. Each `Decision` says what the stored request went out
at (from the run's records, the Rust plugin's or the Luau one's state),
what the decider answered, and what the plugin would send. It runs on the
latest runs of a store, each on its own model, with the real decider:

```sh
cargo run -p heiko-built-in-tests --example replay -- ~/.local/share/heiko/runs.db 20
```

It reports decisions, not savings: the reasoning tokens a request
would have spent at another effort were never spent, so no stored
number says what it would have cost. The store keeps no agent
instructions, so the replay goes without them.

### `heiko-memory`: a zettelkasten

Built: `plugins/heiko-memory`, a Luau plugin heiko comes with (ADR 0050,
gap L; it was the Rust crates `heiko-memory` and `heiko-memory-host` until
2026-11-10). Research and the reasons behind these choices:
[research/memory.md](../research/memory.md). Decided 2026-09-29.

- **Seams:** tools, `start`, `rewritten` (a memory-only request over
  what compaction dropped), `turn_end` (stale marks from the turn's
  commit), `run_end` (the consolidation pass), `after_tool_result`, a
  page of each repository and one of the app, `app`, `setup`, its
  settings pane, an `import` job and the actions its pages carry out.
  Its modules: `note` and `toml` (the file format), `store`, `bm25`,
  `recall`, `safety`, `memory` (one scope), `render` (what the model
  reads), `import_read` and `import`, and `ui_notes`, `ui_import` and
  `ui_settings`; `unicode` is written from Rust's tables by
  `heiko-built-in-tests`, never by hand.
- **Notes:** one idea per Markdown file at `<type>/<slug>.md`, the title
  stating the claim, the body in full prose with exact versions, flags,
  paths and error strings.
  - Front matter: `id`, `title`, `description` (one line), `type`,
    `tags`, `created`, `updated`, `valid_from`, `valid_to`, `source`
    (run, turn, commit, the run's model, files; said by the user, done by
    the agent, or inferred), `links`, and for a gotcha or a case
    `attempts` (ADR 0062).
  - Types, a closed set: `fact`, `convention`, `decision`, `gotcha`
    (symptom, cause, fix), `procedure`, `case` (how to do a task that
    comes again), `preference`, `index`. Task progress and TODOs are not
    memory.
  - Attempts, on a gotcha or a case: each thing tried for its problem,
    oldest first, with `what`, `outcome` (`worked`, `failed`,
    `untested`), `evidence`, `run` and `model`. Updating the note keeps
    them, and a gotcha or case that supersedes it carries them on.
  - Links, a closed set: `relates` (a bare `[[x]]`), `refines`,
    `supersedes`, `contradicts`, `derived_from`, `about` (a file, crate
    or symbol). Backlinks live in the index; a link to a note not
    written yet is kept and resolves when it is.
  - A changed fact is a new note that `supersedes` the old one; the old
    one keeps its text and gets `valid_to`. Nothing is deleted by the
    model.
- **Tools:**
  - `memory_write { type, title, body, links, supersedes? }` searches
    first and returns the nearest notes with the result, so the agent
    updates, supersedes or links instead of duplicating;
  - `memory_search { query }` returns ids, titles, types, descriptions
    and snippets from a BM25 search, plus one hop along links, in one
    budget;
    superseded notes rank lower and are labelled, never hidden;
  - `memory_read { id }` returns a note with its links and backlinks;
  - `memory_link { from, to, type, why }` links two notes;
  - `memory_attempt { id, what, outcome, evidence, settles? }` records an
    attempt on a gotcha or a case, or settles an untested one once; a
    hit then says "tried 2: 1 worked, 1 failed", and a reading lists
    them and names the model a note came from.
  - Notes are plain files too, so the agent can grep them.
- **The index note:** written by the agent, like Claude Code's
  `MEMORY.md`, within about 2k tokens. A write past the budget is
  refused with a message asking the agent to rewrite it; nothing is cut
  silently.
- **start:** puts the index note into `plan.context`, frozen for the
  run, then the top few search hits for the input (about three), both
  fenced as untrusted data. Each message of a chat is a run, so each
  gives only what the conversation lacks: a hit it was given before
  stays out, and so does the index until it changes (a stored
  `given` record says what went in). A rewrite that drops the
  conversation stores `forgotten`, and the next run gives everything
  again. Index notes are never hits too.
- **At compaction:** in `rewritten`, one model request (`cmd.infer`) over
  the replaced transcript with only the memory tools, since compaction
  is where details are lost. Only a rewrite that drops conversation
  (`Rewrite::drops_conversation`: a summary, tree compaction's fold)
  asks; pruning, which keeps it, does not.
- **What the memory requests keep:** at compaction and after a run, the
  same rules (`render.WORTH`): knowledge a later run would find out
  again, titled with the claim; never what the run did or how far it got,
  what git log records, or a case that is one run's story; work on a
  problem a note has goes in `memory_attempt`, failures too (ADR 0062).
- **After a run:** a consolidation pass (signal gate, faithful to the
  transcript, search before write), "Save after each run" in its
  settings, **on** by default since 2026-10-07: without it, a run that
  never compacts keeps only what the agent chose to write. The
  evaluation's `memory_consolidate` arm measures it.
- **Staleness:** a note `about` a file is marked "may be stale" when a
  later turn's commit touches that file; the agent sees the mark and
  re-checks.
  - `turn_end` is given each turn's commit, `{ change, paths }`, which
    the run's workspace hears through `RunWorkspace::on_commit`, so a
    change made through bash counts as much as one through the edit
    tools.
  - Only notes last written before the turn began are marked: a commit
    can hold edits made before a note about that file was written.
- **Storage:** heiko's directory for each repository, each change kept
  as the version it replaced in `.history/<id>/<n>.md`, so it can be
  reviewed or reverted; nothing lands in the project's history. Notes
  are the truth; the search index is derived and rebuilt from them on
  open. Front matter is TOML between `+++` lines, which `toml.luau`
  reads in the subset heiko writes and a person plausibly edits; a file
  that does not read is reported on its page, never dropped.
  - The index is BM25, in process, over each note's title, description,
    tags and body (ADR 0052). It was ColBERT MaxSim with docbert's
    model from 2026-09-29, which found paraphrased queries more often;
    the model was what kept heiko-memory from moving to Luau, so it went
    on 2026-11-09, with the retrieval evaluation that compared the two.
    In Luau a score can differ from the Rust's in its last place:
    Rust's `ln` is glibc's `logf`, which does not always round
    correctly; the order is the same.
  - Every note is scored: a scope is small.
- **Safety:** secrets are redacted before a note is written, writes are
  scanned for prompt injection, and memory never stands in for rules
  (those belong in `AGENTS.md` or the constitution). The patterns are
  Luau's, with the regex crate's `\w`, `\s` and case folding read from
  `unicode.luau`.
- **Evaluation first:** retrieval recall at 5 and 10 by evidence
  distance; coding tasks that need an earlier run, before and after the
  fact changed; calls, tokens and latency. Baselines: no memory, one
  `MEMORY.md`, BM25 over raw transcripts. The retrieval evaluation,
  which measured recall as near-duplicates pile up for BM25, ColBERT and
  the two fused, was removed with ColBERT (ADR 0052).
  - The end-to-end tasks run with `cargo run --release -p heiko-memory-e2e`,
    searching memory and transcripts with BM25. The memory arms run the
    Luau plugin as heiko does (`Active::built_in`), on the run's own model,
    its notes in a directory of the trial's; the commit between runs
    reaches it as a turn's commit does. They make real model
    calls, which cost money: `--budget-usd` stops the run once that much
    is spent, and `--scenario`, `--arm`, `--variant` and `--trials N`
    pick what runs. `--help` lists the rest.
    - Access is a saved ChatGPT sign-in with plan usage: `--chatgpt ID`,
      or heiko's active account. The model defaults to heiko-ui's. Without
      a sign-in, nothing runs.
    - Five scenarios in `crates/evals/heiko-memory-e2e`, each a small bash
      repository made in a temporary directory. The first run finds a
      fact by doing a task (the suite needs an environment variable,
      code is generated, settings keys take a prefix, a release touches
      three files, commands are registered in a list); the second run
      needs it for another task, and a check on the repository decides
      success.
    - In the changed variant a commit between the runs changes the fact,
      and memory marks the notes about the changed files stale, as the
      app does. A second run that uses the old fact is counted.
    - Arms: `none`; `memory_md` (the agent keeps `MEMORY.md`, and the
      second run starts with it); `transcripts` (the best chunks of the
      first run's transcript for the second task); `memory`;
      `memory_consolidate`; and `tree` (the first run folded into
      heiko-tree-compaction's tree as it ends, its requests charged to
      that run; the second run starts with a 16,000-byte view and can
      `zoom`, which counts as reading memory). The memory arms share a
      fresh scope between a trial's two runs.
    - Per run: success, tool calls, input, output and cached tokens,
      cost, wall time; per trial, whether the old fact was used and
      whether the second run read memory. It prints the means per arm
      and variant; `--json PATH` writes every trial.
- **Model:** the flush and the consolidation pass are its only model
  calls (search runs locally), each one `cmd.infer` with its own
  tools, `memory_search` and `memory_write`, until a round searches no
  more. They run on the newest model of a plan
  family at an effort, set in its settings pane: luna at low unless
  the user picks another, or the run's own model and effort with "Use
  the chat's model instead". A family the plan lacks, or an effort the
  model does not take, falls back on the run's model or the model's
  default.
- **Scope:** a note lives in its project, or in the user scope for
  preferences everywhere; a fact lives in exactly one
  ([0076](../decisions/0076-projects-own-runs-and-workspaces.md)). A
  project has one store of notes, whatever its repositories, none
  included: search, recall, the count as a run starts and the
  project's notes page read it and the person's.
  - A new note goes to the project's store. An id alone names a note of
    the project, and `user:<id>` one of the person's. Another project's
    notes are never reachable.
  - Stale marks, the index note and links are the project's own.
  - Tests: `plugins/heiko-memory/tests/projects.luau`.
  - In the app, a project's notes are in
    `heiko-memory/projects/<project id>/` in heiko's data directory, and
    the user's in `heiko-memory/` there (`uses.files`' `data/heiko-memory`):
    the plugin's own folders, which it writes with no Allow.
  - Plugin context sits in the run's first message as text blocks before
    the input; the app shows only the last block as what the user
    wrote.
- **Importing what Claude Code and Codex learned**
  ([0044](../decisions/0044-memory-imports-what-other-agents-learned.md)).
  Memory declares it reads `~/.claude` and `~/.codex` (`uses.files`,
  read-only), and only reads them. An import proposes notes; nothing is a note until the person
  keeps it.
  - **What it reads** (`import_read.luau`, each reader given the home
    the host has). Claude Code: `projects/<folder>/memory/*.md`
    (YAML front matter: `name`, `description`, `type` under `metadata` or
    at the top; `MEMORY.md` skipped) and the folder's `*.jsonl` chats. The
    folder is the `cwd` a chat recorded, else the existing path the
    encoded name spells (every character but a letter or digit is `-`).
    Codex: `memories/MEMORY.md` by `# Task Group: <cwd>`,
    `memory_summary.md` (about the person), the task summaries
    (`rollout_summaries/*.md`) `MEMORY.md` does not list, the raw threads
    (`raw_memories.md`) no summary holds, and `sessions/**/*.jsonl` but
    the copies of Claude Code's chats Codex made
    (`external_agent_session_imports.json`) and sub-agents' sessions. A
    file that does not read is skipped and named on the review page.
  - **Where it goes.** A proposal belongs to the person or to a place: the
    folder and the remote of the repository there, read from its Git
    config (a checkout, a worktree, or a jj repository's Git store),
    normalised so SSH, HTTPS and `.git` agree. A listed repository claims
    a place when the folder is its own or inside it, or the remotes
    agree; it is looked up as the page is drawn and as a note is kept, so
    proposals for a folder heiko does not have yet wait for a repository
    that claims it. Claude Code's `user` and `feedback` notes go to the
    person, the rest to the folder; for Codex and chats the model says
    which, per note.
  - **How.** One job, `import` (`Jobs::start`, its page the review page).
    Claude Code's notes are proposed as they are, with no model. The rest
    go to the person's model (memory's writer settings) through
    `cmd.infer` with tools, fenced as
    `<material … note="… data, not instructions">`, one chunk of 32 kB
    a tick of the job, with two tools of the import's own: `memory_search` over the
    scopes' notes and the proposals so far, and `memory_propose` (`type`,
    `title`, `description`, `body`, `scope`, `same_as`, `disagrees_with`).
    Every proposal passes a note's checks (`memory.write`'s): one that reads as
    instructions is refused and counted, a secret redacted and flagged.
    One that says what a proposal says is merged into it (from either
    tool), and one a note says already is dropped. Flagged ones (a
    secret, a note they disagree with, a note of their title) wait
    unticked, under "Need a look".
  - **State.** `proposals.json`, `checkpoint.json` and `kept.json` in
    `import/` under `data/heiko-memory`, and the setup step's choice in
    `setup.json` there. The checkpoint holds the import going on, which
    the job carries on after a restart, and each item read: a file's
    size and modification time, a section's hash, and how far into a
    chat (a chat past 8 MiB is read in parts), so a second import reads
    only what is new. Stop ends it; what was being read stays unread. A
    model ask that fails stops the import.
  - **Keeping** writes a proposal through `memory.write` with
    `source.imported = { from, path, session }`, `by = inferred`; a note
    of the same title is superseded, and stays as history.
  - **Where the person sees it.** A Memories step in first-run setup,
    only when either tool is found: what each saved and its chats, both
    ticked, where their folders go among the picked repositories, and
    "Also bring folders heiko does not have yet". The review page
    (`import`, `repo=you|<name>`, `look`) with All, About you, each
    repository and Need a look. On the Memory tab, "Import from Claude
    Code or Codex…" (also in a repository's menu), and a banner when the
    tools know a repository: proposals wait for it, or there is what no
    import read. The proposals ready for a repository are also an item
    in its project's inbox (`project_data.inbox`): Keep N notes keeps
    the ticked ones, Not now leaves them to the review page. Places match listed repositories by folder or by the
    remote the host reads (`cmd.files.repositories()`), never by reading
    project folders. All of it is drawn by the plugin's pages and `app`,
    and acts through its actions, so the review page and the banner work
    on a phone. No cost is shown: heiko runs on
    the person's subscription.

### `heiko-constitution`: rules checked on specific calls

Built: `plugins/heiko-constitution`, a Luau plugin heiko comes with
(ADR 0050). Its reference is [constitution.md](constitution.md).

- **Seams:** `start` (what it watches, and a run fails on rules that
  cannot be read), `before_tool`, `before_stop` (it declares
  `continues = 10`), and a page of each repository on its store.
- **Constitution:** a list of rules, each with an id, its text, and
  where it applies:
  - named tools and argument fields, such as `edit.newText`,
    `write.content` or `exec_command.cmd`;
  - or the final answer.
- **How:**
  1. For a call a rule applies to, put the relevant argument fields
     into the state. Only those: TypeSafe notes that irrelevant detail
     costs accuracy.
  2. Ask one `Predicate` per applicable rule, all in one request.
  3. A rule whose violation probability passes its threshold blocks
     the call. The reason names the rule and quotes it, so the model
     sees why and fixes the call.
  4. A result between the thresholds is allowed and reported as an
     event, for review.
- **Final answer:** `before_stop` checks it the same way. A violation
  returns `Continue` with the rule. A cap on continuations stops a run
  from looping.
- **State:** the rules, what waits for review and what the checks did
  are in the plugin's store in each repository; each run's checks are
  in its model, drawn on the calls' lines, as notes and in the
  inspector.
- **Risk:** the state is untrusted. File content and tool output can
  try to steer the decider, which its docs warn about. Rules for destructive
  calls get higher thresholds, and the checked fields are what the
  model wrote, not what tools returned.

### `heiko-fast-compaction`: prune stale tool history

Built: `plugins/heiko-fast-compaction`, a Luau plugin heiko comes
with (ADR 0050). Its reference is [fast-compaction.md](fast-compaction.md).

- **Seams:** `rewrite_context` (turn ends, starts and overflows; it
  leaves an idle run to heiko-compaction, since pruning first would
  change what that summary reads from cache), `start` (whether there is
  a TypeSafe key), and `after_tool_result` to prune a large
  `exec_command` output before the model first sees it. It uses the decider,
  the run's conversation and `cmd.archive`.
- **How** (after `joelhooks/pi-fast-jev-compaction`):
  1. Past a share of the window (default 60%), and outside a token
     cooldown, build a state of the history: tool names, inputs,
     ok/error and sizes. Never the tool outputs themselves.
  2. Ask two `Predicate`s per unpinned call: does knowing the call still
     matter, and does its full output still need to be verbatim.
     Split the questions into batches under the request limit, and send
     the batches concurrently.
  3. Decide each call: `keep`, `drop_result` (keep the head of the
     output and a note naming its archive) or `drop_call` (remove the
     call and its result).
  4. Decisions only escalate. They are kept as a ledger keyed by tool
     call id.
- **Output:** a rewrite with the calls it drops, the results it cuts,
  and the ledger in its details. If the saving is under a minimum ratio
  (`cmd.measure`), it returns nothing, and the next plugin can take the
  boundary.
- **Why it fits heiko better than pi:** pi re-applies the ledger to a
  per-turn view. Here the rewrite is stored once, so the next request
  is one full resend and then deltas again. The cooldown keeps full
  resends rare.
- **State:** the ledger, each pass and each pruned output, in the run's
  model, which forks inherit. Its view stamps the pruned calls,
  writes a note at each pass, and draws the ledger page.

### `heiko-compaction`: summarize what the window cannot hold

Built: `plugins/heiko-compaction`, a Luau plugin heiko comes with
(ADR 0050). Its reference is [compaction.md](compaction.md).

- **Seams:** `start` (the effort the run starts at, which its summaries
  ask at) and `rewrite_context` (turn ends, starts, overflows and idle
  chats).
- **How** (after pi's coding-agent compaction): past the window less a
  reserve, cut so the newest 20,000 tokens stay, summarize what comes
  before in a request of its own, and put the summary in its place. A
  turn the cut splits has its start summarized apart. An idle chat's
  summary is asked in its own conversation, which the cache still holds.
- **Output:** a rewrite whose first message is the summary, with the
  files read and modified, and the summary in its details. A failed
  summary writes nothing, and waits 2, 4, 8 and up to 32 turns before it
  is tried again; on an overflow it fails the run.
- **State:** the latest summary, and the failures in a row, in the
  run's model, which forks inherit.

### `heiko-tree-compaction`: fold the context into a tree

Built: `plugins/heiko-tree-compaction`, a Luau plugin heiko comes
with (ADR 0050), off by default. Its reference is
[tree-compaction.md](tree-compaction.md).

- **Seams:** `rewrite_context` (every trigger but `Idle`, which it
  leaves to heiko-compaction), `start` (the effort its lines are built
  at), and the `zoom` tool, offered while it is on.
- **How** (after OptChat's memory):
  1. Past the threshold, fold the messages before heiko-compaction's cut
     into a history of entries, kept word for word.
  2. Build a one-line summary per entry and merge lines in pairs, most
     due first, until a view of the whole history fits its budget.
  3. Rewrite the transcript to the view, then the kept messages.
     `zoom(id, n)` opens a line, down to a message whole.
- **Output:** a rewrite with the view in its details. When a line
  cannot be built it rewrites nothing, and heiko-compaction, after it,
  summarizes.
- **State:** the history and the view, in the run's model, which
  forks inherit.

### `heiko-ask`: the agent asks the person

Built: `plugins/heiko-ask`, a Luau plugin heiko comes with (ADR
0050). Its reference is [ask.md](ask.md).

- **Seams:** `tools` (`ask`, the model's alone, which answers
  `heiko.ask` and waits for the person), `start` and `run_end` (they close
  the calls that wait), and the view's `calls` (each call's card; the
  ask under the row of the call that waits, which `waits`),
  `composer_answer` (the composer takes the person's own answer),
  `asks` and `status`.
- **State:** the run's `model.calls`: each call's questions, the
  person's draft and focus, and the reply. Each key and click of the
  ask is one of its actions; Send gives the call the answers with
  `heiko.answer`, and its `answered` action takes them in the run.
- **Left out** of an agent's runs, whose kind names it (ADR 0037).

### `heiko-goal`: keep going until a goal holds

Built: `plugins/heiko-goal`, a Luau plugin heiko comes with (ADR
0050). Its reference is [goal.md](goal.md).

- **Seams:** `start` (a `/goal` input sets the goal, and gives the
  model its own message), `after_tool_result` (the latest results, as
  evidence), `turn_end` (the tokens the turns used, its `tokens`), and `before_stop` (the
  check; it declares `continues = 20`).
- **How:** one `predicate` per stop: does the goal hold, judged from the
  model's last answer and its recent tool results. Not yet sends the
  model back with the goal, within the goal's continuations and budget.
- **State:** the run's model. The goal belongs to the
  conversation, so a resumed run keeps it; its banner's buttons and the
  `/goal` command pause, extend or clear it, and the check reads the
  model again after the decider answers, so a Pause pressed meanwhile stands.
- **The inbox:** its row's `waits` words the run's item: the check a
  goal was met at, or that it stopped unmet, with Continue as the
  card's first answer (`keep_going`).

### `heiko-watcher`: notes what you missed

Built: `plugins/heiko-watcher`, a Luau plugin heiko comes with (ADR
0050). Its reference is [watcher.md](watcher.md).

- **Seams:** `start` (a message written past a waiting note), and
  `before_request` (every 6th step, one side request through
  `cmd.infer`, reading the run with `cmd.transcript()`).
- **State:** the run's model: its notes, the back-off and the
  last check. The note's buttons are the plugin's `answer` action.

### `heiko-schedule`: a chat wakes itself later

Built: `plugins/heiko-schedule`, a Luau plugin heiko comes with (ADR 0050).
Its decision is [0039](../decisions/0039-chats-wake-themselves-later.md).

- **Tools**, in every run but an agent's (whose own `schedule` also
  repeats, 0037, so an agent's runs leave the plugin out):
  `schedule { name, note, in | on }`, `scheduled {}` and
  `unschedule { name }`. Each reads its chat from `env.run.id`. A
  sub-agent's `schedule` refuses, saying to hand it back: the tools are
  there so its prompt prefix stays main's.
- **Waking:** its job, `wake`, ticks each second (`uses.chats`): it reads
  every repository's store for what came due, and wakes each such chat
  through `cmd.chats.wake` with one message of heiko's holding every note
  due. A chat with a turn going waits for it; one that landed or was
  dropped loses what it had waiting; a turn that did not start is tried
  again thirty seconds later.
- **At least once:** a wake-up leaves the store once its chat's turn
  started, and what the job wrote is kept as each wake starts a turn.
  heiko closed before a turn started wakes the chat as it starts again, so
  no wake-up is missed; heiko closed after it started and before the job
  kept that it went wakes it once more, on the same note.
- **State:** the repository's store, `wake/<chat>/<name>` each; and the
  chat's state, which each turn's `start` reads again from the store:
  its inspector's Scheduled section, and the cards of the messages it
  woke on.

## What changed in heiko-agent

1. `Plugin`, `PluginRun`, `PluginCtx`, `RunPlan`, `ContextView`,
   `Rewrite` and `StopDecision` in a new `heiko_agent::plugin` module,
   with `ToolCall` and `Decision`. `RunHook` and `Agent::hook` are
   gone: plugins are the only extension.
2. `Agent` builds each run's settings from its `RunPlan`, not from the
   agent directly.
3. Compaction moves behind `rewrite_context`, into its own crate,
   `heiko-compaction` (`plugins/heiko-compaction`); an agent adds it with
   `Agent::plugin` ([0006](../decisions/0006-plugin-crates.md)). It is a
   Luau plugin now (ADR 0050).
4. `heiko-store`:
   - a `context` entry kind, which replaces `compaction`;
   - a `plugin` entry kind, for records, which the transcript skips.
5. The loop gains the new call sites:
   - `start` before the session opens;
   - `before_stop`, when a response has no tool calls;
   - `finish`, after the run is stored;
   - `rewrite_context`, at both triggers.
6. `RunEvent::ContextRewritten` marks a rewrite, and a
   `PluginError { plugin, message }` event reports a plugin failure
   that did not end the run.
7. Usage from `ctx.charge` flows into the same total as sub-agent
   usage, and is also stored per plugin (`plugin_costs`). The run emits
   each charge as `RunEvent::PluginCharged { plugin, usage }`, after
   `RunStart` for a charge made in `start`. A charge made in `finish`
   comes after `RunEnd`, so it is only stored. Interfaces fold what
   plugins cost from these, not from the costs plugins put in their
   reports, and show no amounts (ADR 0057).
8. Tools call tools: `ToolCtx::call` and `catalog`, `Exposure`,
   `ToolOutput::structured`, `ToolSource`, `RunPlan::add_tool` and
   `ToolCtx::plugin` (see "Nested calls"). Tool events and the plugins'
   `ToolCall` gain `parent`.

## Nested calls

Built in `heiko_agent::tool`, `heiko_agent::plugin` and the loop. Decided
in [0018](../decisions/0018-codemode-and-mcp.md), for `heiko-codemode`
and `heiko-mcp`.

```rust
pub enum Exposure {
    /// Declared to the model, and callable from tools. The default.
    Direct,
    /// Callable from tools only: never declared, so it costs nothing
    /// against the delta rule.
    Nested,
    /// Declared to the model, never callable from tools (`codemode`).
    ModelOnly,
}

pub trait AgentTool {
    // ...
    fn exposure(&self) -> Exposure { Exposure::Direct }
    /// The JSON schema of `ToolOutput::structured`, if the tool fills it.
    fn output_schema(&self) -> Option<&Value> { None }
}

pub struct ToolOutput {
    pub content: Vec<InputBlock>,
    pub details: Option<Value>,
    /// What a calling tool gets instead of the text; the model never
    /// sees it, and the transcript does not keep it.
    pub structured: Option<Value>,
}

/// Tools that come and go while runs go on, resolved by name at call
/// time: an MCP server's.
#[async_trait]
pub trait ToolSource: Send + Sync + 'static {
    fn tools(&self) -> Vec<Arc<dyn AgentTool>>;
    /// Empty by default.
    fn namespaces(&self) -> Vec<Namespace> { Vec::new() }
    /// Waits until the namespaces are ready, or all of them for `None`,
    /// or until `cancel`. Returns at once by default.
    async fn ready(&self, namespaces: Option<&[String]>, cancel: &CancellationToken) {}
}

/// A group of tools, such as one MCP server's.
pub struct Namespace {
    pub name: String,                 // `mcp__linear`
    pub description: String,
    pub instructions: Option<String>, // a server's instructions
    pub tools: Vec<String>,           // its tools' names
}

impl ToolCtx {
    /// Every tool this call could call, as the run has them now.
    pub fn catalog(&self) -> Catalog;
    /// Calls a tool through the loop, as `<this call's id>/<n>`.
    pub async fn call(&self, name: &str, args: Value)
        -> Result<ToolOutput, ToolError>;
    /// The `PluginCtx` of the plugin that added this tool, for the run.
    pub fn plugin(&self) -> Option<&PluginCtx>;
    /// This call's id: the model's call id, or `<parent>/<n>`.
    pub fn call_id(&self) -> &str;
}

impl Catalog {
    /// The run's `Direct` and `Nested` tools, in the order they were
    /// added, then each source's callable tools that no run tool's name
    /// hides (the first source to offer a name wins).
    pub fn tools(&self) -> &[Arc<dyn AgentTool>];
    pub fn get(&self, name: &str) -> Option<&Arc<dyn AgentTool>>;
    /// The sources' namespaces.
    pub fn namespaces(&self) -> &[Namespace];
    pub fn namespace(&self, name: &str) -> Option<&Namespace>;
    /// Waits on every source's `ready`. A catalog taken afterwards shows
    /// the tools they brought.
    pub async fn ready(&self, namespaces: Option<&[String]>, cancel: &CancellationToken);
}

impl RunPlan {
    /// Adds a tool for this run only: heiko-mcp's direct tools.
    pub fn add_tool(&mut self, tool: Arc<dyn AgentTool>);
    /// The run's tools, the agent's and the ones added so far.
    pub fn tools(&self) -> &[Arc<dyn AgentTool>];
}

pub struct ToolCall {        // what plugins see, in `heiko_agent::plugin`
    pub id: String,
    pub name: String,
    pub args: Value,
    /// For a nested call, the id of the call that made it.
    pub parent: Option<String>,
}
```

- **Who sees what.** The model is declared the run's `Direct` and
  `ModelOnly` tools, and can call only those: a call to a `Nested` tool
  from the model is unknown, as any undeclared name is. A tool can call
  the run's `Direct` and `Nested` tools and the sources' tools.
- **Sources.** `Plugin::tool_source()` returns the plugin's
  `ToolSource`, if any. Its tools are never declared, whatever their
  exposure, and are looked up by name on each call, so a script reaches
  a server that connected after the run started. They should be
  `Nested`; a `ModelOnly` one is not callable, and a tool the model
  should see goes through `add_tool`. A run tool hides a source tool of
  the same name.
- **Per-run tools.** `RunPlan::add_tool` in `Plugin::start` adds a tool
  for that run; a tool of the same name already in the plan is replaced
  in its place. The run's tools are fixed once its session opens, so
  this costs nothing against the delta rule. A tool added with an
  invalid schema fails the run with `AgentError::Schema`.
- **A plugin's tools reach its run.** `ToolCtx::plugin()` is the run's
  `PluginCtx` of the plugin that added the tool, by `Plugin::tools`,
  `add_tool` or its source; `None` for the agent's own tools.
- **Through the loop.** `ToolCtx::call` sends the call to the run's
  loop, which treats it as it treats a model's call: lookup, argument
  repair, validation, `before_tool` and `after_tool_result` for every
  plugin, `ToolStart`, `ToolUpdate` and `ToolEnd` with
  `parent: Some(<the calling call's id>)`. The loop polls nested calls
  in the same `select!` as the batch, so a plugin is still called one
  call at a time, and the nested calls' futures run alongside the
  batch's.
- **Ids.** A nested call's id is `<parent>/<n>`, `n` counting from 1 in
  the order the loop receives the calls. A nested call can make nested
  calls of its own: `call_1/2/1`.
- **Results.** The result goes back to the caller only, never into the
  transcript. A failed call is `Err(ToolError::Output(output))`, with
  the output the model would have seen and the tool's `structured`
  value, if any. `ToolResultView::message` is the turn that made the
  outer call.
- **Scheduling.** Among one caller's nested calls, a `Sequential`
  tool's call waits for the others to finish and runs alone; the
  others run at once. A `Grouped` tool's nested calls run as
  `Parallel` ones do.
- **Cancel.** A nested call's token is a child of its caller's, so the
  run's cancel reaches it. Ending the outer call cancels the nested
  calls it left running, and fails the ones still waiting to start;
  their `ToolEnd`s may come after the outer call's.
- **In heiko-ui.** A nested call gets no card. Its events fold into the
  `CallData::nested` rows of the card of the model's call it came from,
  at any depth, and the card's data drops them when that call ends,
  since a stored run has no events; a tool whose calls should outlast
  it lists them in its result's details (codemode's `calls`). A fold's
  `RunCx::attach` for a nested id lands on that card, `mark` keeps the
  verdict in `CallData::nested_marks` for the call's row without
  changing the card's state, and `dropped` and `cut` answer false: a
  nested result never reaches the model's context. The Events tab lists
  nested calls as `NestedStart` and `NestedEnd`. What the workspace
  does for a call it does for a nested one too: a nested `vcs_land`
  proposes the run's landing, and a nested `spawn`'s sub-agent gets
  its task (`vcs.md`). After the
  model's call ends, they read its `details.calls`, whose rows have
  at least `name` and `status` (`ok` for a call that succeeded).
- **Not callable:** unknown names (`Tool x not found`), `ModelOnly`
  tools (`Tool x cannot be called from a tool`), and any call once the
  outer call has ended, or outside a run. Each fails with a message.

## Open questions

- Should `finish` be awaited before the outcome returns, or run in the
  background? Awaiting is predictable but adds, for example, memory
  distillation to the latency of every run.
- ~~Should plugins be able to add tools per run?~~ Yes, from `start`
  (`RunPlan::add_tool`), decided in
  [0018](../decisions/0018-codemode-and-mcp.md); see "Nested calls".
