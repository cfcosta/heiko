//! Choosing models: which ones the picker offers (the ChatGPT account's
//! own), the reasoning effort a run asks for, and the defaults the user
//! set.
//!
//! A run's model and effort hold while it works, so the session can keep
//! sending only what is new. A chat's next message can go to another
//! model: that request sends the whole conversation, and the new model
//! takes it from there.

use heiko_ai::responses::request::ReasoningEffort;
pub use heiko_ai::responses::request::Speed;
use serde::{Deserialize, Serialize};

/// The reasoning effort a run asks for.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    /// The model's default, or what a reasoning plugin picks.
    #[n(0)]
    Auto,
    #[n(1)]
    None,
    #[n(2)]
    Minimal,
    #[n(3)]
    Low,
    #[default]
    #[n(4)]
    Medium,
    #[n(5)]
    High,
    #[n(6)]
    Xhigh,
    #[n(7)]
    Max,
}

impl Effort {
    pub fn label(self) -> &'static str {
        match self.reasoning() {
            Some(effort) => effort.as_str(),
            None => "auto",
        }
    }

    /// The effort to send, or `None` to leave it to the model.
    pub fn reasoning(self) -> Option<ReasoningEffort> {
        match self {
            Self::Auto => None,
            Self::None => Some(ReasoningEffort::None),
            Self::Minimal => Some(ReasoningEffort::Minimal),
            Self::Low => Some(ReasoningEffort::Low),
            Self::Medium => Some(ReasoningEffort::Medium),
            Self::High => Some(ReasoningEffort::High),
            Self::Xhigh => Some(ReasoningEffort::Xhigh),
            Self::Max => Some(ReasoningEffort::Max),
        }
    }

    pub fn of(effort: ReasoningEffort) -> Self {
        match effort {
            ReasoningEffort::None => Self::None,
            ReasoningEffort::Minimal => Self::Minimal,
            ReasoningEffort::Low => Self::Low,
            ReasoningEffort::Medium => Self::Medium,
            ReasoningEffort::High => Self::High,
            ReasoningEffort::Xhigh => Self::Xhigh,
            ReasoningEffort::Max => Self::Max,
        }
    }

    /// What a model that takes `efforts` can run at: auto, then those,
    /// lowest first. Only auto when it takes none.
    pub fn offered(efforts: &[ReasoningEffort]) -> Vec<Self> {
        std::iter::once(Self::Auto)
            .chain(efforts.iter().copied().map(Self::of))
            .collect()
    }

    /// The effort named `label`, as [`Self::label`] spells it.
    pub fn parse(label: &str) -> Option<Self> {
        match label {
            "auto" => Some(Self::Auto),
            _ => ReasoningEffort::parse(label).map(Self::of),
        }
    }
}

/// Backwards-compatible deserializer for [`ModelChoice::effort`]: treats
/// missing, `null`, or legacy `"auto"` values as [`Effort::Medium`].
fn deserialize_effort_compat<'de, D>(
    deserializer: D,
) -> Result<Effort, D::Error>
where
    D: serde::Deserializer<'de>,
{
    match Option::<Effort>::deserialize(deserializer)? {
        None | Some(Effort::Auto) => Ok(Effort::Medium),
        Some(effort) => Ok(effort),
    }
}

/// A model, reasoning effort, and generation speed.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct ModelChoice {
    #[n(0)]
    pub model: String,
    #[n(1)]
    #[serde(default, deserialize_with = "deserialize_effort_compat")]
    pub effort: Effort,
    #[n(2)]
    #[serde(default, skip_serializing_if = "Speed::is_standard")]
    pub speed: Speed,
}

impl ModelChoice {
    pub fn new(model: impl Into<String>, effort: Effort) -> Self {
        Self {
            model: model.into(),
            effort,
            speed: Speed::Standard,
        }
    }

    pub fn with_speed(mut self, speed: Speed) -> Self {
        self.speed = speed;
        self
    }

    /// The same choice, at auto when the model, which takes `efforts`,
    /// does not take its effort: a switch of model, or a saved default,
    /// can leave one the API would reject.
    pub fn fitted(self, efforts: &[ReasoningEffort]) -> Self {
        if Effort::offered(efforts).contains(&self.effort) {
            self
        } else {
            Self {
                effort: Effort::Auto,
                ..self
            }
        }
    }

    /// `gpt-6.1-sol · auto`.
    pub fn label(&self) -> String {
        format!("{} · {}", self.model, self.effort.label())
    }
}

/// No model named, at medium effort: the provider's first model, once
/// [`Models::fit`] reads it.
impl Default for ModelChoice {
    fn default() -> Self {
        Self::new(String::new(), Effort::Medium)
    }
}

/// One model the picker can offer: the provider's (ADR 0045).
pub use heiko_ui_plugin::{
    model::{InferPlugin, PluginModelPolicy},
    provider::ModelOption,
};

