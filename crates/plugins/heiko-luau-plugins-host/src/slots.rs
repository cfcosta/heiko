//! The slots a Luau plugin fills (ADR 0045). heiko-luau-plugins fills each
//! once, as heiko starts, with a stand-in that asks the active plugin that
//! fills it on every call: the person's plugins change while heiko runs. A
//! slot no active plugin fills answers as an empty filler would, and a
//! hook that fails or runs out of time answers nothing.

use heiko_ui_plugin::{
    agent_policy::{
        AgentPolicy,
        BatchInput,
        DeliveryDecision,
        DeliveryInput,
        FormattedBatch,
        HopCheck,
        PlanInput,
        ScheduleEvalInput,
        ValidatedPlan,
    },
    compaction::Compaction,
    notify::{Notice, Notify},
    pr_draft::{PrDraft, PrDraftInput, PrDraftOutput},
    title::Title,
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::{
    registry::{Registry, WeakRegistry},
    runtime::{Context, Hook},
};

/// What a hook outside any run has as its `ctx`: no run, no state.
pub(crate) fn context(
    registry: &Registry,
    active: &crate::agent::Active,
) -> Context {
    Context {
        run: json!({}),
        project: serde_json::Value::Null,
        now: crate::agent::now(),
        settings: active.settings.clone(),
        state: json!({}),
        secrets: registry.secrets_of(&active.loaded.declaration.name),
        store: None,
        job: None,
    }
}

/// Action-scoped collector for `heiko.cmd.interface(action, args)` (ADR 0067).
pub(crate) struct InterfaceSink {
    pub declaration: crate::Declaration,
    pub built_in: bool,
    pub recorded: std::sync::Arc<std::sync::Mutex<Option<serde_json::Value>>>,
}

/// What a hook outside any run reaches: `infer` through the person's
/// model, `decide` through the host's decider, `chat_start`/`chat_steer`
/// through `chats`, `answer` through `forms`, and `interface` through
/// `InterfaceSink`, gated strictly by `declaration.uses.*` (ADR 0067).
pub(crate) struct ModelReach {
    model: Option<heiko_ui_plugin::PluginModel>,
    /// The model `uses.model` names, if it names one.
    named: Option<String>,
    /// What `infer` asks when neither the call nor `uses.model` names a
    /// model: the run's, for `title`.
    fallback: Option<String>,
    /// The host's decider, when available.
    decide: Option<std::sync::Arc<dyn heiko_decide::Decider>>,
    /// The host's chats, for `chat_start`/`chat_steer`.
    chats: Option<std::sync::Arc<dyn heiko_ui_plugin::Conversations>>,
    /// Autonomous-agent runtime control bridge (`uses.agents`, ADR 0071).
    agents: Option<std::sync::Arc<dyn heiko_ui_plugin::agents::AgentsControl>>,
    /// The hook's own project and its first repository: where a chat
    /// starts, and the agent a call is about, when it names none.
    place: crate::place::Place,
    /// What says which repositories another project has.
    listed: Option<Registry>,
    /// Waiting forms, plugin name, and run id, for `answer`.
    forms: Option<(crate::forms::Forms, String, String)>,
    /// Interface command collector, for action hooks.
    interface: Option<InterfaceSink>,
}

impl ModelReach {
    /// What `active`'s hooks outside a run reach in `registry`: the model
    /// `uses.model` names, else `fallback`, plus `decide` (or the host's)
    /// and `chats` (or the host's).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn full(
        registry: &Registry,
        active: &crate::agent::Active,
        place: crate::place::Place,
        fallback: Option<&str>,
        decide: Option<std::sync::Arc<dyn heiko_decide::Decider>>,
        chats: Option<std::sync::Arc<dyn heiko_ui_plugin::Conversations>>,
        forms: Option<(crate::forms::Forms, String, String)>,
        interface: Option<InterfaceSink>,
    ) -> std::sync::Arc<Self> {
        let declaration = &active.loaded.declaration;
        let chats = chats.or_else(|| registry.chats());
        let agents = registry.agents();
        std::sync::Arc::new(Self {
            model: registry.model_of(&declaration.name),
            named: declaration.uses.model.clone(),
            fallback: fallback.map(str::to_owned),
            decide: decide.or_else(|| registry.decide()),
            chats,
            agents,
            place,
            listed: Some(registry.clone()),
            forms,
            interface,
        })
    }
}

