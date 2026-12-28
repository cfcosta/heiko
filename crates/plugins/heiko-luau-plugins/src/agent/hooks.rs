//! `heiko_agent::plugin::{Plugin, PluginRun}` hook implementations for Luau plugins.

use std::{collections::HashMap, sync::Arc};

use async_trait::async_trait;
use heiko_agent::{
    error::PluginError,
    event::RunEvent,
    plugin::{
        ContextView,
        Decision,
        FinishedRun,
        Plugin,
        PluginCtx,
        PluginRun,
        RequestView,
        Rewrite,
        RunPlan,
        StopDecision,
        ToolCall,
        ToolResultView,
    },
    tool::{AgentTool, ToolOutput, ToolSource},
};
use heiko_ai::{
    message::{
        AssistantBlock,
        AssistantMessage,
        InputBlock,
        Message,
        TextContent,
        Usage,
    },
    responses::request::ReasoningEffort,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    LuauPlugins,
    MAX_CONTINUATIONS,
    RunState,
    mailbox::in_conversation,
    tools::LiveTools,
};
use crate::{NAME, Record, runtime::Hook};

fn to_value<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("infallible serialization")
}

#[derive(Serialize)]
struct CostPayload {
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write: f64,
    total: f64,
}

#[derive(Serialize)]
struct UsagePayload {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    total_tokens: u64,
    cost: CostPayload,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<u64>,
}

impl From<&Usage> for UsagePayload {
    fn from(usage: &Usage) -> Self {
        Self {
            input: usage.input,
            output: usage.output,
            cache_read: usage.cache_read,
            cache_write: usage.cache_write,
            total_tokens: usage.total_tokens,
            cost: CostPayload {
                input: usage.cost.input,
                output: usage.cost.output,
                cache_read: usage.cost.cache_read,
                cache_write: usage.cost.cache_write,
                total: usage.cost.total,
            },
            reasoning: usage.reasoning,
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum LuauEvent<'a> {
    RunStart {
        turn: u32,
        run: &'a str,
        agent: &'a str,
    },
    RunEnd {
        turn: u32,
        run: &'a str,
        stop: String,
        cost: f64,
    },
    TurnStart {
        turn: u32,
        run: &'a str,
    },
    TurnEnd {
        turn: u32,
        run: &'a str,
        usage: UsagePayload,
    },
    ToolStart {
        turn: u32,
        id: &'a str,
        name: &'a str,
        args: &'a Value,
        #[serde(skip_serializing_if = "Option::is_none")]
        parent: Option<&'a str>,
    },
    ToolEnd {
        turn: u32,
        id: &'a str,
        name: Option<&'a str>,
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        parent: Option<&'a str>,
    },
    Retry {
        turn: u32,
        attempt: u32,
        delay_ms: u64,
        error: &'a str,
    },
    Steered {
        turn: u32,
        text: &'a str,
    },
    Continued {
        turn: u32,
        plugin: &'a str,
        message: &'a str,
    },
    ContextRewritten {
        turn: u32,
        plugin: &'a str,
        tokens_before: u64,
        tokens_after: u64,
        trigger: heiko_agent::plugin::Trigger,
    },
    PluginCharged {
        turn: u32,
        plugin: &'a str,
        usage: UsagePayload,
    },
    PluginError {
        turn: u32,
        plugin: &'a str,
        message: &'a str,
    },
}

#[derive(Serialize)]
struct StartInput<'a> {
    input: &'a str,
    context: &'a [String],
    instructions: Option<&'a str>,
    model: &'a str,
    efforts: Vec<&'static str>,
    prefix_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    effort: Option<&'static str>,
}

#[derive(Default, Deserialize)]
struct StartAnswer {
    #[serde(default)]
    fail: Option<String>,
    #[serde(default)]
    assignment: Option<Value>,
    #[serde(default)]
    input: Option<String>,
    #[serde(default)]
    context: Option<Vec<Value>>,
    #[serde(default)]
    instructions: Option<String>,
    #[serde(default)]
    effort: Option<String>,
}

#[derive(Serialize)]
struct BeforeToolInput<'a> {
    id: &'a str,
    name: &'a str,
    args: &'a Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    parent: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    nested: Option<bool>,
}

#[derive(Default, Deserialize)]
struct BeforeToolAnswer {
    #[serde(default)]
    decision: Option<String>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    args: Value,
}

#[derive(Serialize)]
struct RewriteContextInput {
    trigger: heiko_agent::plugin::Trigger,
    turn: u32,
    tokens: u64,
    messages: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    window: Option<u64>,
}

#[derive(Default, Deserialize)]
struct RewriteContextAnswer {
    #[serde(default)]
    rewrite: Option<Value>,
}

