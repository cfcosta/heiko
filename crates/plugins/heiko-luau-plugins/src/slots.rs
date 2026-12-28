//! The slots a Luau plugin fills (ADR 0045). heiko-luau-plugins fills each
//! once, as heiko starts, with a stand-in that asks the active plugin that
//! fills it on every call: the person's plugins change while heiko runs.
//! Typed slot dispatch goes through shared helpers so missing fillers,
//! undeclared hooks, runtime failures, and invalid JSON replies are handled
//! explicitly and uniformly.

use heiko_ui_plugin::{
    forge::{ForgeId, RepositoryName},
    notify::{Notice, Notify},
    pr_draft::{PrDraft, PrDraftInput, PrDraftOutput},
    title::Title,
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::{interned, registry::Registry, runtime::Hook};

/// Action-scoped collector for `heiko.cmd.interface(action, args)` (ADR 0067).
pub(crate) struct InterfaceSink {
    pub declaration: crate::Declaration,
    pub built_in: bool,
    pub recorded:
        std::sync::Arc<std::sync::Mutex<Option<crate::InterfaceAction>>>,
}

/// What a hook outside any run reaches: `infer` through the person's
/// model, `decide` through the host's decider, `chat_start`/`chat_steer`
/// through `chats`, `answer` through `forms`, and `interface` through
/// `InterfaceSink`, gated strictly by `declaration.uses.*` (ADR 0067).
pub(crate) struct ModelReach {
    plugin_name: String,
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
    /// The hook's own workspace and its first repository: where a chat
    /// starts, and the agent a call is about, when it names none.
    place: crate::place::Place,
    /// What says which repositories another workspace has.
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
            plugin_name: declaration.name.clone(),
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
        if let Some(reply) = crate::runtime::dispatch_host_command(
            &call,
            self.chats.as_deref(),
            self.agents.as_deref(),
            &self.place,
        )
        .await
        {
            return reply;
        }
        match call.name.as_str() {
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
                Ok(heiko_luau::ToolReply::success(serde_json::Value::Null))
            }
            "interface" => {
                let Some(sink) = &self.interface else {
                    return Err(
                        "`heiko.cmd.interface` can only be called from an action"
                            .into(),
                    );
                };
                let action = call.args["action"].as_str().unwrap_or_default();
                let effect = crate::InterfaceAction::parse(
                    &sink.declaration,
                    sink.built_in,
                    action,
                    &call.args["args"],
                )?;
                *sink.recorded.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(effect);
                Ok(heiko_luau::ToolReply::success(serde_json::Value::Null))
            }
            "infer" | "infer_turn" => {
                Ok(crate::infer::execute(self, &call.name, call.args).await)
            }
            other => Err(format!("`{other}` cannot be called outside a run")),
        }
    }

    fn decide(&self) -> Option<std::sync::Arc<dyn heiko_decide::Decider>> {
        self.decide.clone()
    }
}

fn apply_model_policy(
    policy: heiko_ui_plugin::model::PluginModelPolicy,
) -> Result<Option<String>, crate::infer::Refused> {
    match policy {
        heiko_ui_plugin::model::PluginModelPolicy::Off => {
            Err("model requests are turned off for this plugin".into())
        }
        heiko_ui_plugin::model::PluginModelPolicy::Model(id) => Ok(Some(id)),
        heiko_ui_plugin::model::PluginModelPolicy::Auto => Ok(None),
    }
}

#[async_trait::async_trait]
impl crate::infer::InferBackend for ModelReach {
    fn resolve_model(
        &self,
        requested: Option<&str>,
    ) -> Result<String, crate::infer::Refused> {
        if let Some(reg) = &self.listed
            && let Some(id) =
                apply_model_policy(reg.policy_of(&self.plugin_name))?
        {
            return Ok(id);
        }
        let model = self
            .model
            .as_ref()
            .ok_or("there is no model to ask: the person is signed out")?;
        if let Some(id) = apply_model_policy(model.policy())? {
            return Ok(id);
        }
        let named = requested.or(self.named.as_deref());
        let offered = model.models();
        model_named_in(named, self.fallback.as_deref(), &offered)
            .ok_or_else(|| "name the model `infer` asks in `uses.model`".into())
    }