#[async_trait::async_trait]
impl crate::runtime::Reach for ModelReach {
    async fn call(
        &self,
        call: heiko_luau::ToolCall,
    ) -> Result<heiko_luau::ToolReply, String> {
        match call.name.as_str() {
            "chat_start" => {
                return crate::chats::start(
                    self.chats.as_deref(),
                    &self.place,
                    self.listed.as_ref(),
                    &call.args,
                )
                .await
                .map(heiko_luau::ToolReply::success);
            }
            "chat_steer" => {
                return crate::chats::steer(self.chats.as_deref(), &call.args)
                    .await
                    .map(heiko_luau::ToolReply::success);
            }
            name if crate::agents_bridge::handles(name) => {
                return crate::agents_bridge::call(
                    self.agents.as_deref(),
                    self.place.home.as_deref(),
                    name,
                    &call.args,
                )
                .await
                .map(heiko_luau::ToolReply::success);
            }
            "answer" => {
                let Some((forms, plugin, run)) = &self.forms else {
                    return Err(
                        "`heiko.cmd.answer` can only be called from a run's action"
                            .into(),
                    );
                };
                let (call_id, reply) = crate::forms::parse_answer(&call.args)?;
                crate::forms::answer(forms, plugin, run, &call_id, reply)
                    .map_err(|error| format!("{error:#}"))?;
                return Ok(heiko_luau::ToolReply::success(
                    serde_json::Value::Null,
                ));
            }
            "interface" => {
                let Some(sink) = &self.interface else {
                    return Err(
                        "`heiko.cmd.interface` can only be called from an action"
                            .into(),
                    );
                };
                let action = call.args["action"].as_str().unwrap_or_default();
                heiko_luau_plugins::allows_interface_action(
                    &sink.declaration,
                    sink.built_in,
                    action,
                    &call.args["args"],
                )?;
                *sink.recorded.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(call.args);
                return Ok(heiko_luau::ToolReply::success(
                    serde_json::Value::Null,
                ));
            }
            "infer_turn" => {
                let reply = match self.infer_turn(call.args).await {
                    Ok(value) => json!({ "ok": true, "value": value }),
                    Err(crate::infer::Refused { error, reason }) => {
                        let mut reply = json!({ "ok": false, "error": error });
                        if let Some(reason) = reason {
                            reply["reason"] = json!(reason);
                        }
                        reply
                    }
                };
                return Ok(heiko_luau::ToolReply::success(reply));
            }
            "infer" => {}
            other => {
                return Err(format!(
                    "`{other}` cannot be called outside a run"
                ));
            }
        }
        // As `infer` answers in a run: `{ ok, value }`, or `{ ok, error, reason? }`.
        let reply = match self.infer(call.args).await {
            Ok(value) => json!({ "ok": true, "value": value }),
            Err(crate::infer::Refused { error, reason }) => {
                let mut reply = json!({ "ok": false, "error": error });
                if let Some(reason) = reason {
                    reply["reason"] = json!(reason);
                }
                reply
            }
        };
        Ok(heiko_luau::ToolReply::success(reply))
    }

    fn decide(&self) -> Option<std::sync::Arc<dyn heiko_decide::Decider>> {
        self.decide.clone()
    }
}

impl ModelReach {
    /// One round of `infer{ tools }` (ADR 0050, gap L), through the
    /// person's model.
    async fn infer_turn(
        &self,
        args: serde_json::Value,
    ) -> Result<serde_json::Value, crate::infer::Refused> {
        let round = crate::infer::Round::parse(args)?;
        let model = self
            .model
            .as_ref()
            .ok_or("there is no model to ask: the person is signed out")?;
        let named = round.model.as_deref().or(self.named.as_deref());
        let offered = model.models();
        let name = model_named_in(named, self.fallback.as_deref(), &offered)
            .ok_or("name the model `infer` asks in `uses.model`")?;
        let effort = effort_for(&name, round.effort);
        let settings = heiko_ui_plugin::AskSettings::new(name, effort)
            .instructions(round.instructions());
        let answer = model
            .ask(
                &settings,
                &round.messages(0),
                &round.tools,
                &CancellationToken::new(),
            )
            .await
            .map_err(|error| error.to_string())?;
        crate::infer::round_answer(&answer)
    }

    async fn infer(
        &self,
        args: serde_json::Value,
    ) -> Result<serde_json::Value, crate::infer::Refused> {
        use heiko_ai::message::{Message, UserContent, UserMessage};
        let request = heiko_luau::inference::InferRequest::parse(args)?;
        let model = self
            .model
            .as_ref()
            .ok_or("there is no model to ask: the person is signed out")?;
        let named = request.model.as_deref().or(self.named.as_deref());
        let offered = model.models();
        let name = model_named_in(named, self.fallback.as_deref(), &offered)
            .ok_or("name the model `infer` asks in `uses.model`")?;
        let effort = effort_for(&name, request.effort);
        let mut settings = heiko_ui_plugin::AskSettings::new(name, effort);
        if let Some(format) = request.text_format() {
            settings = settings.text_format(format);
        }
        let input = [Message::User(UserMessage {
            content: UserContent::Text(request.input_text()),
            timestamp: 0,
        })];
        let answer = model
            .ask(&settings, &input, &[], &CancellationToken::new())
            .await
            .map_err(|error| error.to_string())?;
        let text = crate::infer::answer_text(&answer)?;
        Ok(request.decode_answer(&text)?)
    }
}