#[derive(Default, Deserialize)]
struct RewriteDetails {
    #[serde(default)]
    plugin: Option<String>,
    #[serde(default)]
    says: Option<String>,
    #[serde(default)]
    body: Option<Value>,
}

#[derive(Serialize)]
struct RewrittenInput<'a> {
    plugin: Option<&'a str>,
    before: usize,
    after: usize,
    drops_conversation: bool,
}

#[derive(Serialize)]
struct ToolImagePayload<'a> {
    mime_type: &'a str,
    bytes: usize,
}

#[derive(Serialize)]
struct AfterToolResultInput<'a> {
    id: &'a str,
    name: &'a str,
    args: &'a Value,
    ok: bool,
    text: String,
    truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    structured: Option<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    images: Vec<ToolImagePayload<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    parent: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    nested: Option<bool>,
}

#[derive(Default, Deserialize)]
struct AfterToolResultAnswer {
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    flag: Option<bool>,
    #[serde(default)]
    details: Option<Value>,
}

#[derive(Serialize)]
struct BeforeStopInput<'a> {
    text: &'a str,
    turn: u32,
    reason: &'static str,
}

#[derive(Default, Deserialize)]
struct BeforeStopAnswer {
    #[serde(default)]
    decision: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Serialize)]
struct BeforeRequestInput<'a> {
    model: &'a str,
    turn: u32,
    messages: usize,
    replies: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    effort: Option<ReasoningEffort>,
}

#[derive(Default, Deserialize)]
struct BeforeRequestAnswer {
    #[serde(default)]
    reset_effort: Option<bool>,
    #[serde(default)]
    effort: Option<Value>,
}

#[derive(Serialize)]
struct TurnCall {
    name: String,
    ok: bool,
}

#[derive(Serialize)]
struct TurnCommitPayload {
    change: String,
    paths: Vec<String>,
}

#[derive(Serialize)]
struct TurnEndInput<'a> {
    turn: u32,
    text: &'a str,
    calls: &'a [TurnCall],
    cost: f64,
    tokens: u64,
    usage: UsagePayload,
    #[serde(skip_serializing_if = "Option::is_none")]
    commit: Option<TurnCommitPayload>,
}

#[derive(Serialize)]
struct RunEndInput<'a> {
    stop: String,
    turns: u32,
    cost: f64,
    usage: UsagePayload,
    text: &'a str,
}

/// Estimated tokens remaining after rewriting `before` into `after`,
/// starting from `tokens`.
fn tokens_after(tokens: u64, before: &[Message], after: &[Message]) -> u64 {
    heiko_agent::context::estimate_tokens_after_rewrite(tokens, before, after)
}

/// Adds what a plugin's `start` answered to `plan`: its texts after the
/// context's, its instructions after the run's, and the message the
/// model gets in place of the run's, unless a plugin before it
/// (`replaced`) gave one.
/// What the tool `name` does (ADR 0060), for `before_tool`: the kind one
/// of the active Luau plugins declares for it, else the kind of one of
/// heiko's own tools; `None` for a tool no one says.
fn tool_kind(actives: &[super::Active], name: &str) -> Option<&'static str> {
    actives
        .iter()
        .flat_map(|active| active.loaded.declaration.tools.iter())
        .find(|tool| tool.name == name)
        .and_then(|tool| tool.kind)
        .or_else(|| heiko_ui_data::theme::ToolKind::of(name))
        .map(heiko_ui_data::theme::ToolKind::name)
}

fn apply_start(plan: &mut RunPlan, answer: StartAnswer, replaced: &mut bool) {
    if !*replaced && let Some(input) = answer.input {
        plan.input = input;
        *replaced = true;
    }
    plan.context
        .extend(
            answer
                .context
                .into_iter()
                .flatten()
                .filter_map(|v| match v {
                    Value::String(s) => Some(s),
                    _ => None,
                }),
        );
    if let Some(added) = answer.instructions {
        plan.instructions = Some(match plan.instructions.take() {
            Some(own) if !own.is_empty() => format!("{own}\n\n{added}"),
            _ => added,
        });
    }
    // The effort, before the session opens: on auto only, and the first
    // plugin that sets one sets it.
    if plan.reasoning.is_none()
        && let Some(effort) =
            answer.effort.as_deref().and_then(ReasoningEffort::parse)
    {
        plan.reasoning = Some(effort);
    }
}

/// The most of a result's text `after_tool_result` is given, well inside
/// what a hook's input may hold.
const RESULT_TEXT: usize = 256 * 1024;

/// `output`'s text, cut at [`RESULT_TEXT`], and whether it was.
fn result_text(output: &ToolOutput) -> (String, bool) {
    let mut text = String::new();
    for block in &output.content {
        if let InputBlock::Text(content) = block {
            text.push_str(&content.text);
        }
    }
    if text.len() <= RESULT_TEXT {
        return (text, false);
    }
    let mut end = RESULT_TEXT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    (text, true)
}