/// App-level model used by background tasks and plugins that declare
/// `uses.infer = true` (when not overridden per plugin).
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(tag = "kind", content = "model", rename_all = "snake_case")]
pub enum AppModel {
    /// Let each plugin resolve its own declared tier/family across
    /// in-process LLM providers.
    #[default]
    #[n(0)]
    Auto,
    /// Disable background/plugin `infer` requests unless overridden per plugin.
    #[n(1)]
    Off,
    /// Route background/plugin `infer` requests to this specific in-process
    /// model id.
    #[n(2)]
    Model(#[n(0)] String),
}

/// Per-plugin model override for a plugin that declares `uses.infer = true`.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(tag = "kind", content = "model", rename_all = "snake_case")]
pub enum PluginModelChoice {
    /// Inherit [`ModelSettings::app_model`].
    #[default]
    #[n(0)]
    AppDefault,
    /// Disable `infer` requests for this plugin.
    #[n(1)]
    Off,
    /// Route this plugin's `infer` requests to this specific in-process
    /// model id.
    #[n(2)]
    Model(#[n(0)] String),
}

/// What the user decided about models. Saved by the host.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(default)]
pub struct ModelSettings {
    /// Each agent's model when a run does not pick one, by agent name.
    #[n(0)]
    pub defaults: Vec<(String, ModelChoice)>,
    /// Models the picker leaves out.
    #[n(1)]
    pub hidden: Vec<String>,
    /// Each plugin's settings, as it saves them, by plugin (ADR 0017).
    #[cbor(n(2), with = "heiko_cbor_json::btree")]
    pub plugins: std::collections::BTreeMap<String, serde_json::Value>,
    /// The repositories' own copies, by repository, then plugin: they
    /// win in that repository's runs (ADR 0029).
    #[cbor(n(3), with = "heiko_cbor_json::btree::nested")]
    pub project_plugins: std::collections::BTreeMap<
        String,
        std::collections::BTreeMap<String, serde_json::Value>,
    >,
    /// App-level model for background tasks and plugins that declare
    /// `uses.infer = true`.
    #[n(4)]
    #[serde(default)]
    pub app_model: AppModel,
    /// Per-plugin model overrides, keyed by plugin id. Absent entries
    /// default to [`PluginModelChoice::AppDefault`].
    #[n(5)]
    #[serde(
        default,
        skip_serializing_if = "std::collections::BTreeMap::is_empty"
    )]
    pub plugin_models: std::collections::BTreeMap<String, PluginModelChoice>,
}

impl Default for ModelSettings {
    fn default() -> Self {
        Self {
            defaults: vec![("coder".into(), ModelChoice::default())],
            hidden: Vec::new(),
            plugins: Default::default(),
            project_plugins: Default::default(),
            app_model: AppModel::Auto,
            plugin_models: Default::default(),
        }
    }
}

impl ModelSettings {
    pub fn set_default(&mut self, agent: &str, choice: ModelChoice) {
        match self.defaults.iter_mut().find(|(name, _)| name == agent) {
            Some((_, current)) => *current = choice,
            None => self.defaults.push((agent.to_owned(), choice)),
        }
    }

    pub fn set_app_model(&mut self, choice: AppModel) {
        self.app_model = match choice {
            AppModel::Model(id) if id.trim().is_empty() => AppModel::Auto,
            other => other,
        };
    }

    pub fn set_plugin_model(
        &mut self,
        plugin: &str,
        choice: PluginModelChoice,
    ) {
        match choice {
            PluginModelChoice::AppDefault => {
                self.plugin_models.remove(plugin);
            }
            PluginModelChoice::Model(id) if id.trim().is_empty() => {
                self.plugin_models.remove(plugin);
            }
            other => {
                self.plugin_models.insert(plugin.to_owned(), other);
            }
        }
    }

    /// Effective choice for `plugin`, defaulting to [`Self::app_model`].
    pub fn plugin_model(&self, plugin: &str) -> PluginModelChoice {
        self.plugin_models
            .get(plugin)
            .cloned()
            .unwrap_or(PluginModelChoice::AppDefault)
    }

    /// Resolves `plugin` to the runtime [`PluginModelPolicy`] enforced by
    /// `heiko.infer` / `heiko.infer_all`.
    pub fn resolve_plugin_model(&self, plugin: &str) -> PluginModelPolicy {
        match self.plugin_models.get(plugin) {
            Some(PluginModelChoice::Off) => PluginModelPolicy::Off,
            Some(PluginModelChoice::Model(id)) if !id.trim().is_empty() => {
                PluginModelPolicy::Model(id.clone())
            }
            _ => match &self.app_model {
                AppModel::Auto => PluginModelPolicy::Auto,
                AppModel::Off => PluginModelPolicy::Off,
                AppModel::Model(id) if !id.trim().is_empty() => {
                    PluginModelPolicy::Model(id.clone())
                }
                AppModel::Model(_) => PluginModelPolicy::Auto,
            },
        }
    }