/// Resolves `named` (a model id, semantic tier `"fast"`/`"balanced"`/`"deep"`,
/// or family name `"luna"`) against live provider-offered `offered` models
/// first, falling back to [`model_named`] when `offered` is empty.
pub(crate) fn model_named_in(
    named: Option<&str>,
    fallback: Option<&str>,
    offered: &[heiko_ui_plugin::provider::ModelOption],
) -> Option<String> {
    use heiko_ai::model::family_version;
    use heiko_ui_plugin::provider::ModelTier;

    if offered.is_empty() {
        return model_named(named, fallback);
    }
    let Some(named) = named else {
        return fallback.map(str::to_owned);
    };
    if let Some(exact) = offered.iter().find(|option| option.id == named) {
        return Some(exact.id.clone());
    }
    if let Some(tier) = ModelTier::parse(named)
        && let Some(by_tier) =
            offered.iter().find(|option| option.tier == Some(tier))
    {
        return Some(by_tier.id.clone());
    }
    let tier_alias = match named {
        "luna" => Some(ModelTier::Fast),
        "sol" => Some(ModelTier::Balanced),
        "astra" => Some(ModelTier::Deep),
        _ => None,
    };
    if let Some(by_family) = offered.iter().find(|option| {
        family_version(&option.id).is_some_and(|(family, _)| family == named)
            || (tier_alias.is_some() && option.tier == tier_alias)
    }) {
        return Some(by_family.id.clone());
    }
    model_named(Some(named), fallback)
}

/// The model `uses.model` names: a model by its id; a semantic tier
/// (`"fast"`, `"balanced"`, `"deep"`) or family by its name (`"luna"`),
/// the plan's newest of it, else `fallback`; any other name as written.
/// With no name, `fallback`.
pub(crate) fn model_named(
    named: Option<&str>,
    fallback: Option<&str>,
) -> Option<String> {
    use heiko_ai::model::{family_version, find, models, plan_models};
    use heiko_ui_plugin::provider::ModelTier;
    let Some(named) = named else {
        return fallback.map(str::to_owned);
    };
    if find(named).is_some() {
        return Some(named.to_owned());
    }
    let resolved_family = match ModelTier::parse(named) {
        Some(ModelTier::Fast) => "luna",
        Some(ModelTier::Balanced) => "sol",
        Some(ModelTier::Deep) => "astra",
        None => named,
    };
    let of_family = |id: &str| {
        family_version(id).is_some_and(|(family, _)| family == resolved_family)
    };
    if let Some(newest) =
        plan_models().into_iter().find(|model| of_family(&model.id))
    {
        return Some(newest.id.clone());
    }
    if models().iter().any(|model| of_family(&model.id)) {
        return fallback.map(str::to_owned);
    }
    Some(named.to_owned())
}

/// `effort`, when `model` takes it: a model the table knows to take
/// none of it is asked with its own.
pub(crate) fn effort_for(
    model: &str,
    effort: Option<heiko_ai::responses::request::ReasoningEffort>,
) -> Option<heiko_ai::responses::request::ReasoningEffort> {
    let effort = effort?;
    match heiko_ai::model::find(model) {
        Some(known) if !known.efforts.contains(&effort) => None,
        _ => Some(effort),
    }
}

enum PolicySource {
    Registry(WeakRegistry),
    Static(Box<crate::runtime::Loaded>),
}

/// `heiko.agent-policy` backed either by the active registry plugin (holding a
/// [`WeakRegistry`] so sibling host halves cannot form a reference cycle past
/// host drop) or directly by a loaded package (for unit tests without a full
/// `Registry`). Fails closed if no active plugin fills the slot or a hook
/// errors, so daily token caps and hop guards are never bypassed silently.
pub struct LuauAgentPolicy(PolicySource);

/// Alias for [`LuauAgentPolicy`] constructed standalone without a `Registry`.
pub type StaticAgentPolicy = LuauAgentPolicy;

impl LuauAgentPolicy {
    pub(crate) fn from_registry(registry: WeakRegistry) -> Self {
        Self(PolicySource::Registry(registry))
    }

    /// Loads the shipped `plugins/heiko-agents-policy` package directly.
    pub async fn built_in() -> Result<Self, String> {
        let files =
            crate::built_in::files(heiko_luau_plugins::names::AGENTS_POLICY)?;
        let loaded = crate::runtime::load(
            heiko_luau_plugins::names::AGENTS_POLICY,
            files,
        )
        .await?;
        Ok(Self(PolicySource::Static(Box::new(loaded))))
    }