    async fn ask(
        &self,
        settings: heiko_ai::responses::request::Settings,
        input: &[heiko_ai::message::Message],
    ) -> Result<heiko_ai::message::AssistantMessage, crate::infer::Refused>
    {
        let model = self
            .model
            .as_ref()
            .ok_or("there is no model to ask: the person is signed out")?;
        let mut ask_settings = heiko_ui_plugin::AskSettings::new(
            settings.model,
            settings.reasoning,
        );
        if let Some(instructions) = settings.instructions {
            ask_settings = ask_settings.instructions(instructions);
        }
        if let Some(format) = settings.text_format {
            ask_settings = ask_settings.text_format(format);
        }
        model
            .ask(
                &ask_settings,
                input,
                &settings.tools,
                &CancellationToken::new(),
            )
            .await
            .map_err(|error| error.to_string().into())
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

fn hook_label(hook: &Hook) -> std::borrow::Cow<'_, str> {
    match hook {
        Hook::PrDraft => std::borrow::Cow::Borrowed("pr_draft"),
        Hook::Title => std::borrow::Cow::Borrowed("title"),
        Hook::Notify => std::borrow::Cow::Borrowed("notify"),
        Hook::Forge(name) => std::borrow::Cow::Borrowed(name.as_str()),
        other => std::borrow::Cow::Owned(other.path().join(".")),
    }
}

/// Resolves the active plugin filling `slot`, failing explicitly when none does.
fn required_filler(
    registry: &Registry,
    slot: &str,
) -> anyhow::Result<crate::agent::Active> {
    registry
        .filler_now(slot)
        .ok_or_else(|| anyhow::anyhow!("no active plugin fills {slot}"))
}

/// Decodes a slot hook's JSON reply into `T`, surfacing invalid shapes with
/// the plugin and hook name.
fn decode_slot_reply<T: serde::de::DeserializeOwned>(
    plugin: &str,
    hook: &Hook,
    value: serde_json::Value,
) -> anyhow::Result<T> {
    serde_json::from_value(value).map_err(|error| {
        anyhow::anyhow!(
            "{plugin}'s `{}` returned an invalid reply: {error}",
            hook_label(hook)
        )
    })
}

/// Invokes `hook` on `active` outside a session with `reach`, checking hook
/// declaration and surfacing runtime errors uniformly.
async fn call_slot_raw(
    registry: &Registry,
    active: &crate::agent::Active,
    hook: &Hook,
    input: serde_json::Value,
    reach: std::sync::Arc<dyn crate::runtime::Reach>,
) -> anyhow::Result<serde_json::Value> {
    let plugin = active.loaded.declaration.name.as_str();
    let label = hook_label(hook);
    anyhow::ensure!(
        hook.declared_in(&active.loaded.declaration),
        "{plugin} has no `{label}` hook"
    );
    let context = registry.context(active, crate::place::Site::App).await;
    let outcome = active
        .loaded
        .call(hook, input, &context, reach, CancellationToken::new())
        .await;
    if let Some(error) = outcome.error {
        anyhow::bail!("{plugin}'s {label}: {error}");
    }
    Ok(outcome.value)
}

/// Invokes `hook` on `active` using the registry's default reach (with optional
/// `fallback_model`) and decodes its JSON reply into `T`.
async fn call_slot<T: serde::de::DeserializeOwned>(
    registry: &Registry,
    active: &crate::agent::Active,
    hook: &Hook,
    input: serde_json::Value,
    fallback_model: Option<&str>,
) -> anyhow::Result<T> {
    let reach = registry.reach(active, None, None, fallback_model);
    let value = call_slot_raw(registry, active, hook, input, reach).await?;
    decode_slot_reply(&active.loaded.declaration.name, hook, value)
}

fn normalize_title(raw: Option<String>) -> Option<String> {
    let trimmed = raw?.trim().to_owned();
    if trimmed.is_empty() {
        return None;
    }
    Some(
        trimmed
            .chars()
            .take(heiko_ui_plugin::title::MAX_CHARS)
            .collect(),
    )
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
            let active = required_filler(
                &self.0,
                heiko_ui_plugin::pr_draft::PR_DRAFT.name(),
            )?;
            let body = serde_json::to_value(&input)?;
            call_slot(&self.0, &active, &Hook::PrDraft, body, None).await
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
            let Some(active) = self.0.title_filler()? else {
                return Ok(None);
            };
            let raw: Option<String> = call_slot(
                &self.0,
                &active,
                &Hook::Title,
                json!({ "task": task, "model": run_model }),
                Some(run_model),
            )
            .await?;
            Ok(normalize_title(raw))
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
            let Some(active) =
                registry.filler_now(heiko_ui_plugin::notify::NOTIFY.name())
            else {
                return;
            };
            let reach = std::sync::Arc::new(crate::desktop::DesktopReach::new(
                registry.reach(&active, None, None, None),
                opened,
            ));
            if let Err(error) = call_slot_raw(
                &registry,
                &active,
                &Hook::Notify,
                json!({ "title": notice.title, "body": notice.body }),
                reach,
            )
            .await
            {
                eprintln!("heiko-luau-plugins: {error}");
            }
        });
    }
}