/// `output` with `text` in place of its text; its other blocks, such as
/// images, stay.
fn replace_text(output: &mut ToolOutput, text: &str) {
    output
        .content
        .retain(|block| !matches!(block, InputBlock::Text(_)));
    output.content.insert(
        0,
        InputBlock::Text(TextContent {
            text: text.to_owned(),
            text_signature: None,
        }),
    );
}

/// Decoded byte length of a base64 payload (ignoring trailing `=` padding
/// and ASCII whitespace).
fn base64_decoded_len(data: &str) -> usize {
    let trimmed = data.trim();
    if trimmed.is_empty() {
        return 0;
    }
    let non_ws: usize =
        trimmed.bytes().filter(|b| !b.is_ascii_whitespace()).count();
    let pad = trimmed
        .bytes()
        .rev()
        .filter(|b| !b.is_ascii_whitespace())
        .take_while(|&b| b == b'=')
        .count()
        .min(2);
    (non_ws / 4).saturating_mul(3).saturating_sub(pad)
}

/// Clones `value` when its serialized JSON fits inside [`RESULT_TEXT`],
/// preventing oversized tool details from exhausting the Luau VM heap.
fn bounded_json(value: &Value) -> Option<Value> {
    serde_json::to_string(value)
        .ok()
        .filter(|s| s.len() <= RESULT_TEXT)
        .map(|_| value.clone())
}

/// `event` as `on_event` hears it, by the kind `events` names: both the
/// run's own events and sub-agent / nested-call events (with `parent`),
/// plus turn and plugin usage; streaming deltas stay out (ADR 0068).
fn luau_event(
    event: &RunEvent,
    turn: u32,
    names: &HashMap<String, String>,
) -> Option<(&'static str, Value)> {
    let (kind, payload) = match event {
        RunEvent::RunStart { run, agent } => (
            "run_start",
            LuauEvent::RunStart {
                turn,
                run: &run.0,
                agent: agent.as_ref(),
            },
        ),
        RunEvent::RunEnd { run, stop, cost } => (
            "run_end",
            LuauEvent::RunEnd {
                turn,
                run: &run.0,
                stop: format!("{stop:?}"),
                cost: *cost,
            },
        ),
        RunEvent::TurnStart { run, turn } => (
            "turn_start",
            LuauEvent::TurnStart {
                turn: *turn,
                run: &run.0,
            },
        ),
        RunEvent::TurnEnd { run, turn, usage } => (
            "turn_end",
            LuauEvent::TurnEnd {
                turn: *turn,
                run: &run.0,
                usage: usage.into(),
            },
        ),
        RunEvent::ToolStart {
            call_id,
            tool,
            args,
            parent,
            ..
        } => (
            "tool_start",
            LuauEvent::ToolStart {
                turn,
                id: call_id,
                name: tool.as_ref(),
                args,
                parent: parent.as_deref(),
            },
        ),
        RunEvent::ToolEnd {
            call_id,
            is_error,
            parent,
            ..
        } => (
            "tool_end",
            LuauEvent::ToolEnd {
                turn,
                id: call_id,
                name: names.get(call_id).map(String::as_str),
                ok: !is_error,
                parent: parent.as_deref(),
            },
        ),
        RunEvent::Retry {
            attempt,
            delay,
            error,
            ..
        } => (
            "retry",
            LuauEvent::Retry {
                turn,
                attempt: *attempt,
                delay_ms: delay.as_millis() as u64,
                error,
            },
        ),
        RunEvent::Steered { text, .. } => {
            ("steered", LuauEvent::Steered { turn, text })
        }
        RunEvent::Continued {
            plugin, message, ..
        } => (
            "continued",
            LuauEvent::Continued {
                turn,
                plugin: plugin.as_ref(),
                message,
            },
        ),
        RunEvent::ContextRewritten {
            plugin,
            tokens_before,
            tokens_after,
            trigger,
            ..
        } => (
            "context_rewritten",
            LuauEvent::ContextRewritten {
                turn,
                plugin: plugin.as_ref(),
                tokens_before: *tokens_before,
                tokens_after: *tokens_after,
                trigger: *trigger,
            },
        ),
        RunEvent::PluginCharged { plugin, usage, .. } => (
            "plugin_charged",
            LuauEvent::PluginCharged {
                turn,
                plugin: plugin.as_ref(),
                usage: usage.into(),
            },
        ),
        RunEvent::PluginError {
            plugin, message, ..
        } => (
            "plugin_error",
            LuauEvent::PluginError {
                turn,
                plugin: plugin.as_ref(),
                message,
            },
        ),
        _ => return None,
    };
    Some((kind, to_value(&payload)))
}