    async fn call_op(
        &self,
        op: &str,
        input: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let outcome = match &self.0 {
            PolicySource::Registry(weak) => {
                let registry = weak
                    .upgrade()
                    .ok_or_else(|| "heiko is closing".to_owned())?;
                let active = registry
                    .filler_now(
                        heiko_ui_plugin::agent_policy::AGENT_POLICY.name(),
                    )
                    .ok_or_else(|| {
                        "no active plugin fills heiko.agent-policy".to_owned()
                    })?;
                let cx = context(&registry, &active);
                active
                    .loaded
                    .call(
                        &Hook::AgentPolicy(op.to_owned()),
                        input,
                        &cx,
                        std::sync::Arc::new(crate::runtime::NoReach),
                        CancellationToken::new(),
                    )
                    .await
            }
            PolicySource::Static(loaded) => {
                let cx = Context {
                    run: json!({}),
                    project: serde_json::Value::Null,
                    now: crate::agent::now(),
                    settings: json!({}),
                    state: json!({}),
                    secrets: None,
                    store: None,
                    job: None,
                };
                loaded
                    .call(
                        &Hook::AgentPolicy(op.to_owned()),
                        input,
                        &cx,
                        std::sync::Arc::new(crate::runtime::NoReach),
                        CancellationToken::new(),
                    )
                    .await
            }
        };
        if let Some(error) = outcome.error {
            return Err(error);
        }
        if let Some(err) = outcome.value.get("error").and_then(|v| v.as_str()) {
            return Err(err.to_owned());
        }
        Ok(outcome.value)
    }
}

impl AgentPolicy for LuauAgentPolicy {
    fn next_due<'a>(
        &'a self,
        input: ScheduleEvalInput,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Result<i64, String>> {
        Box::pin(async move {
            let body =
                serde_json::to_value(&input).map_err(|e| e.to_string())?;
            let value = self.call_op("next_due", body).await?;
            value.get("next").and_then(|v| v.as_i64()).ok_or_else(|| {
                "agent_policy.next_due returned no `next`".into()
            })
        })
    }

    fn validate_plan<'a>(
        &'a self,
        input: PlanInput,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Result<ValidatedPlan, String>>
    {
        Box::pin(async move {
            let body =
                serde_json::to_value(&input).map_err(|e| e.to_string())?;
            let value = self.call_op("validate_plan", body).await?;
            serde_json::from_value(value).map_err(|e| {
                format!("agent_policy.validate_plan returned invalid plan: {e}")
            })
        })
    }

    fn decide_delivery<'a>(
        &'a self,
        input: DeliveryInput,
    ) -> heiko_ui_plugin::registry::HostFuture<
        'a,
        Result<DeliveryDecision, String>,
    > {
        Box::pin(async move {
            let body =
                serde_json::to_value(&input).map_err(|e| e.to_string())?;
            let value = self.call_op("decide_delivery", body).await?;
            serde_json::from_value(value).map_err(|e| {
                format!(
                    "agent_policy.decide_delivery returned invalid decision: {e}"
                )
            })
        })
    }

    fn format_batch<'a>(
        &'a self,
        input: BatchInput,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Result<FormattedBatch, String>>
    {
        Box::pin(async move {
            let body =
                serde_json::to_value(&input).map_err(|e| e.to_string())?;
            let value = self.call_op("format_batch", body).await?;
            serde_json::from_value(value).map_err(|e| {
                format!("agent_policy.format_batch returned invalid batch: {e}")
            })
        })
    }

    fn hops_of<'a>(
        &'a self,
        input: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, Result<HopCheck, String>>
    {
        Box::pin(async move {
            let value =
                self.call_op("hops_of", json!({ "input": input })).await?;
            serde_json::from_value(value).map_err(|e| {
                format!("agent_policy.hops_of returned invalid hop check: {e}")
            })
        })
    }
}

/// `heiko.pr-draft` from the active plugin that fills it (ADR 0070): fails
/// closed if no active plugin fills the slot.
pub struct LuauPrDraft(pub Registry);

impl PrDraft for LuauPrDraft {
    fn draft<'a>(
        &'a self,
        input: PrDraftInput,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, anyhow::Result<PrDraftOutput>>
    {
        Box::pin(async move {
            let active = self
                .0
                .filler(heiko_ui_plugin::pr_draft::PR_DRAFT.name())
                .await
                .ok_or_else(|| {
                    anyhow::anyhow!("no active plugin fills heiko.pr-draft")
                })?;
            let mut cx = context(&self.0, &active);
            cx.store = self.0.store_of(&active.loaded.declaration, None).await;
            let body = serde_json::to_value(&input)?;
            let outcome = active
                .loaded
                .call(
                    &Hook::PrDraft,
                    body,
                    &cx,
                    self.0.reach(&active, None, None, None),
                    CancellationToken::new(),
                )
                .await;
            if let Some(error) = outcome.error {
                anyhow::bail!(
                    "{}'s pr_draft: {error}",
                    active.loaded.declaration.name
                );
            }
            serde_json::from_value(outcome.value).map_err(|error| {
                anyhow::anyhow!(
                    "{}'s pr_draft returned an invalid draft: {error}",
                    active.loaded.declaration.name
                )
            })
        })
    }
}

/// `heiko.title` from the active plugin that fills it.
pub struct LuauTitle(pub Registry);

