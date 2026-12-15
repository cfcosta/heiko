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
pub use heiko_ui_plugin::provider::ModelOption;

mod cbor_json_btree {
    use std::collections::BTreeMap;

    use minicbor::{Decoder, Encoder, data::Type};
    use serde_json::Value;

    pub fn encode<C, W: minicbor::encode::Write>(
        map: &BTreeMap<String, Value>,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.map(map.len() as u64)?;
        for (k, v) in map {
            e.str(k)?;
            heiko_ai::cbor_json::encode(v, e, ctx)?;
        }
        Ok(())
    }

    pub fn decode<C>(
        d: &mut Decoder<'_>,
        ctx: &mut C,
    ) -> Result<BTreeMap<String, Value>, minicbor::decode::Error> {
        let mut out = BTreeMap::new();
        match d.map()? {
            Some(n) => {
                for _ in 0..n {
                    let k = d.str()?.to_owned();
                    let v = heiko_ai::cbor_json::decode(d, ctx)?;
                    out.insert(k, v);
                }
            }
            None => {
                while d.datatype()? != Type::Break {
                    let k = d.str()?.to_owned();
                    let v = heiko_ai::cbor_json::decode(d, ctx)?;
                    out.insert(k, v);
                }
                d.skip()?;
            }
        }
        Ok(out)
    }

    pub mod nested {
        use super::*;

        pub fn encode<C, W: minicbor::encode::Write>(
            map: &BTreeMap<String, BTreeMap<String, Value>>,
            e: &mut Encoder<W>,
            ctx: &mut C,
        ) -> Result<(), minicbor::encode::Error<W::Error>> {
            e.map(map.len() as u64)?;
            for (k, v) in map {
                e.str(k)?;
                super::encode(v, e, ctx)?;
            }
            Ok(())
        }

        pub fn decode<C>(
            d: &mut Decoder<'_>,
            ctx: &mut C,
        ) -> Result<
            BTreeMap<String, BTreeMap<String, Value>>,
            minicbor::decode::Error,
        > {
            let mut out = BTreeMap::new();
            match d.map()? {
                Some(n) => {
                    for _ in 0..n {
                        let k = d.str()?.to_owned();
                        let v = super::decode(d, ctx)?;
                        out.insert(k, v);
                    }
                }
                None => {
                    while d.datatype()? != Type::Break {
                        let k = d.str()?.to_owned();
                        let v = super::decode(d, ctx)?;
                        out.insert(k, v);
                    }
                    d.skip()?;
                }
            }
            Ok(out)
        }
    }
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
    #[cbor(n(2), with = "cbor_json_btree")]
    pub plugins: std::collections::BTreeMap<String, serde_json::Value>,
    /// The repositories' own copies, by repository, then plugin: they
    /// win in that repository's runs (ADR 0029).
    #[cbor(n(3), with = "cbor_json_btree::nested")]
    pub project_plugins: std::collections::BTreeMap<
        String,
        std::collections::BTreeMap<String, serde_json::Value>,
    >,
}