/// `heiko.forge` from the active plugin that fills it. What the forge is
/// (its name, its clones' directory, the host repositories clone from)
/// and the remote's token come from its `forge` table and its own secret
/// store, which the plugin never reads; what it asks the forge goes to
/// its hooks, which reach it over HTTP.
pub struct LuauForge(pub Registry);

impl LuauForge {
    fn filling(
        &self,
    ) -> anyhow::Result<(crate::agent::Active, crate::ForgeFill)> {
        let active =
            required_filler(&self.0, heiko_ui_plugin::forge::FORGE.name())?;
        let fill = active
            .loaded
            .declaration
            .forge
            .clone()
            .ok_or_else(|| anyhow::anyhow!("its `forge` table is gone"))?;
        Ok((active, fill))
    }

    fn active(&self) -> Option<(crate::agent::Active, crate::ForgeFill)> {
        self.filling().ok()
    }

    /// The sign-in's token: the forge's `token` secret, when it is set.
    async fn token(
        &self,
        active: &crate::agent::Active,
        fill: &crate::ForgeFill,
    ) -> Option<String> {
        let path = self.0.secrets_of(&active.loaded.declaration.name)?;
        let secrets = heiko_net::secrets::SecretStore::new(path)
            .read()
            .await
            .ok()?;
        secrets
            .get(fill.token.as_str())
            .filter(|token| !token.is_empty())
            .cloned()
    }

    async fn ask_active<T: serde::de::DeserializeOwned>(
        &self,
        active: &crate::agent::Active,
        name: &str,
        input: serde_json::Value,
    ) -> anyhow::Result<T> {
        call_slot(&self.0, active, &Hook::Forge(name.to_owned()), input, None)
            .await
    }

    /// Decode once at the plugin boundary, before a reply changes host state.
    async fn ask<T: serde::de::DeserializeOwned>(
        &self,
        name: &str,
        input: serde_json::Value,
    ) -> anyhow::Result<T> {
        let (active, _) = self.filling()?;
        self.ask_active(&active, name, input).await
    }
}

impl heiko_ui_plugin::forge::Forge for LuauForge {
    fn name(&self) -> &str {
        self.active()
            .map_or("A Luau forge", |(_, fill)| interned(&fill.name))
    }

    fn id(&self) -> anyhow::Result<ForgeId> {
        self.active()
            .map(|(_, fill)| fill.id)
            .ok_or_else(|| anyhow::anyhow!("No forge is active"))
    }

    fn clone_url(&self, full_name: &RepositoryName) -> String {
        let host = self.active().map(|(_, fill)| fill.host).unwrap_or_default();
        format!("https://{host}/{full_name}.git")
    }

    fn repository_of(&self, url: &str) -> Option<RepositoryName> {
        let (_, fill) = self.active()?;
        repository_of(&fill.host, url)
    }