pub(super) fn hook_name(hook: &Hook) -> String {
    match hook {
        Hook::Tool(name) => format!("tool {name}"),
        Hook::Step(name) => format!("step of {name}"),
        Hook::Start => "start".into(),
        Hook::BeforeTool => "before_tool".into(),
        Hook::BeforeRequest => "before_request".into(),
        Hook::AfterToolResult => "after_tool_result".into(),
        Hook::RewriteContext => "rewrite_context".into(),
        Hook::Rewritten => "rewritten".into(),
        Hook::BeforeStop => "before_stop".into(),
        Hook::TurnEnd => "turn_end".into(),
        Hook::OnEvent => "on_event".into(),
        Hook::Title => "title".into(),
        Hook::Notify => "notify".into(),
        Hook::PrDraft => "pr_draft".into(),
        Hook::Forge(name) => format!("forge.{name}"),
        Hook::Job(name) => format!("jobs.{name}"),
        Hook::ProjectData => "project_data".into(),
        Hook::App => "app".into(),
        Hook::AppPage => "page".into(),
        Hook::AppSetup => "setup".into(),
        Hook::AppModels => "models".into(),
        Hook::ListCommands => "commands.list".into(),
        Hook::Recover => "recover".into(),
        Hook::ReceiveWork => "receive_work".into(),
        Hook::RunStarted => "run_started".into(),
        Hook::RunPublished => "run_published".into(),
        Hook::Page(name) => format!("pages.{name}"),
        Hook::RunEnd => "run_end".into(),
        Hook::View => "view".into(),
        Hook::SettingsView => "settings.view".into(),
        Hook::Action(name) => format!("action {name}"),
    }
}

#[async_trait]
impl Plugin for LuauPlugins {
    fn name(&self) -> &str {
        NAME
    }

    /// The tools of the versions active as the run starts, declared to
    /// the model.
    fn tools(&self) -> Vec<Arc<dyn AgentTool>> {
        self.tools_now()
    }

    /// The tools of the versions active now: those that came after the
    /// run started, for code mode.
    fn tool_source(&self) -> Option<Arc<dyn ToolSource>> {
        Some(Arc::new(LiveTools(self.clone())))
    }

    async fn start(
        &self,
        plan: &mut RunPlan,
        ctx: &PluginCtx,
    ) -> Result<Box<dyn PluginRun>, PluginError> {
        let shared = self.0.run_state(&ctx.run);
        let live_turn = {
            let mut state = shared.lock().expect("not poisoned");
            inherit(plan, &mut state);
            state.live_turn.clone()
        };
        let actives = self.0.active();
        self.0.warm_mailboxes(&actives, &shared, ctx).await;
        let mut drawn = HashMap::new();
        let initial_views = self
            .0
            .draw_initial_views(&actives, &shared, ctx, &mut drawn)
            .await;
        ctx.publish_all(&initial_views).await;
        // What each plugin adds to what the run starts with; the
        // ones after it see it.
        let mut replaced = false;
        for active in self.0.active().iter() {
            if !active.loaded.declaration.hooks.start {
                continue;
            }
            // The prefix a change of effort resends uncached: what
            // the run inherits, and its instructions.
            let prefix = plan.inherited_tokens()
                + heiko_agent::output::estimate_tokens(
                    plan.instructions.as_deref().unwrap_or_default(),
                );
            let efforts = self.0.bindings.dispatch.as_ref().map_or_else(
                || heiko_ai::model::efforts(plan.model()),
                |dispatch| dispatch.registry.efforts_for(plan.model()),
            );
            // `effort` is left out on auto, so it is `nil` in Luau, not `json.null`.
            let input = to_value(&StartInput {
                input: &plan.input,
                context: &plan.context,
                instructions: plan.instructions.as_deref(),
                model: plan.model(),
                // The efforts the run's model takes, lowest first.
                efforts: efforts
                    .into_iter()
                    .map(ReasoningEffort::as_str)
                    .collect(),
                prefix_tokens: prefix,
                effort: plan.reasoning.map(ReasoningEffort::as_str),
            });
            let Some(answer) = self
                .0
                .call_unlocked(
                    active,
                    Hook::Start,
                    input,
                    &shared,
                    ctx,
                    self.0.reach(active, ctx, None),
                )
                .await
            else {
                continue;
            };
            let answer: StartAnswer =
                serde_json::from_value(answer).unwrap_or_default();
            // A plugin that cannot check the run ends it.
            if let Some(why) = answer.fail {
                let name = &active.loaded.declaration.name;
                return Err(PluginError::Message(format!("{name}: {why}")));
            }
            if active.loaded.declaration.name == crate::names::ISSUES
                && let Some(link) = &self.0.issue_link
                && let Some(assignment) = answer.assignment.as_ref()
            {
                let issue = serde_json::from_value(assignment.clone())
                    .map_err(|error| PluginError::Message(error.to_string()))?;
                link.attach(issue)
                    .map_err(|error| PluginError::Message(error.to_owned()))?;
            }
            apply_start(plan, answer, &mut replaced);
        }
        Ok(Box::new(LuauRun {
            plugins: self.clone(),
            state: shared,
            live_turn,
            drawn,
            continued: HashMap::new(),
            turn: 0,
            text: String::new(),
            names: HashMap::new(),
            calls: Vec::new(),
        }))
    }