impl Title for LuauTitle {
    fn write<'a>(
        &'a self,
        task: &'a str,
        run_model: &'a str,
    ) -> heiko_ui_plugin::title::Written<'a> {
        Box::pin(async move {
            let Some(active) =
                self.0.filler(heiko_ui_plugin::title::TITLE.name()).await
            else {
                return Ok(None);
            };
            let mut cx = context(&self.0, &active);
            cx.store = self.0.store_of(&active.loaded.declaration, None).await;
            let outcome = active
                .loaded
                .call(
                    &Hook::Title,
                    json!({ "task": task, "model": run_model }),
                    &cx,
                    self.0.reach(&active, None, None, Some(run_model)),
                    CancellationToken::new(),
                )
                .await;
            if let Some(error) = outcome.error {
                anyhow::bail!(
                    "{}'s title: {error}",
                    active.loaded.declaration.name
                );
            }
            Ok(outcome
                .value
                .as_str()
                .map(str::trim)
                .filter(|title| !title.is_empty())
                .map(|title| {
                    title
                        .chars()
                        .take(heiko_ui_plugin::title::MAX_CHARS)
                        .collect()
                }))
        })
    }
}

/// `heiko.notify` from the active plugin that fills it: each notice goes
/// to its `notify`, on the host's runtime, which may show it on the
/// desktop with `ctx.desktop.notice`; clicking that opens its chat.
pub struct LuauNotify(pub Registry);

impl Notify for LuauNotify {
    fn show(&self, notice: Notice, opened: Box<dyn FnOnce() + Send>) {
        let Some(runtime) = self.0.runtime() else {
            return;
        };
        let registry = self.0.clone();
        runtime.spawn(async move {
            let Some(active) = registry
                .filler(heiko_ui_plugin::notify::NOTIFY.name())
                .await
            else {
                return;
            };
            let mut cx = context(&registry, &active);
            cx.store =
                registry.store_of(&active.loaded.declaration, None).await;
            let outcome = active
                .loaded
                .call(
                    &Hook::Notify,
                    json!({ "title": notice.title, "body": notice.body }),
                    &cx,
                    std::sync::Arc::new(crate::desktop::DesktopReach::new(
                        registry.reach(&active, None, None, None),
                        opened,
                    )),
                    CancellationToken::new(),
                )
                .await;
            if let Some(error) = outcome.error {
                eprintln!(
                    "heiko-luau-plugins: {}'s notify: {error}",
                    active.loaded.declaration.name
                );
            }
        });
    }
}

/// `heiko.compaction` from the active plugin that fills it: the Luau
/// plugins' own rewrites, and the plugins it names.
pub struct LuauCompaction(pub Registry);

impl Compaction for LuauCompaction {
    fn rewriters(&self) -> Vec<String> {
        let mut rewriters = vec![heiko_luau_plugins::NAME.to_owned()];
        let filler = self
            .0
            .filler_now(heiko_ui_plugin::compaction::COMPACTION.name());
        if let Some(fill) =
            filler.and_then(|active| active.loaded.declaration.compaction)
        {
            rewriters.extend(fill.rewriters);
        }
        rewriters
    }

    fn idle(&self) -> heiko_ui_plugin::compaction::IdlePolicy {
        self.0
            .filler_now(heiko_ui_plugin::compaction::COMPACTION.name())
            .and_then(|active| active.loaded.declaration.compaction)
            .map(|fill| fill.idle)
            .unwrap_or_default()
    }
}

/// `heiko.sub-agent-policy` from the active plugin that fills it.
pub struct LuauSubAgentPolicy(pub Registry);

impl heiko_ui_plugin::sub_agent_policy::SubAgentPolicy for LuauSubAgentPolicy {
    fn config(&self) -> heiko_ui_plugin::sub_agent_policy::SubAgentConfig {
        self.0
            .filler_now(
                heiko_ui_plugin::sub_agent_policy::SUB_AGENT_POLICY.name(),
            )
            .and_then(|active| active.loaded.declaration.sub_agent_policy)
            .unwrap_or_default()
    }
}

/// `heiko.forge` from the active plugin that fills it. What the forge is
/// (its name, its clones' directory, the host repositories clone from)
/// and the remote's token come from its `forge` table and its own secret
/// store, which the plugin never reads; what it asks the forge goes to
/// its hooks, which reach it over HTTP.
pub struct LuauForge(pub Registry);

/// The forge's words as a `&'static str`, as the slot gives them: each
/// once, for the few forges a person writes.
fn interned(text: &str) -> &'static str {
    static SEEN: std::sync::Mutex<Vec<&'static str>> =
        std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().expect("not poisoned");
    if let Some(known) = seen.iter().find(|known| **known == text) {
        return known;
    }
    let leaked: &'static str = Box::leak(text.to_owned().into_boxed_str());
    seen.push(leaked);
    leaked
}

impl LuauForge {
    fn active(
        &self,
    ) -> Option<(crate::agent::Active, heiko_luau_plugins::ForgeFill)> {
        let active = self.0.filler_now(heiko_ui_plugin::forge::FORGE.name())?;
        let fill = active.loaded.declaration.forge.clone()?;
        Some((active, fill))
    }