    /// Effective JSON object for settings `namespace` at optional `project`
    /// scope (project overrides merged over global values).
    ///
    /// Namespace `"app"` automatically projects `app_model` and
    /// `plugin_models` alongside any custom `"app"` keys so Luau screens can
    /// read all app settings through one unified API.
    pub fn namespace_value(
        &self,
        namespace: &str,
        project: Option<&str>,
    ) -> serde_json::Value {
        let mut merged = serde_json::Map::new();
        if let Some(serde_json::Value::Object(global)) =
            self.plugins.get(namespace)
        {
            for (key, value) in global {
                merged.insert(key.clone(), value.clone());
            }
        }
        if namespace == "app" {
            if let Ok(value) = serde_json::to_value(&self.app_model) {
                merged.insert("app_model".into(), value);
            }
            if let Ok(value) = serde_json::to_value(&self.plugin_models) {
                merged.insert("plugin_models".into(), value);
            }
        }
        if let Some(project_id) = project.filter(|id| !id.trim().is_empty())
            && let Some(serde_json::Value::Object(scoped)) = self
                .project_plugins
                .get(project_id)
                .and_then(|map| map.get(namespace))
        {
            for (key, value) in scoped {
                merged.insert(key.clone(), value.clone());
            }
        }
        serde_json::Value::Object(merged)
    }

    /// Merges a JSON object `patch` and removes any keys in `unset` for
    /// `namespace` at global (`project = None`) or project scope.
    ///
    /// Returns `true` when any valid change was applied.
    pub fn patch_setting(
        &mut self,
        namespace: &str,
        project: Option<&str>,
        patch: &serde_json::Value,
        unset: &[String],
    ) -> bool {
        let namespace = namespace.trim();
        if namespace.is_empty() {
            return false;
        }
        let project = project.map(str::trim).filter(|id| !id.is_empty());
        let patch_map = match patch {
            serde_json::Value::Object(map) => Some(map),
            serde_json::Value::Null => None,
            _ => return false,
        };
        if patch_map.is_none_or(serde_json::Map::is_empty) && unset.is_empty() {
            return false;
        }

        // Keep typed `"app"` fields in sync when patched at global scope.
        if namespace == "app" && project.is_none() {
            if let Some(map) = patch_map {
                if let Some(raw) = map.get("app_model") {
                    if raw.is_null() {
                        self.set_app_model(AppModel::Auto);
                    } else if let Ok(choice) =
                        serde_json::from_value::<AppModel>(raw.clone())
                    {
                        self.set_app_model(choice);
                    }
                }
                if let Some(raw) = map.get("plugin_models") {
                    if raw.is_null() {
                        self.plugin_models.clear();
                    } else if let Ok(entries) = serde_json::from_value::<
                        std::collections::BTreeMap<String, PluginModelChoice>,
                    >(
                        raw.clone()
                    ) {
                        self.plugin_models.clear();
                        for (plugin, choice) in entries {
                            self.set_plugin_model(&plugin, choice);
                        }
                    }
                }
            }
            for key in unset {
                match key.as_str() {
                    "app_model" => self.set_app_model(AppModel::Auto),
                    "plugin_models" => self.plugin_models.clear(),
                    _ => {}
                }
            }
        }

        let bucket = match project {
            Some(project_id) => self
                .project_plugins
                .entry(project_id.to_owned())
                .or_default(),
            None => &mut self.plugins,
        };
        let entry = bucket.entry(namespace.to_owned()).or_insert_with(|| {
            serde_json::Value::Object(serde_json::Map::new())
        });
        if !entry.is_object() {
            *entry = serde_json::Value::Object(serde_json::Map::new());
        }
        let target = entry.as_object_mut().expect("object guaranteed");
        if let Some(map) = patch_map {
            for (key, value) in map {
                if namespace == "app"
                    && project.is_none()
                    && matches!(key.as_str(), "app_model" | "plugin_models")
                {
                    continue;
                }
                if value.is_null() {
                    target.remove(key);
                } else {
                    target.insert(key.clone(), value.clone());
                }
            }
        }
        for key in unset {
            target.remove(key);
        }
        let empty = target.is_empty();
        if empty {
            bucket.remove(namespace);
        }
        if let Some(project_id) = project
            && self
                .project_plugins
                .get(project_id)
                .is_some_and(std::collections::BTreeMap::is_empty)
        {
            self.project_plugins.remove(project_id);
        }
        true
    }