    /// An idle run's compaction takes the plugins in when one of them
    /// rewrites the context.
    async fn start_idle(
        &self,
        plan: &RunPlan,
        ctx: &PluginCtx,
    ) -> Result<Option<Box<dyn PluginRun>>, PluginError> {
        if !self
            .0
            .active()
            .iter()
            .any(|active| active.loaded.declaration.hooks.rewrite_context)
        {
            return Ok(None);
        }
        let shared = self.0.run_state(&ctx.run);
        let live_turn = {
            let mut state = shared.lock().expect("not poisoned");
            inherit(plan, &mut state);
            state.live_turn.clone()
        };
        Ok(Some(Box::new(LuauRun {
            plugins: self.clone(),
            state: shared,
            live_turn,
            drawn: HashMap::new(),
            continued: HashMap::new(),
            turn: 0,
            text: String::new(),
            names: HashMap::new(),
            calls: Vec::new(),
        })))
    }
}

/// The state a fork, a resumed or an idle run inherits: each plugin's
/// last.
fn inherit(plan: &RunPlan, state: &mut RunState) {
    for (plugin, kept) in crate::last_states(plan.records()) {
        state.models.insert(plugin, kept);
    }
    {
        let mut last =
            state.last_views.lock().unwrap_or_else(|e| e.into_inner());
        for (plugin, view) in crate::last_views(plan.records()) {
            last.insert(plugin, view);
        }
    }
    state.journals = crate::open_journals(plan.records());
}

/// The plugins' part in one run.
struct LuauRun {
    plugins: LuauPlugins,
    state: Arc<std::sync::Mutex<RunState>>,
    /// Shared live turn counter read by hooks and mailbox `view()` draws.
    live_turn: Arc<std::sync::atomic::AtomicU32>,
    /// The digest of each plugin's version the run last drew.
    drawn: HashMap<String, String>,
    /// Times each plugin's `before_stop` kept the run going.
    continued: HashMap<String, u32>,
    turn: u32,
    /// The current turn's text and its calls, by id.
    text: String,
    names: HashMap<String, String>,
    calls: Vec<TurnCall>,
}

#[async_trait]
impl PluginRun for LuauRun {
    async fn before_tool(
        &mut self,
        call: &mut ToolCall,
        ctx: &PluginCtx,
    ) -> Result<Decision, PluginError> {
        let inner = &self.plugins.0;
        let actives = inner.active();
        let kind = tool_kind(&actives, &call.name);
        for active in actives.iter() {
            if !active.loaded.declaration.hooks.before_tool {
                continue;
            }
            let input = to_value(&BeforeToolInput {
                id: &call.id,
                name: &call.name,
                args: &call.args,
                kind,
                parent: call.parent.as_deref(),
                nested: call.parent.is_some().then_some(true),
            });
            let Some(answer) = inner
                .call_unlocked(
                    active,
                    Hook::BeforeTool,
                    input,
                    &self.state,
                    ctx,
                    inner.reach(active, ctx, None),
                )
                .await
            else {
                continue;
            };
            let answer: BeforeToolAnswer =
                serde_json::from_value(answer).unwrap_or_default();
            match answer.decision.as_deref() {
                Some("block") => {
                    return Ok(Decision::Block(
                        answer.reason.unwrap_or_default(),
                    ));
                }
                Some("rewrite") => {
                    if answer.args.is_object() {
                        call.args = answer.args;
                    } else {
                        let name = &active.loaded.declaration.name;
                        let error = "`rewrite_args` must return a JSON object"
                            .to_owned();
                        ctx.publish(&Record::Error {
                            plugin: name.clone(),
                            hook: hook_name(&Hook::BeforeTool),
                            error: error.clone(),
                        })
                        .await;
                        return Err(PluginError::Message(format!(
                            "{name}: {error}"
                        )));
                    }
                }
                _ => {}
            }
        }
        Ok(Decision::Allow)
    }