impl Default for ModelSettings {
    fn default() -> Self {
        Self {
            defaults: vec![("coder".into(), ModelChoice::default())],
            hidden: Vec::new(),
            plugins: Default::default(),
            project_plugins: Default::default(),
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

    pub fn is_hidden(&self, id: &str) -> bool {
        self.hidden.iter().any(|hidden| hidden == id)
    }

    /// Leaves `id` out of the picker, or shows it again.
    pub fn set_hidden(&mut self, id: &str, hidden: bool) {
        if self.is_hidden(id) != hidden {
            self.toggle_hidden(id);
        }
    }

    pub fn toggle_hidden(&mut self, id: &str) {
        match self.hidden.iter().position(|hidden| hidden == id) {
            Some(at) => {
                self.hidden.remove(at);
            }
            None => self.hidden.push(id.to_owned()),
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

    pub fn supports_speed(&self, model: &str, speed: Speed) -> bool {
        speed.is_standard()
            || self
                .find(model)
                .is_some_and(|option| option.speeds.contains(&speed))
    }

    fn fit_speed(&self, mut choice: ModelChoice) -> ModelChoice {
        if !self.supports_speed(&choice.model, choice.speed) {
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
            .filter(|option| !self.settings.is_hidden(&option.id))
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

    /// Model settings, per-agent defaults among them, come back from
    /// their file as they were saved, and a file from before a field
    /// existed takes that field's default.
    #[hegel::test(test_cases = 200)]
    fn model_settings_round_trip(tc: hegel::TestCase) {
        use hegel::generators::{self as gs, Generator as _};
        let models = Models {
            options: table(),
            ..Models::default()
        };
        let ids: Vec<String> = models
            .options
            .iter()
            .map(|model| model.id.clone())
            .collect();
        let mut settings = ModelSettings::default();
        for id in tc.draw(gs::subsequences(ids.clone())) {
            settings.toggle_hidden(&id);
        }
        if tc.draw(gs::booleans()) {
            settings.plugins.insert(
                "heiko-reasoning".into(),
                serde_json::json!({ "redecide": true }),
            );
        }
        // Defaults are per agent: each agent set reads its own choice;
        // any other reads the default.
        let mut chosen = Vec::new();
        for agent in
            tc.draw(gs::subsequences(vec!["coder", "reviewer", "triage"]))
        {
            let model = tc.draw(gs::sampled_from(ids.clone()));
            let concrete: Vec<Effort> = models
                .efforts(&model)
                .into_iter()
                .filter(|effort| *effort != Effort::Auto)
                .collect();
            let effort = if concrete.is_empty() {
                Effort::Medium
            } else {
                tc.draw(gs::sampled_from(concrete).print_as_debug())
            };
            let choice = ModelChoice::new(model, effort);
            settings.set_default(agent, choice.clone());
            chosen.push((agent, choice));
        }
        let with = Models {
            settings: settings.clone(),
            ..models.clone()
        };
        for (agent, choice) in &chosen {
            assert_eq!(&with.default_for(agent), choice);
        }
        // An agent with none of its own reads the first model offered.
        assert_eq!(with.default_for("nobody").model, ids[0]);
        let text = serde_json::to_string(&settings).unwrap();
        let back: ModelSettings = serde_json::from_str(&text).unwrap();
        assert_eq!(back, settings);
        let mut older: serde_json::Value = serde_json::from_str(&text).unwrap();
        older.as_object_mut().unwrap().remove("plugins");
        let back: ModelSettings = serde_json::from_value(older).unwrap();
        assert!(back.plugins.is_empty());
        assert_eq!(back.hidden, settings.hidden);
        // A file from before any field existed reads as the defaults.
        let old: ModelSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(old, ModelSettings::default());
    }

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
        models.settings.toggle_hidden("pro");
        assert_eq!(ids(&models, ""), ["mid", "cheap"]);
    }

    /// The picker's names are searched; with no model named, a choice
    /// takes the first the provider offers, and an effort its model
    /// does not take goes to auto.
    #[test]
    fn a_choice_fits_what_the_provider_offers() {
        let models = Models {
            options: table(),
            ..Models::default()
        };
        assert_eq!(models.shown("astra").len(), 1, "names are searched");
        let first = models.options[0].id.clone();
        assert_eq!(models.fit(ModelChoice::default()).model, first);
        let odd = ModelChoice::new(first.clone(), Effort::Max);
        let fitted = models.fit(odd.clone());
        assert_eq!(
            fitted.effort == odd.effort,
            models.efforts(&first).contains(&odd.effort)
        );
        assert_eq!(
            Models::default().efforts("unlisted"),
            Effort::offered(&ReasoningEffort::ALL),
            "a model the provider does not list keeps any effort"
        );
    }

    /// A saved default the provider no longer offers falls back to the
    /// first model it does; one it offers stays.
    #[test]
    fn a_default_off_the_plan_falls_back_to_the_first() {
        let mut models = Models {
            options: table(),
            ..Models::default()
        };
        let first = models.options[0].id.clone();
        models
            .settings
            .set_default("coder", ModelChoice::new("gpt-5.5", Effort::Auto));
        assert_eq!(models.default_for("coder").model, first);
        models.settings.set_default(
            "coder",
            ModelChoice::new("gpt-6-luna", Effort::Medium),
        );
        assert_eq!(models.default_for("coder").model, "gpt-6-luna");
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
}