    async fn filling(
        &self,
    ) -> anyhow::Result<(crate::agent::Active, heiko_luau_plugins::ForgeFill)>
    {
        let active = self
            .0
            .filler(heiko_ui_plugin::forge::FORGE.name())
            .await
            .ok_or_else(|| {
                anyhow::anyhow!("no Luau plugin fills heiko.forge")
            })?;
        let fill = active
            .loaded
            .declaration
            .forge
            .clone()
            .ok_or_else(|| anyhow::anyhow!("its `forge` table is gone"))?;
        Ok((active, fill))
    }

    /// The sign-in's token: the forge's `token` secret, when it is set.
    async fn token(
        &self,
        active: &crate::agent::Active,
        fill: &heiko_luau_plugins::ForgeFill,
    ) -> Option<String> {
        let path = self.0.secrets_of(&active.loaded.declaration.name)?;
        let secrets = heiko_net::secrets::SecretStore::new(path)
            .read()
            .await
            .ok()?;
        secrets
            .get(&fill.token)
            .filter(|token| !token.is_empty())
            .cloned()
    }

    /// Calls the forge's hook `hook` with `input`; one it lacks is an
    /// error that names it.
    async fn ask(
        &self,
        hook: &str,
        input: serde_json::Value,
    ) -> anyhow::Result<serde_json::Value> {
        let (active, _) = self.filling().await?;
        let hook = Hook::Forge(hook.to_owned());
        anyhow::ensure!(
            hook.declared_in(&active.loaded.declaration),
            "{}'s forge has no `{}`",
            active.loaded.declaration.name,
            match &hook {
                Hook::Forge(name) => name.as_str(),
                _ => "",
            }
        );
        // Its store of the app: where a sign-in keeps who it is (gap H).
        let mut context = context(&self.0, &active);
        context.store = self.0.store_of(&active.loaded.declaration, None).await;
        let outcome = active
            .loaded
            .call(
                &hook,
                input,
                &context,
                self.0.reach(&active, None, None, None),
                CancellationToken::new(),
            )
            .await;
        match outcome.error {
            Some(error) => {
                anyhow::bail!("{}: {error}", active.loaded.declaration.name)
            }
            None => Ok(outcome.value),
        }
    }
}

impl heiko_ui_plugin::forge::Forge for LuauForge {
    fn name(&self) -> &str {
        self.active()
            .map_or("A Luau forge", |(_, fill)| interned(&fill.name))
    }

    fn id(&self) -> &str {
        self.active().map_or("luau", |(_, fill)| interned(&fill.id))
    }

    fn clone_url(&self, full_name: &str) -> String {
        let host = self.active().map(|(_, fill)| fill.host).unwrap_or_default();
        format!("https://{host}/{full_name}.git")
    }

    fn repository_of(&self, url: &str) -> Option<String> {
        let (_, fill) = self.active()?;
        repository_of(&fill.host, url)
    }