    async fn rewrite_context(
        &mut self,
        view: &ContextView<'_>,
        ctx: &PluginCtx,
    ) -> Result<Option<Rewrite>, PluginError> {
        let inner = &self.plugins.0;
        if !inner
            .active()
            .iter()
            .any(|active| active.loaded.declaration.hooks.rewrite_context)
        {
            return Ok(None);
        }
        let mut tokens = view.tokens;
        let mut combined: Option<(Rewrite, heiko_store::Transcript)> = None;
        let mut cascaded: Vec<String> = Vec::new();
        // What a hook asks in the run's conversation (`infer{
        // conversation }`), asked here, which holds it.
        let (asks, mut asked) = tokio::sync::mpsc::channel(8);
        // Why the plugins that failed did: the run hears it when none
        // rewrites, as a failed overflow's error.
        let mut failed = Vec::new();
        // On non-overflow triggers, the first plugin that rewrites wins.
        // On `Trigger::Overflow`, if a rewrite still leaves estimated
        // tokens at or above the model's context window, subsequent
        // rewriters receive the updated transcript until the overflow
        // is resolved or no rewriters remain (ADR 0068).
        for active in inner.active().iter() {
            if !active.loaded.declaration.hooks.rewrite_context {
                continue;
            }
            let current = combined
                .as_ref()
                .map_or(view.transcript, |(_, messages)| messages);
            // `window` is left out when the model's is not known, so it is `nil` in Luau.
            let input = to_value(&RewriteContextInput {
                trigger: view.trigger,
                turn: view.turn,
                tokens,
                messages: crate::rewrite::summary(current),
                window: view.window,
            });
            let hook = Hook::RewriteContext;
            let reach = inner.reach_asking(
                active,
                ctx,
                Some(current),
                Some(asks.clone()),
            );
            let Some((ready, failures)) = inner
                .ready_hook(active, &hook, input, &self.state, ctx, reach, None)
                .await
            else {
                continue;
            };
            let outcome = in_conversation(
                ready.run(active, &hook),
                &mut asked,
                current,
                view.conversation,
                ctx,
            )
            .await;
            let name = &active.loaded.declaration.name;
            if let Some(error) = &outcome.error {
                failed.push(format!("{name}: {error}"));
            }
            let answer =
                inner.apply(active, &hook, outcome, &failures, ctx).await;
            let Some(answer) = answer else {
                continue;
            };
            let answer: RewriteContextAnswer =
                serde_json::from_value(answer).unwrap_or_default();
            let Some(rewrite_value) = answer.rewrite else {
                continue;
            };
            match crate::rewrite::rebuild(
                current,
                &rewrite_value,
                name,
                ctx.now(),
            ) {
                Ok(Some(mut rewrite)) => {
                    let messages = rewrite.apply_to(current)?;
                    let next_tokens = tokens_after(tokens, current, &messages);
                    if let Some((previous, _)) = combined.take() {
                        rewrite = rewrite.after(previous)?;
                    }
                    cascaded.push(name.clone());
                    if cascaded.len() > 1
                        && let Some(obj) = rewrite.details.as_object_mut()
                    {
                        obj.insert("cascaded".into(), to_value(&cascaded));
                    }
                    tokens = next_tokens;
                    combined = Some((rewrite, messages));
                    let resolved = view.trigger
                        != heiko_agent::plugin::Trigger::Overflow
                        || view.window.is_none_or(|w| tokens < w);
                    if resolved {
                        break;
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    failed.push(format!("{name}: {error}"));
                    ctx.publish(&Record::Error {
                        plugin: name.clone(),
                        hook: hook_name(&hook),
                        error,
                    })
                    .await;
                }
            }
        }
        if let Some((rewrite, _)) = combined {
            return Ok(Some(rewrite));
        }
        if failed.is_empty() {
            return Ok(None);
        }
        Err(PluginError::Message(failed.join("; ")))
    }

    async fn rewritten(
        &mut self,
        replaced: &[heiko_ai::message::Message],
        rewrite: &Rewrite,
        ctx: &PluginCtx,
    ) -> Result<(), PluginError> {
        let inner = &self.plugins.0;
        let details: RewriteDetails =
            serde_json::from_value(rewrite.details.clone()).unwrap_or_default();
        // A rewrite of one of its packages is drawn under that package's
        // name, saying what it says it did: the record comes before the
        // run shows the rewrite.
        if let Some(by) = details.plugin.as_deref().filter(|by| {
            inner.active().iter().any(|active| {
                let declaration = &active.loaded.declaration;
                declaration.name == *by && declaration.hooks.rewrite_context
            })
        }) {
            ctx.publish(&Record::Rewrote {
                plugin: by.to_owned(),
                says: details.says,
                body: details.body,
            })
            .await;
        }
        let input = to_value(&RewrittenInput {
            plugin: details.plugin.as_deref(),
            before: replaced.len(),
            after: rewrite.slots.len(),
            drops_conversation: rewrite.drops_conversation,
        });
        for active in inner.active().iter() {
            inner
                .call_unlocked(
                    active,
                    Hook::Rewritten,
                    input.clone(),
                    &self.state,
                    ctx,
                    inner.reach(active, ctx, Some(replaced)),
                )
                .await;
        }
        Ok(())
    }

    async fn after_tool_result(
        &mut self,
        view: &ToolResultView<'_>,
        output: &mut ToolOutput,
        ctx: &PluginCtx,
    ) -> Result<(), PluginError> {
        let inner = &self.plugins.0;
        if !inner
            .active()
            .iter()
            .any(|active| active.loaded.declaration.hooks.after_tool_result)
        {
            return Ok(());
        }
        // The conversation as the call found it: what came before its
        // turn, and the message that made it.
        let mut seen = view.transcript.to_vec();
        seen.push(Message::Assistant(view.message.clone()));
        for active in inner.active().iter() {
            if !active.loaded.declaration.hooks.after_tool_result {
                continue;
            }
            let (text, truncated) = result_text(output);
            let images: Vec<ToolImagePayload<'_>> = output
                .content
                .iter()
                .filter_map(|block| match block {
                    InputBlock::Image(image) => Some(ToolImagePayload {
                        mime_type: &image.mime_type,
                        bytes: base64_decoded_len(&image.data),
                    }),
                    _ => None,
                })
                .collect();
            // A call a tool made goes back to that tool, never to the
            // model.
            let input = to_value(&AfterToolResultInput {
                id: &view.call.id,
                name: &view.call.name,
                args: &view.call.args,
                ok: !view.is_error,
                text,
                truncated,
                details: output.details.as_ref().and_then(bounded_json),
                structured: output.structured.as_ref().and_then(bounded_json),
                images,
                parent: view.call.parent.as_deref(),
                nested: view.call.parent.is_some().then_some(true),
            });
            let Some(answer) = inner
                .call_unlocked(
                    active,
                    Hook::AfterToolResult,
                    input,
                    &self.state,
                    ctx,
                    inner.reach(active, ctx, Some(&seen)),
                )
                .await
            else {
                continue;
            };
            let answer: AfterToolResultAnswer =
                serde_json::from_value(answer).unwrap_or_default();
            // The plugins after it read the result as it left it.
            if let Some(text) = answer.text {
                replace_text(output, &text);
                if answer.flag != Some(false) {
                    ctx.publish(&Record::Flag {
                        plugin: active.loaded.declaration.name.clone(),
                        call_id: view.call.id.clone(),
                        reason: "changed what the model reads of it".into(),
                    })
                    .await;
                }
            }
            if let Some(details) = answer.details {
                output.details = Some(details);
            }
        }
        Ok(())
    }

    async fn before_stop(
        &mut self,
        message: &AssistantMessage,
        ctx: &PluginCtx,
    ) -> Result<StopDecision, PluginError> {
        let inner = &self.plugins.0;
        let text: String = message
            .content
            .iter()
            .filter_map(|block| match block {
                AssistantBlock::Text(text) => Some(text.text.as_str()),
                _ => None,
            })
            .collect();
        let input = to_value(&BeforeStopInput {
            text: &text,
            turn: self.turn,
            reason: "stop",
        });
        for active in inner.active().iter() {
            if !active.loaded.declaration.hooks.before_stop {
                continue;
            }
            let name = &active.loaded.declaration.name;
            let most = active
                .loaded
                .declaration
                .continues
                .map_or(MAX_CONTINUATIONS, |limit| u32::from(limit.get()));
            if self.continued.get(name).copied().unwrap_or(0) >= most {
                continue;
            }
            let Some(answer) = inner
                .call_unlocked(
                    active,
                    Hook::BeforeStop,
                    input.clone(),
                    &self.state,
                    ctx,
                    inner.reach(active, ctx, None),
                )
                .await
            else {
                continue;
            };
            let answer: BeforeStopAnswer =
                serde_json::from_value(answer).unwrap_or_default();
            if answer.decision.as_deref() == Some("continue") {
                *self.continued.entry(name.clone()).or_default() += 1;
                return Ok(StopDecision::Continue(
                    answer.message.unwrap_or_default(),
                ));
            }
        }
        Ok(StopDecision::Stop)
    }

    /// Takes the versions active now, before each request, and draws
    /// the view of each plugin whose version changed or that is new.
    async fn before_request(
        &mut self,
        view: &RequestView<'_>,
        ctx: &PluginCtx,
    ) -> Result<Option<heiko_agent::plugin::RequestPatch>, PluginError> {
        let inner = &self.plugins.0;
        inner.refresh().await;
        for active in inner.active().iter() {
            let name = &active.loaded.declaration.name;
            let needs_draw =
                self.drawn.get(name) != Some(&active.loaded.digest);
            if needs_draw {
                self.drawn
                    .insert(name.clone(), active.loaded.digest.clone());
                inner.draw_unlocked(active, &self.state, ctx, None).await;
            }
        }
        // The first plugin that picks an effort sets it.
        // `effort` is left out at the model's default, so it is `nil` in Luau.
        let input = to_value(&BeforeRequestInput {
            model: view.model,
            turn: view.turn,
            messages: view.transcript.len(),
            replies: view
                .transcript
                .iter()
                .filter(|message| matches!(message, Message::Assistant(_)))
                .count(),
            effort: view.effort,
        });
        for active in inner.active().iter() {
            if !active.loaded.declaration.hooks.before_request {
                continue;
            }
            let Some(answer) = inner
                .call_unlocked(
                    active,
                    Hook::BeforeRequest,
                    input.clone(),
                    &self.state,
                    ctx,
                    inner.reach(active, ctx, Some(view.transcript)),
                )
                .await
            else {
                continue;
            };
            let answer: BeforeRequestAnswer =
                serde_json::from_value(answer).unwrap_or_default();
            if answer.reset_effort.unwrap_or(false) {
                return Ok(Some(
                    heiko_agent::plugin::RequestPatch::default_reasoning(),
                ));
            }
            if let Some(effort) = answer.effort.and_then(|effort| {
                serde_json::from_value::<ReasoningEffort>(effort).ok()
            }) {
                return Ok(Some(heiko_agent::plugin::RequestPatch::reasoning(
                    effort,
                )));
            }
        }
        Ok(None)
    }

    async fn on_event(&mut self, event: &RunEvent, ctx: &PluginCtx) {
        let inner = &self.plugins.0;
        if let Some((kind, input)) = luau_event(event, self.turn, &self.names) {
            for active in inner.active().iter() {
                if !active.loaded.declaration.events.iter().any(|e| e == kind) {
                    continue;
                }
                inner
                    .call_unlocked(
                        active,
                        Hook::OnEvent,
                        input.clone(),
                        &self.state,
                        ctx,
                        inner.reach(active, ctx, None),
                    )
                    .await;
            }
        }
        let turn_end_input = match event {
            RunEvent::TurnStart { turn, .. } => {
                self.turn = *turn;
                self.live_turn
                    .store(*turn, std::sync::atomic::Ordering::Relaxed);
                self.text.clear();
                self.calls.clear();
                None
            }
            RunEvent::TextDelta { delta, .. } => {
                self.text.push_str(delta);
                None
            }
            RunEvent::ToolStart { call_id, tool, .. } => {
                self.names.insert(call_id.clone(), tool.to_string());
                None
            }
            RunEvent::ToolEnd {
                call_id,
                is_error,
                parent,
                ..
            } => {
                let name = self.names.remove(call_id).unwrap_or_default();
                if parent.is_none() {
                    self.calls.push(TurnCall {
                        name,
                        ok: !is_error,
                    });
                }
                None
            }
            RunEvent::TurnEnd { turn, usage, .. } => {
                // The turn's commit, which the run's workspace made as it
                // heard the turn end, before the plugins hear it.
                let commit = inner
                    .commit
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                    .map(|commit| TurnCommitPayload {
                        change: commit.change_id,
                        paths: commit.paths,
                    });
                Some(to_value(&TurnEndInput {
                    turn: *turn,
                    text: &self.text,
                    calls: &self.calls,
                    cost: usage.cost.total,
                    tokens: usage.input
                        + usage.output
                        + usage.cache_read
                        + usage.cache_write,
                    usage: usage.into(),
                    commit,
                }))
            }
            _ => None,
        };
        if let Some(input) = turn_end_input {
            for active in inner.active().iter() {
                if !active.loaded.declaration.hooks.turn_end {
                    continue;
                }
                inner
                    .call_unlocked(
                        active,
                        Hook::TurnEnd,
                        input.clone(),
                        &self.state,
                        ctx,
                        inner.reach(active, ctx, None),
                    )
                    .await;
            }
        }
    }

    async fn finish(&mut self, run: &FinishedRun<'_>, ctx: &PluginCtx) {
        let inner = &self.plugins.0;
        let input = to_value(&RunEndInput {
            stop: format!("{:?}", run.stop),
            turns: self.turn,
            cost: run.usage.cost.total,
            usage: run.usage.into(),
            text: run.text,
        });
        for active in inner.active().iter() {
            inner
                .call_unlocked(
                    active,
                    Hook::RunEnd,
                    input.clone(),
                    &self.state,
                    ctx,
                    inner.reach(active, ctx, Some(run.transcript)),
                )
                .await;
        }
        inner.runs.lock().expect("not poisoned").remove(&ctx.run);
    }
}