    /// Snapshot exposed to client Luau as `window.state.settings_store` for
    /// `heiko.settings.get(...)`.
    pub fn settings_snapshot(&self) -> serde_json::Value {
        let mut global = serde_json::Map::new();
        for (namespace, value) in &self.plugins {
            if value.is_object() {
                global.insert(namespace.clone(), value.clone());
            }
        }
        global.insert("app".into(), self.namespace_value("app", None));

        let mut projects = serde_json::Map::new();
        for (project_id, namespaces) in &self.project_plugins {
            let mut project_map = serde_json::Map::new();
            for (namespace, value) in namespaces {
                if value.is_object() {
                    project_map.insert(namespace.clone(), value.clone());
                }
            }
            if !project_map.is_empty() {
                projects.insert(
                    project_id.clone(),
                    serde_json::Value::Object(project_map),
                );
            }
        }
        serde_json::json!({
            "global": global,
            "projects": projects,
        })
    }

    /// Leaves `id` out of the picker, or shows it again.
    pub fn set_hidden(&mut self, id: &str, hidden: bool) {
        if hidden {
            if !self.hidden.iter().any(|existing| existing == id) {
                self.hidden.push(id.to_owned());
            }
        } else {
            self.hidden.retain(|existing| existing != id);
        }
    }
}

/// Status of one registered model provider subscription.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct ProviderAccess {
    /// Plugin id of the provider (e.g. `heiko-chatgpt`, `heiko-google`).
    #[n(0)]
    pub id: String,
    /// Human-readable plan label (e.g. `ChatGPT plan`, `Google AI`).
    #[n(1)]
    pub label: String,
    /// Whether this provider currently has an active sign-in.
    #[n(2)]
    pub signed_in: bool,
    /// Whether this provider exposes an in-process `Llm` (false for external
    /// CLI agents like Claude Code / Antigravity CLI).
    #[n(3)]
    #[serde(default)]
    pub supports_infer: bool,
}

/// How the host reaches models, for the picker's footer: what fills
/// `heiko.provider` says (ADR 0045).
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct AccessInfo {
    /// What runs use: `ChatGPT plan`, `ChatGPT plan + Google AI`, or `signed out`.
    #[n(0)]
    pub label: String,
    /// Runs have at least one model provider to run on.
    #[n(1)]
    pub signed_in: bool,
    /// Per-provider status for multi-subscription setups.
    #[n(2)]
    #[serde(default)]
    pub providers: Vec<ProviderAccess>,
}

/// A provider the person set up that cannot run now
/// ([`heiko_ui_plugin::provider::NotReady`]), as every interface is told
/// it, a phone too: the Models screen lists its models, off, with the
/// reason. They are not among [`Models::options`], so nothing fits a run
/// to one or takes one as a default.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct UnreadyProvider {
    /// Plugin id of the provider.
    #[n(0)]
    pub id: String,
    /// The provider as people read it.
    #[n(1)]
    pub label: String,
    /// Why it cannot run, in the provider's words.
    #[n(2)]
    pub reason: String,
    /// The models it offers once it can.
    #[n(3)]
    pub models: Vec<ModelOption>,
}

/// Everything about models the interface shows.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Models {
    #[n(0)]
    pub options: Vec<ModelOption>,
    #[n(1)]
    pub settings: ModelSettings,
    #[n(2)]
    pub access: AccessInfo,
    /// The agents a default can be set for, with what they do.
    #[n(3)]
    pub agents: Vec<(String, String)>,
    /// Active plugins declaring `uses.infer = true`, for per-plugin model
    /// selectors on the Models and plugin settings pages.
    #[n(4)]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub infer_plugins: Vec<InferPlugin>,
    /// The providers that are set up and cannot run now, with why.
    #[n(5)]
    #[cbor(default)]
    #[serde(default)]
    pub unready: Vec<UnreadyProvider>,
}

/// Safe alert titles shared by the host and clients implementing the Models page.
pub const SELECTION_UNAVAILABLE: &str =
    "The selected model is no longer available";
pub const SAVE_FAILED: &str = "Could not save the model settings";

impl Models {
    pub fn provider_offers_choices(&self, provider: &str) -> bool {
        !self
            .access
            .providers
            .iter()
            .any(|access| access.id == provider && !access.signed_in)
    }

    /// Whether `provider` exposes an in-process `Llm` usable by background
    /// app/plugin `infer` calls.
    pub fn provider_supports_infer(&self, provider: &str) -> bool {
        self.access
            .providers
            .iter()
            .find(|access| access.id == provider)
            .is_none_or(|access| access.signed_in && access.supports_infer)
    }

    /// Offered models usable for app-level and plugin `infer` calls
    /// (in-process LLM providers only, excluding external CLI agents).
    pub fn infer_options(&self) -> Vec<&ModelOption> {
        self.options
            .iter()
            .filter(|option| {
                !option.id.trim().is_empty()
                    && self.provider_supports_infer(&option.provider)
            })
            .collect()
    }

    /// Preferences identify models by ID. An ID shared by multiple entries cannot
    /// identify an exact choice even when the requesting page also knows a provider.
    pub fn admits_default(&self, provider: &str, id: &str) -> bool {
        let mut matches = self.options.iter().filter(|option| option.id == id);
        !id.trim().is_empty()
            && self.provider_offers_choices(provider)
            && matches
                .next()
                .is_some_and(|option| option.provider == provider)
            && matches.next().is_none()
    }