    fn signed_in(
        &self,
    ) -> heiko_ui_plugin::registry::HostFuture<'_, Option<String>> {
        Box::pin(async move {
            let (active, fill) = self.filling().await.ok()?;
            self.token(&active, &fill).await?;
            if !fill.hooks.iter().any(|hook| hook == "account") {
                return Some(fill.name.clone());
            }
            self.ask("account", json!({}))
                .await
                .ok()
                .and_then(|account| account.as_str().map(str::to_owned))
        })
    }

    fn remote<'a>(
        &'a self,
        full_name: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<
        'a,
        anyhow::Result<heiko_ui_plugin::vcs::Remote>,
    > {
        Box::pin(async move {
            let (active, fill) = self.filling().await?;
            let token = self.token(&active, &fill).await.ok_or_else(|| {
                anyhow::anyhow!(
                    "Sign in to {}: set its `{}` secret on {}'s settings",
                    fill.name,
                    fill.token,
                    active.loaded.declaration.name
                )
            })?;
            Ok(heiko_ui_plugin::vcs::Remote {
                url: format!("https://{}/{full_name}.git", fill.host),
                token: Some(token),
            })
        })
    }

    fn push_refused<'a>(
        &'a self,
        full_name: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, String> {
        Box::pin(async move {
            match self.ask("refused", json!({ "repo": full_name })).await {
                Ok(serde_json::Value::String(why)) => why,
                _ => format!(
                    "{} refused the push to {full_name}: the sign-in may not write to it",
                    self.name()
                ),
            }
        })
    }

    fn can_push<'a>(
        &'a self,
        full_name: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, anyhow::Result<bool>> {
        Box::pin(async move {
            let answer =
                self.ask("can_push", json!({ "repo": full_name })).await?;
            Ok(answer.as_bool().unwrap_or(false))
        })
    }

    fn repos(
        &self,
    ) -> heiko_ui_plugin::registry::HostFuture<
        '_,
        anyhow::Result<Vec<heiko_ui_plugin::forge::ForgeRepo>>,
    > {
        Box::pin(async move {
            let answer = self.ask("repos", json!({})).await?;
            let repos = answer
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|repo| {
                    let text = |key: &str| {
                        repo[key].as_str().unwrap_or_default().to_owned()
                    };
                    Some(heiko_ui_plugin::forge::ForgeRepo {
                        name: repo["name"].as_str()?.to_owned(),
                        description: text("description"),
                        branch: repo["branch"]
                            .as_str()
                            .unwrap_or("main")
                            .to_owned(),
                        pushed_at: text("pushed_at"),
                        remote: repo["remote"].as_str().map(str::to_owned),
                    })
                })
                .collect();
            Ok(repos)
        })
    }

    fn open_pull(
        &self,
        pull: heiko_ui_plugin::forge::OpenPull,
    ) -> heiko_ui_plugin::registry::HostFuture<
        '_,
        anyhow::Result<heiko_ui_plugin::forge::Opened>,
    > {
        Box::pin(async move {
            let answer = self
                .ask(
                    "open_pull",
                    json!({
                        "repo": pull.repo, "title": pull.title, "body": pull.body,
                        "head": pull.head, "base": pull.base, "draft": pull.draft,
                        "reviewers": pull.reviewers,
                    }),
                )
                .await?;
            let number = answer["number"].as_u64().ok_or_else(|| {
                anyhow::anyhow!("`open_pull` answered no `number`")
            })?;
            Ok(heiko_ui_plugin::forge::Opened {
                number,
                url: answer["url"].as_str().unwrap_or_default().to_owned(),
            })
        })
    }

    fn checks<'a>(
        &'a self,
        full_name: &'a str,
        head: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<
        'a,
        anyhow::Result<heiko_ui_plugin::forge::Checks>,
    > {
        use heiko_ui_plugin::forge::Checks;
        Box::pin(async move {
            let answer = self
                .ask("checks", json!({ "repo": full_name, "head": head }))
                .await?;
            Ok(match answer.as_str() {
                Some("running") => Checks::Running,
                Some("passed") => Checks::Passed,
                Some("failed") => Checks::Failed,
                Some("none") => Checks::None,
                _ => anyhow::bail!(
                    "`checks` answers \"running\", \"passed\", \"failed\" or \"none\""
                ),
            })
        })
    }

    fn pull_status<'a>(
        &'a self,
        full_name: &'a str,
        number: u64,
    ) -> heiko_ui_plugin::registry::HostFuture<
        'a,
        anyhow::Result<heiko_ui_plugin::forge::PullStatus>,
    > {
        use heiko_ui_plugin::forge::{
            Checks,
            PullState,
            PullStatus,
            ReviewDecision,
        };
        Box::pin(async move {
            let answer = self
                .ask(
                    "pull_status",
                    json!({ "repo": full_name, "number": number }),
                )
                .await?;
            let state = match answer["state"].as_str() {
                Some("open") => PullState::Open,
                Some("draft") => PullState::Draft,
                Some("merged") => PullState::Merged,
                Some("closed") => PullState::Closed,
                other => anyhow::bail!(
                    "`pull_status` answered unknown `state`: {other:?}"
                ),
            };
            let review = match answer["review"].as_str().unwrap_or("none") {
                "approved" => ReviewDecision::Approved,
                "changes_requested" => ReviewDecision::ChangesRequested,
                "pending" => ReviewDecision::Pending,
                _ => ReviewDecision::None,
            };
            let checks = match answer["checks"].as_str().unwrap_or("none") {
                "running" => Checks::Running,
                "passed" => Checks::Passed,
                "failed" => Checks::Failed,
                _ => Checks::None,
            };
            Ok(PullStatus {
                state,
                head_sha: answer["head_sha"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                mergeable: answer["mergeable"].as_bool(),
                review,
                checks,
            })
        })
    }

    fn merge_pull<'a>(
        &'a self,
        full_name: &'a str,
        number: u64,
        expected_head_sha: &'a str,
        method: heiko_ui_plugin::forge::MergeMethod,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, anyhow::Result<String>> {
        Box::pin(async move {
            let answer = self
                .ask(
                    "merge_pull",
                    json!({
                        "repo": full_name,
                        "number": number,
                        "sha": expected_head_sha,
                        "method": method.as_str(),
                    }),
                )
                .await?;
            Ok(answer["sha"].as_str().unwrap_or_default().to_owned())
        })
    }

    fn update_pull_body<'a>(
        &'a self,
        full_name: &'a str,
        number: u64,
        body: &'a str,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            let _ = self
                .ask(
                    "update_pull",
                    json!({
                        "repo": full_name,
                        "number": number,
                        "body": body,
                    }),
                )
                .await?;
            Ok(())
        })
    }

    fn fetch_issue<'a>(
        &'a self,
        full_name: &'a str,
        number: u64,
    ) -> heiko_ui_plugin::registry::HostFuture<
        'a,
        anyhow::Result<heiko_ui_plugin::forge::ForgeIssue>,
    > {
        Box::pin(async move {
            let answer = self
                .ask(
                    "fetch_issue",
                    json!({ "repo": full_name, "number": number }),
                )
                .await?;
            let num = answer["number"].as_u64().unwrap_or(number);
            Ok(heiko_ui_plugin::forge::ForgeIssue {
                number: num,
                title: answer["title"].as_str().unwrap_or_default().to_owned(),
                body: answer["body"].as_str().unwrap_or_default().to_owned(),
                state: answer["state"]
                    .as_str()
                    .unwrap_or("open")
                    .to_owned(),
                url: answer["url"].as_str().unwrap_or_default().to_owned(),
            })
        })
    }
}