    fn signed_in(
        &self,
    ) -> heiko_ui_plugin::registry::HostFuture<'_, Option<String>> {
        Box::pin(async move {
            let (active, fill) = self.filling().ok()?;
            self.token(&active, &fill).await?;
            if !fill.hooks.iter().any(|hook| hook == "account") {
                return Some(fill.name);
            }
            self.ask_active(&active, "account", json!({})).await.ok()
        })
    }

    fn remote<'a>(
        &'a self,
        full_name: &'a RepositoryName,
    ) -> heiko_ui_plugin::registry::HostFuture<
        'a,
        anyhow::Result<heiko_ui_plugin::vcs::Remote>,
    > {
        Box::pin(async move {
            let (active, fill) = self.filling()?;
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
                Ok(why) => why,
                Err(_) => format!(
                    "{} refused the push to {full_name}: the sign-in may not write to it",
                    self.name()
                ),
            }
        })
    }

    fn can_push<'a>(
        &'a self,
        full_name: &'a RepositoryName,
    ) -> heiko_ui_plugin::registry::HostFuture<'a, anyhow::Result<bool>> {
        Box::pin(async move {
            self.ask("can_push", json!({"repo":full_name})).await
        })
    }

    fn repos(
        &self,
    ) -> heiko_ui_plugin::registry::HostFuture<
        '_,
        anyhow::Result<Vec<heiko_ui_plugin::forge::ForgeRepo>>,
    > {
        Box::pin(async move { self.ask("repos", json!({})).await })
    }

    fn find_pull<'a>(
        &'a self,
        pull: &'a heiko_ui_plugin::forge::OpenPull,
    ) -> heiko_ui_plugin::registry::HostFuture<
        'a,
        anyhow::Result<Option<heiko_ui_plugin::forge::Opened>>,
    > {
        Box::pin(async move {
            self.ask("find_pull", json!({
                "repo": pull.repo, "head":pull.head, "base":pull.base, "expected_head":pull.expected_head,
            })).await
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
            self.ask("open_pull", serde_json::to_value(pull)?).await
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
        Box::pin(async move {
            self.ask("pull_status", json!({"repo":full_name, "number":number}))
                .await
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
            let answer: heiko_ui_plugin::forge::MergeReply = self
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
            Ok(answer.sha)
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
            let answer: heiko_ui_plugin::forge::ForgeIssue = self
                .ask(
                    "fetch_issue",
                    json!({ "repo": full_name, "number": number }),
                )
                .await?;
            anyhow::ensure!(
                answer.number == number,
                "Forge returned issue #{} for {full_name}#{number}",
                answer.number
            );
            Ok(answer)
        })
    }
}

/// The repository `url` names on the forge at `host`, as `owner/name`: an
/// HTTPS, HTTP, `git://` or SSH URL, or Git's `git@host:owner/name` form,
/// on `host` (`www.` and `ssh.` too, any case), with or without `.git` and
/// a closing `/`; an owner and a name the forge allows.
pub fn repository_of(host: &str, url: &str) -> Option<RepositoryName> {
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
    path.strip_suffix(".git").unwrap_or(path).parse().ok()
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
            plugin_name: "test".into(),
            model: Some(model.of("test")),
            named: Some("fake".into()),
            fallback: None,
            decide: None,
            chats: None,
            agents: None,
            place: crate::place::Place::App,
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

    #[tokio::test]
    async fn model_reach_honors_off_and_pinned_plugin_model_policy() {
        use heiko_ui_plugin::model::PluginModelPolicy;

        let store = heiko_store_sqlite::memory().await.unwrap();
        let llm = Arc::new(ScriptedModel::new().turn(|t| t.text("ok")));
        let llm_ref = llm.clone();
        let model = heiko_ui_plugin::Model::new(
            move || Some(llm_ref.clone() as Arc<dyn heiko_ai::llm::Llm>),
            store,
        )
        .with_policy(|plugin| match plugin {
            "muted-plugin" => PluginModelPolicy::Off,
            "pinned-plugin" => {
                PluginModelPolicy::Model("custom-pinned-model".into())
            }
            _ => PluginModelPolicy::Auto,
        });

        // 1. Off refuses without ever calling the LLM.
        let muted = ModelReach {
            plugin_name: "muted-plugin".into(),
            model: Some(model.of("muted-plugin")),
            named: Some("fast".into()),
            fallback: None,
            decide: None,
            chats: None,
            agents: None,
            place: crate::place::Place::App,
            listed: None,
            forms: None,
            interface: None,
        };
        let reply = muted
            .call(ToolCall {
                id: "c1".into(),
                name: "infer".into(),
                args: json!({ "task": "title", "context": "hello" }),
            })
            .await
            .unwrap();
        assert_eq!(reply.value["ok"], json!(false), "{reply:?}");
        assert!(
            reply.value["error"]
                .as_str()
                .unwrap_or_default()
                .contains("turned off"),
            "{reply:?}"
        );
        assert!(llm.requests().is_empty());

        // 2. Pinned model overrides `uses.model` ("fast") and routes to the pinned id.
        let pinned = ModelReach {
            plugin_name: "pinned-plugin".into(),
            model: Some(model.of("pinned-plugin")),
            named: Some("fast".into()),
            fallback: None,
            decide: None,
            chats: None,
            agents: None,
            place: crate::place::Place::App,
            listed: None,
            forms: None,
            interface: None,
        };
        let reply = pinned
            .call(ToolCall {
                id: "c2".into(),
                name: "infer".into(),
                args: json!({ "task": "title", "context": "hello" }),
            })
            .await
            .unwrap();
        assert_eq!(reply.value["ok"], json!(true), "{reply:?}");
        assert_eq!(llm.requests().len(), 1);
        assert_eq!(llm.requests()[0].settings.model, "custom-pinned-model");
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
                speeds: Vec::new(),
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
                speeds: Vec::new(),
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

    fn empty_registry(dir: &std::path::Path) -> Registry {
        Registry::at(
            dir.join("plugins"),
            dir.join("disabled.json"),
            || {},
            crate::registry::Setup::default(),
        )
    }

    fn sample_pr_draft_input() -> PrDraftInput {
        PrDraftInput {
            repo: "me/heiko".into(),
            base: "main".into(),
            run_id: "r1".into(),
            run_title: "Fix slots".into(),
            prompt: "Unify slot dispatch".into(),
            answer: "Done".into(),
            turns: 2,
            changed: 1,
            commits: Vec::new(),
            issue_id: None,
            issue_title: None,
            closes: Vec::new(),
        }
    }

    #[test]
    fn decode_slot_reply_decodes_valid_and_rejects_mismatched_shapes() {
        let draft: PrDraftOutput = decode_slot_reply(
            "heiko-pr-draft",
            &Hook::PrDraft,
            json!({
                "title": "Unify slots",
                "body": "Body",
                "summary": "Summary",
                "tests": null,
                "draft": false,
                "keep_pushing": true,
            }),
        )
        .unwrap();
        assert_eq!(draft.title, "Unify slots");
        assert!(draft.keep_pushing);

        let err = decode_slot_reply::<PrDraftOutput>(
            "heiko-pr-draft",
            &Hook::PrDraft,
            json!({ "title": "missing fields" }),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("heiko-pr-draft"), "{err}");
        assert!(err.contains("`pr_draft`"), "{err}");

        let err = decode_slot_reply::<Option<String>>(
            "titles",
            &Hook::Title,
            json!(42),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("titles"), "{err}");
        assert!(err.contains("`title`"), "{err}");

        let err = decode_slot_reply::<bool>(
            "github",
            &Hook::Forge("can_push".into()),
            json!("yes"),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("github"), "{err}");
        assert!(err.contains("`can_push`"), "{err}");
    }

    #[test]
    fn normalize_title_trims_drops_blank_and_caps_length() {
        assert_eq!(normalize_title(None), None);
        assert_eq!(normalize_title(Some("   \t\n ".into())), None);
        assert_eq!(
            normalize_title(Some("  Fix login  ".into())).as_deref(),
            Some("Fix login")
        );
        let long = "x".repeat(heiko_ui_plugin::title::MAX_CHARS + 20);
        assert_eq!(
            normalize_title(Some(long)).unwrap().chars().count(),
            heiko_ui_plugin::title::MAX_CHARS
        );
    }

    #[tokio::test]
    async fn unfilled_slots_report_explicit_resolution_errors_or_empty() {
        use heiko_ui_plugin::forge::Forge as _;

        let dir = tempfile::tempdir().unwrap();
        let registry = empty_registry(dir.path());

        let pr_err = LuauPrDraft(registry.clone())
            .draft(sample_pr_draft_input())
            .await
            .unwrap_err()
            .to_string();
        assert!(pr_err.contains("heiko.pr-draft"), "{pr_err}");

        let title = LuauTitle(registry.clone())
            .write("fix login", "m")
            .await
            .unwrap();
        assert_eq!(title, None);

        let forge = LuauForge(registry.clone());
        assert_eq!(forge.name(), "A Luau forge");
        assert!(forge.id().is_err());
        assert_eq!(forge.signed_in().await, None);
        let repo_err = forge.repos().await.unwrap_err().to_string();
        assert!(repo_err.contains("heiko.forge"), "{repo_err}");
        assert!(
            forge
                .push_refused("me/heiko")
                .await
                .contains("refused the push to me/heiko")
        );
    }
}