    pub fn find(&self, id: &str) -> Option<&ModelOption> {
        self.options.iter().find(|option| option.id == id)
    }

    fn fit_speed(&self, mut choice: ModelChoice) -> ModelChoice {
        let supported = choice.speed.is_standard()
            || self
                .find(&choice.model)
                .is_some_and(|option| option.speeds.contains(&choice.speed));
        if !supported {
            choice.speed = Speed::Standard;
        }
        choice
    }

    /// Human-readable plan label for `model_id`, falling back to `access.label`.
    pub fn provider_label_for(&self, model_id: &str) -> &str {
        self.find(model_id)
            .map(|option| option.provider_label.as_str())
            .filter(|label| !label.is_empty())
            .unwrap_or(&self.access.label)
    }

    /// Capability tier of `model` from the provider catalog, falling back
    /// to built-in model families (`luna`/`sol`/`astra`) when unlisted.
    pub fn tier(
        &self,
        model: &str,
    ) -> Option<heiko_ui_plugin::provider::ModelTier> {
        if let Some(tier) = self.find(model).and_then(|option| option.tier) {
            return Some(tier);
        }
        match heiko_ai::model::family_version(model) {
            Some(("luna", _)) => {
                Some(heiko_ui_plugin::provider::ModelTier::Fast)
            }
            Some(("sol", _)) => {
                Some(heiko_ui_plugin::provider::ModelTier::Balanced)
            }
            Some(("astra", _)) => {
                Some(heiko_ui_plugin::provider::ModelTier::Deep)
            }
            _ => None,
        }
    }

    /// The efforts `model` takes, as the provider offers it; every one
    /// for a model it does not list, which nothing here can check.
    pub fn efforts_of(&self, model: &str) -> &[ReasoningEffort] {
        self.find(model)
            .map_or(&ReasoningEffort::ALL, |option| option.efforts.as_slice())
    }

    /// What `model` can run at: auto, then the efforts it takes.
    pub fn efforts(&self, model: &str) -> Vec<Effort> {
        Effort::offered(self.efforts_of(model))
    }

    /// `choice` as it can run: no model named takes the coder's default,
    /// and an effort the model does not take goes to auto. A model the
    /// provider does not list keeps its effort. An unadvertised speed falls
    /// back to Standard.
    pub fn fit(&self, choice: ModelChoice) -> ModelChoice {
        let choice = if choice.model.is_empty() {
            ModelChoice {
                effort: choice.effort,
                speed: choice.speed,
                ..self.default_for("coder")
            }
        } else {
            choice
        };
        let efforts = self.efforts_of(&choice.model).to_vec();
        self.fit_speed(choice.fitted(&efforts))
    }

    /// `agent`'s default, or [`ModelChoice::default`]. A saved model the
    /// provider no longer offers falls back to the first it does. The saved
    /// speed is only effective while the model advertises it.
    pub fn default_for(&self, agent: &str) -> ModelChoice {
        let saved = self
            .settings
            .defaults
            .iter()
            .find(|(name, _)| name == agent)
            .map_or_else(ModelChoice::default, |(_, choice)| choice.clone());
        if self.find(&saved.model).is_some() {
            return self.fit_speed(saved);
        }
        match self.options.first() {
            Some(first) => self.fit_speed(
                ModelChoice {
                    model: first.id.clone(),
                    ..saved
                }
                .fitted(&first.efforts),
            ),
            None => self.fit_speed(saved),
        }
    }