/// The repository `url` names on the forge at `host`, as `owner/name`: an
/// HTTPS, HTTP, `git://` or SSH URL, or Git's `git@host:owner/name` form,
/// on `host` (`www.` and `ssh.` too, any case), with or without `.git` and
/// a closing `/`; an owner and a name the forge allows.
pub fn repository_of(host: &str, url: &str) -> Option<String> {
    use gix::bstr::{BStr, ByteSlice as _};
    let parsed = gix::url::parse(BStr::new(url.trim())).ok()?;
    use gix::url::Scheme;
    if !matches!(
        parsed.scheme,
        Scheme::Https | Scheme::Http | Scheme::Ssh | Scheme::Git
    ) {
        return None;
    }
    let found = parsed.host()?.to_ascii_lowercase();
    let host = host.to_ascii_lowercase();
    if found != host
        && found != format!("www.{host}")
        && found != format!("ssh.{host}")
    {
        return None;
    }
    let path = parsed.path.to_str().ok()?;
    let path = path.strip_prefix('/').unwrap_or(path);
    let path = path.strip_suffix('/').unwrap_or(path);
    let (owner, name) = path.split_once('/')?;
    let name = name.strip_suffix(".git").unwrap_or(name);
    let owner_ok = !owner.is_empty()
        && owner.len() <= 255
        && owner != "."
        && owner != ".."
        && !owner.starts_with('-')
        && owner
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    let name_ok = !name.is_empty()
        && name != "."
        && name != ".."
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    (owner_ok && name_ok).then(|| format!("{owner}/{name}"))
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use std::sync::Arc;

    use heiko_ai::message::StopReason;
    use heiko_luau::ToolCall;
    use heiko_scripted::ScriptedModel;

    use super::*;
    use crate::runtime::Reach as _;

    #[tokio::test]
    async fn model_reach_infer_rejects_truncated_length_stop_reason() {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let llm = Arc::new(
            ScriptedModel::new()
                .turn(|t| t.text("partial").stop(StopReason::Length)),
        );
        let model = heiko_ui_plugin::Model::new(
            move || Some(llm.clone() as Arc<dyn heiko_ai::llm::Llm>),
            store,
        );
        let reach = ModelReach {
            model: Some(model.of("test")),
            named: Some("fake".into()),
            fallback: None,
            decide: None,
            chats: None,
            agents: None,
            place: Default::default(),
            listed: None,
            forms: None,
            interface: None,
        };
        let reply = reach
            .call(ToolCall {
                id: "c1".into(),
                name: "infer".into(),
                args: json!({ "task": "summarize", "context": "hello" }),
            })
            .await
            .unwrap();
        assert_eq!(reply.value["ok"], json!(false), "{reply:?}");
        assert_eq!(reply.value["reason"], json!("length"), "{reply:?}");
        let err = reply.value["error"].as_str().unwrap_or_default();
        assert!(
            err.contains("output limit") || err.contains("cut off"),
            "expected length-limit refusal, got: {err}"
        );
    }

    #[test]
    fn model_named_in_resolves_tiers_and_aliases_against_non_openai_providers()
    {
        use heiko_ui_plugin::provider::{ModelOption, ModelTier};

        let google = vec![
            ModelOption {
                id: "gemini-2.5-pro".into(),
                name: Some("Gemini 2.5 Pro".into()),
                context: 1_000_000,
                reasoning: true,
                efforts: Vec::new(),
                provider: "heiko-google".into(),
                provider_label: "Google AI".into(),
                tier: Some(ModelTier::Balanced),
            },
            ModelOption {
                id: "gemini-2.5-flash".into(),
                name: Some("Gemini 2.5 Flash".into()),
                context: 1_000_000,
                reasoning: true,
                efforts: Vec::new(),
                provider: "heiko-google".into(),
                provider_label: "Google AI".into(),
                tier: Some(ModelTier::Fast),
            },
        ];

        assert_eq!(
            model_named_in(Some("fast"), Some("gemini-2.5-pro"), &google)
                .as_deref(),
            Some("gemini-2.5-flash")
        );
        assert_eq!(
            model_named_in(Some("luna"), Some("gemini-2.5-pro"), &google)
                .as_deref(),
            Some("gemini-2.5-flash")
        );
        assert_eq!(
            model_named_in(Some("gemini-2.5-pro"), None, &google).as_deref(),
            Some("gemini-2.5-pro")
        );
    }
}
