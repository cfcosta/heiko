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
use serde_json::{Value, json};

use super::{
    LuauPlugins,
    MAX_CONTINUATIONS,
    RunState,
    mailbox::in_conversation,
    tools::LiveTools,
};
use crate::{NAME, Record, runtime::Hook};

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

fn apply_start(plan: &mut RunPlan, answer: &Value, replaced: &mut bool) {
    if !*replaced && let Some(input) = answer["input"].as_str() {
        plan.input = input.to_owned();
        *replaced = true;
    }
    plan.context.extend(
        answer["context"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned),
    );
    if let Some(added) = answer["instructions"].as_str() {
        plan.instructions = Some(match plan.instructions.take() {
            Some(own) if !own.is_empty() => format!("{own}\n\n{added}"),
            _ => added.to_owned(),
        });
    }
    // The effort, before the session opens: on auto only, and the first
    // plugin that sets one sets it.
    if plan.reasoning.is_none()
        && let Some(effort) =
            answer["effort"].as_str().and_then(ReasoningEffort::parse)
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

/// Full token and cost breakdown of [`Usage`] for Luau hooks (ADR 0068).
fn usage_json(usage: &Usage) -> Value {
    let mut out = json!({
        "input": usage.input,
        "output": usage.output,
        "cache_read": usage.cache_read,
        "cache_write": usage.cache_write,
        "total_tokens": usage.total_tokens,
        "cost": {
            "input": usage.cost.input,
            "output": usage.cost.output,
            "cache_read": usage.cost.cache_read,
            "cache_write": usage.cost.cache_write,
            "total": usage.cost.total,
        },
    });
    if let Some(reasoning) = usage.reasoning {
        out["reasoning"] = json!(reasoning);
    }
    out
}

/// `event` as `on_event` hears it, by the kind `events` names: both the
/// run's own events and sub-agent / nested-call events (with `parent`),
/// plus turn and plugin usage; streaming deltas stay out (ADR 0068).
fn luau_event(
    event: &RunEvent,
    turn: u32,
    names: &HashMap<String, String>,
) -> Option<(&'static str, Value)> {
    Some(match event {
        RunEvent::RunStart {
            run,
            parent,
            agent,
            call,
        } => {
            let mut body = json!({
                "kind": "run_start",
                "turn": turn,
                "run": run.0,
                "agent": agent.as_ref(),
            });
            if let Some(parent) = parent {
                body["parent"] = json!(parent.0);
            }
            if let Some(call) = call {
                body["call"] = json!(call.as_ref());
            }
            ("run_start", body)
        }
        RunEvent::RunEnd {
            run,
            parent,
            stop,
            cost,
        } => {
            let mut body = json!({
                "kind": "run_end",
                "turn": turn,
                "run": run.0,
                "stop": format!("{stop:?}"),
                "cost": cost,
            });
            if let Some(parent) = parent {
                body["parent"] = json!(parent.0);
            }
            ("run_end", body)
        }
        RunEvent::TurnStart { run, turn } => (
            "turn_start",
            json!({ "kind": "turn_start", "turn": turn, "run": run.0 }),
        ),
        RunEvent::TurnEnd { run, turn, usage } => (
            "turn_end",
            json!({
                "kind": "turn_end",
                "turn": turn,
                "run": run.0,
                "usage": usage_json(usage),
            }),
        ),
        RunEvent::ToolStart {
            call_id,
            tool,
            args,
            parent,
            ..
        } => {
            let mut body = json!({
                "kind": "tool_start",
                "turn": turn,
                "id": call_id,
                "name": tool.as_ref(),
                "args": args,
            });
            if let Some(parent) = parent {
                body["parent"] = json!(parent);
            }
            ("tool_start", body)
        }
        RunEvent::ToolEnd {
            call_id,
            is_error,
            parent,
            ..
        } => {
            let mut body = json!({
                "kind": "tool_end",
                "turn": turn,
                "id": call_id,
                "name": names.get(call_id),
                "ok": !is_error,
            });
            if let Some(parent) = parent {
                body["parent"] = json!(parent);
            }
            ("tool_end", body)
        }
        RunEvent::Retry {
            attempt,
            delay,
            error,
            ..
        } => (
            "retry",
            json!({
                "kind": "retry",
                "turn": turn,
                "attempt": attempt,
                "delay_ms": delay.as_millis() as u64,
                "error": error,
            }),
        ),
        RunEvent::Steered { text, .. } => (
            "steered",
            json!({ "kind": "steered", "turn": turn, "text": text }),
        ),
        RunEvent::Continued {
            plugin, message, ..
        } => (
            "continued",
            json!({ "kind": "continued", "turn": turn,
                    "plugin": plugin.as_ref(), "message": message }),
        ),
        RunEvent::ContextRewritten {
            plugin,
            tokens_before,
            tokens_after,
            trigger,
            ..
        } => (
            "context_rewritten",
            json!({
                "kind": "context_rewritten",
                "turn": turn,
                "plugin": plugin.as_ref(),
                "tokens_before": tokens_before,
                "tokens_after": tokens_after,
                "trigger": trigger,
            }),
        ),
        RunEvent::PluginCharged { plugin, usage, .. } => (
            "plugin_charged",
            json!({
                "kind": "plugin_charged",
                "turn": turn,
                "plugin": plugin.as_ref(),
                "usage": usage_json(usage),
            }),
        ),
        RunEvent::PluginError {
            plugin, message, ..
        } => (
            "plugin_error",
            json!({ "kind": "plugin_error", "turn": turn,
                    "plugin": plugin.as_ref(), "message": message }),
        ),
        _ => return None,
    })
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
        Hook::AgentPolicy(name) => format!("agent_policy.{name}"),
        Hook::Forge(name) => format!("forge.{name}"),
        Hook::Job(name) => format!("jobs.{name}"),
        Hook::ProjectData => "project_data".into(),
        Hook::App => "app".into(),
        Hook::AppPage => "page".into(),
        Hook::AppSetup => "setup".into(),
        Hook::AppModels => "models".into(),
        Hook::ListCommands => "commands.list".into(),
        Hook::Recover => "recover".into(),
        Hook::RunStarted => "run_started".into(),
        Hook::RunLanded => "run_landed".into(),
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
            let efforts = self.0.dispatch.as_ref().map_or_else(
                || heiko_ai::model::efforts(plan.model()),
                |dispatch| dispatch.registry.efforts_for(plan.model()),
            );
            let mut input = json!({
                "input": plan.input,
                "context": plan.context,
                "instructions": plan.instructions,
                "model": plan.model(),
                // The efforts the run's model takes, lowest first.
                "efforts": efforts
                    .into_iter()
                    .map(ReasoningEffort::as_str)
                    .collect::<Vec<_>>(),
                "prefix_tokens": prefix,
            });
            // Left out on auto, so it is `nil` in Luau, not `json.null`.
            if let Some(effort) = plan.reasoning {
                input["effort"] = json!(effort.as_str());
            }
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
            // A plugin that cannot check the run ends it.
            if let Some(why) = answer["fail"].as_str() {
                let name = &active.loaded.declaration.name;
                return Err(PluginError::Message(format!("{name}: {why}")));
            }
            if active.loaded.declaration.name == crate::names::ISSUES
                && let Some(link) = &self.0.issue_link
                && let Some(issue) = answer["assignment"].as_str()
            {
                link.attach(issue)
                    .map_err(|error| PluginError::Message(error.to_owned()))?;
            }
            apply_start(plan, &answer, &mut replaced);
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
    calls: Vec<Value>,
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
            let mut input = json!({
                "id": call.id,
                "name": call.name,
                "args": call.args,
            });
            if let Some(kind) = kind {
                input["kind"] = json!(kind);
            }
            if let Some(parent) = &call.parent {
                input["parent"] = json!(parent);
                input["nested"] = json!(true);
            }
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
            match answer["decision"].as_str() {
                Some("block") => {
                    let reason = answer["reason"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    return Ok(Decision::Block(reason));
                }
                Some("rewrite") => {
                    if answer["args"].is_object() {
                        call.args = answer["args"].clone();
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
        let mut combined: Option<Rewrite> = None;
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
            let current: &[Message] = combined
                .as_ref()
                .map_or(view.transcript, |rewrite| rewrite.messages.as_slice());
            let mut input = json!({
                "trigger": view.trigger,
                "turn": view.turn,
                "tokens": tokens,
                "messages": crate::rewrite::summary(current),
            });
            // Left out when the model's is not known, so it is `nil` in Luau.
            if let Some(window) = view.window {
                input["window"] = json!(window);
            }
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
            if answer["rewrite"].is_null() {
                continue;
            }
            match crate::rewrite::rebuild(
                current,
                &answer["rewrite"],
                name,
                ctx.now(),
            ) {
                Ok(Some(mut rewrite)) => {
                    let next_tokens =
                        tokens_after(tokens, current, &rewrite.messages);
                    let drops = combined
                        .as_ref()
                        .is_some_and(|prev| prev.drops_conversation)
                        || rewrite.drops_conversation;
                    cascaded.push(name.clone());
                    if cascaded.len() > 1
                        && let Some(obj) = rewrite.details.as_object_mut()
                    {
                        obj.insert("cascaded".into(), json!(cascaded));
                    }
                    rewrite.drops_conversation = drops;
                    tokens = next_tokens;
                    combined = Some(rewrite);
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
        if let Some(rewrite) = combined {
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
        // A rewrite of one of its packages is drawn under that package's
        // name, saying what it says it did: the record comes before the
        // run shows the rewrite.
        let by = rewrite.details["plugin"].as_str();
        if let Some(by) = by.filter(|by| {
            inner.active().iter().any(|active| {
                let declaration = &active.loaded.declaration;
                declaration.name == *by && declaration.hooks.rewrite_context
            })
        }) {
            ctx.publish(&Record::Rewrote {
                plugin: by.to_owned(),
                says: rewrite.details["says"].as_str().map(str::to_owned),
                body: rewrite
                    .details
                    .get("body")
                    .filter(|body| !body.is_null())
                    .cloned(),
            })
            .await;
        }
        let input = json!({
            "plugin": rewrite.details["plugin"],
            "before": replaced.len(),
            "after": rewrite.messages.len(),
            "drops_conversation": rewrite.drops_conversation,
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
            let mut input = json!({
                "id": view.call.id,
                "name": view.call.name,
                "args": view.call.args,
                "ok": !view.is_error,
                "text": text,
                "truncated": truncated,
            });
            if let Some(details) =
                output.details.as_ref().and_then(bounded_json)
            {
                input["details"] = details;
            }
            if let Some(structured) =
                output.structured.as_ref().and_then(bounded_json)
            {
                input["structured"] = structured;
            }
            let images: Vec<Value> = output
                .content
                .iter()
                .filter_map(|block| match block {
                    InputBlock::Image(image) => Some(json!({
                        "mime_type": image.mime_type,
                        "bytes": base64_decoded_len(&image.data),
                    })),
                    _ => None,
                })
                .collect();
            if !images.is_empty() {
                input["images"] = Value::Array(images);
            }
            // A call a tool made goes back to that tool, never to the
            // model.
            if let Some(parent) = &view.call.parent {
                input["parent"] = json!(parent);
                input["nested"] = json!(true);
            }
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
            // The plugins after it read the result as it left it.
            if let Some(text) = answer["text"].as_str() {
                replace_text(output, text);
                if answer["flag"] != Value::Bool(false) {
                    ctx.publish(&Record::Flag {
                        plugin: active.loaded.declaration.name.clone(),
                        call_id: view.call.id.clone(),
                        reason: "changed what the model reads of it".into(),
                    })
                    .await;
                }
            }
            if let Some(details) =
                answer.get("details").filter(|value| !value.is_null())
            {
                output.details = Some(details.clone());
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
        let turn = self.turn;
        let input = json!({ "text": text, "turn": turn, "reason": "stop" });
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
            if answer["decision"] == "continue" {
                *self.continued.entry(name.clone()).or_default() += 1;
                let message =
                    answer["message"].as_str().unwrap_or_default().to_owned();
                return Ok(StopDecision::Continue(message));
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
        let mut input = json!({
            "model": view.model,
            "turn": view.turn,
            "messages": view.transcript.len(),
            "replies": view
                .transcript
                .iter()
                .filter(|message| matches!(message, Message::Assistant(_)))
                .count(),
        });
        // Left out at the model's default, so it is `nil` in Luau.
        if let Some(effort) = view.effort {
            input["effort"] = json!(effort);
        }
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
            if answer
                .get("reset_effort")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                return Ok(Some(
                    heiko_agent::plugin::RequestPatch::default_reasoning(),
                ));
            }
            if let Ok(effort) = serde_json::from_value::<ReasoningEffort>(
                answer["effort"].clone(),
            ) {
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
            RunEvent::TextDelta {
                parent: None,
                delta,
                ..
            } => {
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
                    self.calls.push(json!({ "name": name, "ok": !is_error }));
                }
                None
            }
            RunEvent::TurnEnd { turn, usage, .. } => {
                let mut input = json!({
                    "turn": turn, "text": self.text, "calls": self.calls,
                    "cost": usage.cost.total,
                    "tokens": usage.input
                        + usage.output
                        + usage.cache_read
                        + usage.cache_write,
                    "usage": usage_json(usage),
                });
                // The turn's commit, which the run's workspace made as it
                // heard the turn end, before the plugins hear it.
                let commit = inner
                    .commit
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                if let Some(commit) = commit {
                    input["commit"] = json!({
                        "change": commit.change_id,
                        "paths": commit.paths,
                    });
                }
                Some(input)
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
        let turn = self.turn;
        let input = json!({
            "stop": format!("{:?}", run.stop),
            "turns": turn,
            "cost": run.usage.cost.total,
            "usage": usage_json(run.usage),
            "text": run.text,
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