    /// The models the picker shows for `filter`, hidden ones left out,
    /// in the plan's order.
    pub fn shown<'a>(&'a self, filter: &str) -> Vec<&'a ModelOption> {
        let filter = filter.trim().to_lowercase();
        self.options
            .iter()
            .filter(|option| {
                !self
                    .settings
                    .hidden
                    .iter()
                    .any(|hidden| hidden == &option.id)
            })
            .filter(|option| {
                filter.is_empty()
                    || option.id.to_lowercase().contains(&filter)
                    || option.label().to_lowercase().contains(&filter)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fitting a choice is a projection onto the choices that can run:
    /// fitting twice is fitting once, a choice that runs already is
    /// left as it is, and what comes out runs at an effort its model
    /// takes. The provider offers some of the plan's models, or models
    /// that take few efforts or none; the coder's saved default may be
    /// one it no longer offers; the choice may name no model, one the
    /// provider does not list, or an effort its model does not take.
    #[hegel::test(test_cases = 500)]
    fn fitting_a_model_choice_is_a_projection(tc: hegel::TestCase) {
        use hegel::generators::{self as gs, Generator as _};
        let efforts = || {
            gs::sampled_from(
                std::iter::once(Effort::Auto)
                    .chain(ReasoningEffort::ALL.into_iter().map(Effort::of))
                    .collect::<Vec<_>>(),
            )
            .print_as_debug()
        };
        let mut options: Vec<ModelOption> =
            tc.draw(gs::subsequences(table()).print_as_debug());
        for n in 0..tc.draw(gs::integers::<usize>().max_value(2)) {
            options.push(ModelOption {
                speeds: Vec::new(),
                efforts: tc.draw(
                    gs::subsequences(ReasoningEffort::ALL.to_vec())
                        .print_as_debug(),
                ),
                ..option(&format!("own-{n}"))
            });
        }
        let mut names: Vec<String> =
            options.iter().map(|option| option.id.clone()).collect();
        names.extend(["".into(), "unlisted".into()]);
        let mut models = Models {
            options,
            ..Models::default()
        };
        if tc.draw(gs::booleans()) {
            let saved = ModelChoice::new(
                tc.draw(gs::sampled_from(names.clone())),
                tc.draw(efforts()),
            );
            models.settings.set_default("coder", saved);
        }
        let choice = ModelChoice::new(
            tc.draw(gs::sampled_from(names)),
            tc.draw(efforts()),
        );

        let fitted = models.fit(choice.clone());
        assert_eq!(models.fit(fitted.clone()), fitted, "fit twice");
        assert!(
            models.efforts(&fitted.model).contains(&fitted.effort),
            "{fitted:?} runs at an effort its model does not take"
        );
        let runs = !choice.model.is_empty()
            && models.efforts(&choice.model).contains(&choice.effort);
        if runs {
            assert_eq!(fitted, choice, "a choice that runs is left alone");
        }
    }

    fn option(id: &str) -> ModelOption {
        ModelOption {
            id: id.into(),
            name: None,
            context: 1_050_000,
            reasoning: true,
            speeds: Vec::new(),
            efforts: vec![ReasoningEffort::Low, ReasoningEffort::High],
            provider: String::new(),
            provider_label: String::new(),
            tier: None,
        }
    }

    /// What a provider offers: the plan's models from heiko-ai's table, as
    /// heiko-chatgpt gives them.
    fn table() -> Vec<ModelOption> {
        heiko_ai::model::plan_models()
            .into_iter()
            .map(|model| ModelOption {
                id: model.id.clone(),
                name: Some(model.name.clone()),
                context: model.context_window,
                reasoning: model.reasoning,
                speeds: Vec::new(),
                efforts: model.efforts.clone(),
                provider: String::new(),
                provider_label: String::new(),
                tier: None,
            })
            .collect()
    }

    /// A context window reads as the design writes it: under a million,
    /// the whole thousands and `k`; from a million, millions to two
    /// places with no trailing zero or point, and `M`, within half a
    /// hundredth of the count. Windows are drawn at the switch, at round
    /// millions and tenths, and anywhere. A choice reads as its model
    /// and effort.
    #[hegel::test(test_cases = 300)]
    fn labels_read_as_the_design_writes_them(tc: hegel::TestCase) {
        use hegel::generators::{self as gs, Generator as _};
        let context: u64 = tc.draw(hegel::one_of!(
            gs::integers::<u64>()
                .min_value(998_000)
                .max_value(1_002_000),
            gs::integers::<u64>()
                .min_value(10)
                .max_value(10_000)
                .map(|tens| tens * 100_000),
            gs::integers::<u64>().max_value(1_000_000),
            gs::integers::<u64>().max_value(10_000_000_000),
        ));
        let label = ModelOption {
            context,
            ..option("m")
        }
        .context_label();
        if context < 1_000_000 {
            assert_eq!(label, format!("{}k", context / 1000));
        } else {
            let number = label.strip_suffix('M').expect("millions");
            let millions: f64 = number.parse().unwrap();
            let off = (millions * 1e6 - context as f64).abs();
            assert!(
                off <= 5_000.0 + 1e-3 * context as f64 / 1e6,
                "{context} as {label}"
            );
            if let Some((_, places)) = number.split_once('.') {
                assert!(
                    (1..=2).contains(&places.len()) && !places.ends_with('0'),
                    "{context} as {label}"
                );
            }
            if context.is_multiple_of(1_000_000) {
                assert_eq!(label, format!("{}M", context / 1_000_000));
            }
        }
        assert_eq!(
            ModelChoice::new("gpt-6.1-sol", Effort::Auto).label(),
            "gpt-6.1-sol · auto"
        );
    }

    // The models of a provider that is set up and cannot run are listed
    // apart from the options: nothing picks one, fits a run to one or
    // keeps one as a default, and a phone is sent them whole.
    #[test]
    fn a_model_of_a_provider_that_cannot_run_is_no_choice() {
        let mut models = Models {
            options: vec![option("pro")],
            unready: vec![UnreadyProvider {
                id: "cli".to_owned(),
                label: "CLI".to_owned(),
                reason: "Configured binary `/bin/gone` was not found"
                    .to_owned(),
                models: vec![ModelOption {
                    provider: "cli".to_owned(),
                    ..option("cli/one")
                }],
            }],
            ..Models::default()
        };
        models
            .settings
            .set_default("coder", ModelChoice::new("cli/one", Effort::Low));
        assert!(!models.admits_default("cli", "cli/one"));
        assert_eq!(models.find("cli/one"), None);
        assert_eq!(models.default_for("coder").model, "pro");
        assert_eq!(models.fit(ModelChoice::default()).model, "pro");
        assert!(models.shown("cli").is_empty());

        let wire = minicbor::to_vec(&models).unwrap();
        let read: Models = minicbor::decode(&wire).unwrap();
        assert_eq!(read, models);
        let catalog = crate::catalog::Catalog {
            models: models.clone(),
            ..Default::default()
        };
        assert_eq!(catalog.for_phones().models, models);
    }

    #[test]
    fn the_picker_hides_and_filters() {
        let mut models = Models {
            options: vec![option("pro"), option("mid"), option("cheap")],
            ..Models::default()
        };
        let ids = |models: &Models, filter: &str| -> Vec<String> {
            models.shown(filter).iter().map(|o| o.id.clone()).collect()
        };
        assert_eq!(ids(&models, ""), ["pro", "mid", "cheap"]);
        assert_eq!(ids(&models, "PR"), ["pro"]);
        models.settings.set_hidden("pro", true);
        assert_eq!(ids(&models, ""), ["mid", "cheap"]);
    }

    #[test]
    fn saved_speed_round_trips_and_is_only_effective_when_advertised() {
        let choice =
            ModelChoice::new("sol", Effort::Low).with_speed(Speed::Ultrafast);
        let mut settings = ModelSettings::default();
        settings.set_default("coder", choice.clone());
        let saved = serde_json::to_string(&settings).unwrap();
        let mut models = Models {
            options: vec![ModelOption {
                speeds: vec![Speed::Ultrafast],
                ..option("sol")
            }],
            settings: serde_json::from_str(&saved).unwrap(),
            ..Models::default()
        };
        assert_eq!(models.default_for("coder"), choice);
        models.options[0].speeds = vec![Speed::Fast];
        assert_eq!(
            models.default_for("coder"),
            choice.clone().with_speed(Speed::Standard)
        );
        assert_eq!(
            models.settings, settings,
            "a catalog refresh doesn't overwrite the preference"
        );
        assert_eq!(models.fit(choice).speed, Speed::Standard);
        let legacy: ModelChoice =
            serde_json::from_str(r#"{"model":"sol","effort":"low"}"#).unwrap();
        assert_eq!(legacy.speed, Speed::Standard);
    }

    #[test]
    fn effort_defaults_to_medium_and_migrates_legacy_auto_or_null() {
        assert_eq!(Effort::default(), Effort::Medium);
        assert_eq!(ModelChoice::default().effort, Effort::Medium);

        let from_auto: ModelChoice =
            serde_json::from_str(r#"{"model":"gpt-5.5","effort":"auto"}"#)
                .unwrap();
        assert_eq!(from_auto, ModelChoice::new("gpt-5.5", Effort::Medium));

        let from_null: ModelChoice =
            serde_json::from_str(r#"{"model":"gpt-5.5","effort":null}"#)
                .unwrap();
        assert_eq!(from_null, ModelChoice::new("gpt-5.5", Effort::Medium));

        let from_missing: ModelChoice =
            serde_json::from_str(r#"{"model":"gpt-5.5"}"#).unwrap();
        assert_eq!(from_missing, ModelChoice::new("gpt-5.5", Effort::Medium));

        let from_high: ModelChoice =
            serde_json::from_str(r#"{"model":"gpt-5.5","effort":"high"}"#)
                .unwrap();
        assert_eq!(from_high, ModelChoice::new("gpt-5.5", Effort::High));

        let legacy_settings: ModelSettings = serde_json::from_str(
            r#"{"defaults":[["coder",{"model":"gpt-5.5","effort":"auto"}]]}"#,
        )
        .unwrap();
        assert_eq!(
            legacy_settings.defaults,
            vec![(
                "coder".to_owned(),
                ModelChoice::new("gpt-5.5", Effort::Medium)
            )]
        );
    }

    #[test]
    fn app_model_and_plugin_model_resolution_and_round_trip() {
        let mut settings = ModelSettings::default();
        assert_eq!(
            settings.resolve_plugin_model("heiko-memory"),
            PluginModelPolicy::Auto
        );

        settings.set_app_model(AppModel::Model("gpt-5.4-mini".into()));
        assert_eq!(
            settings.resolve_plugin_model("heiko-memory"),
            PluginModelPolicy::Model("gpt-5.4-mini".into())
        );

        settings.set_plugin_model("heiko-memory", PluginModelChoice::Off);
        assert_eq!(
            settings.resolve_plugin_model("heiko-memory"),
            PluginModelPolicy::Off
        );
        assert_eq!(
            settings.resolve_plugin_model("heiko-titles"),
            PluginModelPolicy::Model("gpt-5.4-mini".into())
        );

        settings.set_app_model(AppModel::Off);
        settings.set_plugin_model(
            "heiko-titles",
            PluginModelChoice::Model("gemini-2.5-flash".into()),
        );
        assert_eq!(
            settings.resolve_plugin_model("heiko-titles"),
            PluginModelPolicy::Model("gemini-2.5-flash".into())
        );
        assert_eq!(
            settings.resolve_plugin_model("heiko-suggestions"),
            PluginModelPolicy::Off
        );

        // Resetting a plugin back to AppDefault removes the override cleanly.
        settings
            .set_plugin_model("heiko-titles", PluginModelChoice::AppDefault);
        assert_eq!(
            settings.plugin_model("heiko-titles"),
            PluginModelChoice::AppDefault
        );
        assert_eq!(
            settings.resolve_plugin_model("heiko-titles"),
            PluginModelPolicy::Off
        );

        // JSON and CBOR round-trips preserve both app_model and plugin_models.
        let json = serde_json::to_string(&settings).unwrap();
        let from_json: ModelSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(from_json, settings);

        let cbor = minicbor::to_vec(&settings).unwrap();
        let from_cbor: ModelSettings = minicbor::decode(&cbor).unwrap();
        assert_eq!(from_cbor, settings);
    }

    #[test]
    fn infer_options_excludes_external_cli_providers() {
        let mut in_proc = option("gpt-5.4-mini");
        in_proc.provider = "chatgpt".into();
        let mut external = option("agy-pro");
        external.provider = "antigravity".into();
        let models = Models {
            options: vec![in_proc.clone(), external],
            access: AccessInfo {
                label: "ChatGPT + Agy".into(),
                signed_in: true,
                providers: vec![
                    ProviderAccess {
                        id: "chatgpt".into(),
                        label: "ChatGPT".into(),
                        signed_in: true,
                        supports_infer: true,
                    },
                    ProviderAccess {
                        id: "antigravity".into(),
                        label: "Antigravity".into(),
                        signed_in: true,
                        supports_infer: false,
                    },
                ],
            },
            ..Models::default()
        };
        let infer = models.infer_options();
        assert_eq!(infer.len(), 1);
        assert_eq!(infer[0].id, "gpt-5.4-mini");
    }

    #[test]
    fn unified_settings_patch_merge_unset_and_app_sync() {
        let mut settings = ModelSettings::default();

        // Patch a custom global setting and a per-project override.
        assert!(settings.patch_setting(
            "app",
            None,
            &serde_json::json!({
                "compact_density": true,
                "app_model": { "kind": "model", "model": "gpt-5.4-mini" },
            }),
            &[],
        ));
        assert_eq!(settings.app_model, AppModel::Model("gpt-5.4-mini".into()));
        assert_eq!(
            settings.resolve_plugin_model("heiko-titles"),
            PluginModelPolicy::Model("gpt-5.4-mini".into())
        );

        assert!(settings.patch_setting(
            "heiko-memory",
            None,
            &serde_json::json!({ "wake_lines": 96, "after_each_run": true }),
            &[],
        ));
        assert!(settings.patch_setting(
            "heiko-memory",
            Some("proj-a"),
            &serde_json::json!({ "wake_lines": 160 }),
            &[],
        ));
        assert_eq!(
            settings.namespace_value("heiko-memory", None),
            serde_json::json!({ "wake_lines": 96, "after_each_run": true })
        );
        assert_eq!(
            settings.namespace_value("heiko-memory", Some("proj-a")),
            serde_json::json!({ "wake_lines": 160, "after_each_run": true })
        );

        // Unsetting the project override falls back to global and cleans up the empty bucket.
        assert!(settings.patch_setting(
            "heiko-memory",
            Some("proj-a"),
            &serde_json::json!({}),
            &["wake_lines".into()],
        ));
        assert!(!settings.project_plugins.contains_key("proj-a"));
        assert_eq!(
            settings.namespace_value("heiko-memory", Some("proj-a")),
            serde_json::json!({ "wake_lines": 96, "after_each_run": true })
        );

        // Snapshot exposes both global (including synced "app") and projects.
        let snapshot = settings.settings_snapshot();
        assert_eq!(snapshot["global"]["app"]["compact_density"], true);
        assert_eq!(
            snapshot["global"]["app"]["app_model"],
            serde_json::json!({ "kind": "model", "model": "gpt-5.4-mini" })
        );

        // Unsetting app_model resets back to Auto.
        assert!(settings.patch_setting(
            "app",
            None,
            &serde_json::json!({}),
            &["app_model".into()],
        ));
        assert_eq!(settings.app_model, AppModel::Auto);
    }
}
