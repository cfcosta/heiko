//! Choosing models: which ones the picker offers (the ChatGPT account's
//! own), the reasoning effort a run asks for, and the defaults the user
//! set.
//!
//! A run's model and effort hold while it works, so the session can keep
//! sending only what is new. A chat's next message can go to another
//! model: that request sends the whole conversation, and the new model
//! takes it from there.

use heiko_ai::responses::request::ReasoningEffort;
pub use heiko_ui_client::bridge::state::models::{
    InferenceId,
    InferenceOverride,
    InferenceTarget,
};
pub use heiko_ui_plugin::choice::{Effort, ModelChoice, Speed};
/// One model the picker can offer: the provider's (ADR 0045).
pub use heiko_ui_plugin::{model::InferPlugin, provider::ModelOption};
use serde::{Deserialize, Serialize};

/// What the user decided about models. Saved by the host.
#[derive(
    Default,
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
pub struct ModelSettings {
    /// Starting choice for the composer. Named agents own their model settings.
    #[n(0)]
    pub composer: ModelChoice,
    /// Models the picker leaves out.
    #[n(1)]
    pub hidden: Vec<String>,
    /// None lets each plugin use its own declared default.
    #[n(2)]
    pub app_model: Option<InferenceOverride>,
    /// Only explicit overrides are stored. Other plugins follow the app.
    #[n(3)]
    pub plugin_models:
        std::collections::BTreeMap<InferenceId, InferenceOverride>,
}

impl ModelSettings {
    pub fn set_inference(
        &mut self,
        target: &InferenceTarget,
        choice: Option<InferenceOverride>,
    ) {
        match (target, choice) {
            (InferenceTarget::App, choice) => self.app_model = choice,
            (InferenceTarget::Plugin(id), Some(value)) => {
                self.plugin_models.insert(id.clone(), value);
            }
            (InferenceTarget::Plugin(id), None) => {
                self.plugin_models.remove(id);
            }
        }
    }

    /// What this selector edits before inheritance is applied.
    pub fn inference_override(
        &self,
        target: &InferenceTarget,
    ) -> Option<&InferenceOverride> {
        match target {
            InferenceTarget::App => self.app_model.as_ref(),
            InferenceTarget::Plugin(id) => self.plugin_models.get(id),
        }
    }

    pub fn resolve_plugin_model(
        &self,
        plugin: &str,
    ) -> Option<InferenceOverride> {
        self.plugin_models
            .get(plugin)
            .or(self.app_model.as_ref())
            .cloned()
    }

    /// Include pins in a filtered provider's next catalog even after the
    /// composer moves on to a different model.
    pub fn pinned_models(&self) -> impl Iterator<Item = &str> {
        self.app_model
            .iter()
            .chain(self.plugin_models.values())
            .filter_map(|choice| match choice {
                InferenceOverride::Off => None,
                InferenceOverride::Model(id) => Some(id.as_str()),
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
    /// Active plugins declaring `uses.infer = true`, for per-plugin model
    /// selectors on the Models and plugin settings pages.
    #[n(3)]
    pub infer_plugins: Vec<InferPlugin>,
    /// The providers that are set up and cannot run now, with why.
    #[n(4)]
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

    /// Preferences store only the model ID. If two providers advertise it
    /// the preference cannot name a single route, even when one is offline.
    pub fn choices(&self) -> impl Iterator<Item = &ModelOption> {
        use std::collections::BTreeSet;
        let mut seen = BTreeSet::new();
        let ambiguous = self
            .options
            .iter()
            .map(|option| option.id.as_str())
            .filter(|id| !seen.insert(*id))
            .collect::<BTreeSet<_>>();
        self.options.iter().filter(move |option| {
            !option.id.trim().is_empty()
                && !ambiguous.contains(option.id.as_str())
                && self.provider_offers_choices(&option.provider)
        })
    }

    pub fn infer_options(&self) -> impl Iterator<Item = &ModelOption> {
        self.choices()
            .filter(|option| self.provider_supports_infer(&option.provider))
    }

    pub fn admits_default(&self, provider: &str, id: &str) -> bool {
        self.choices()
            .any(|option| option.id == id && option.provider == provider)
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

    /// `choice` as it can run: no model named takes the composer choice,
    /// and an effort the model does not take goes to auto. A model the
    /// provider does not list keeps its effort. An unadvertised speed falls
    /// back to Standard.
    pub fn fit(&self, choice: ModelChoice) -> ModelChoice {
        let choice = if choice.model.is_empty() {
            ModelChoice {
                effort: choice.effort,
                speed: choice.speed,
                ..self.composer_choice()
            }
        } else {
            choice
        };
        let efforts = self.efforts_of(&choice.model).to_vec();
        self.fit_speed(choice.fitted(&efforts))
    }

    /// Fall back to a live option without losing the saved preference.
    pub fn composer_choice(&self) -> ModelChoice {
        let saved = self.settings.composer.clone();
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

    /// Fitting a choice is a workspaceion onto the choices that can run:
    /// fitting twice is fitting once, a choice that runs already is
    /// left as it is, and what comes out runs at an effort its model
    /// takes. The provider offers some of the plan's models, or models
    /// that take few efforts or none; the saved composer preference may be
    /// one it no longer offers; the choice may name no model, one the
    /// provider does not list, or an effort its model does not take.
    #[hegel::test(test_cases = 500)]
    fn fitting_a_model_choice_is_a_projection(tc: hegel::TestCase) {
        use hegel::generators::{self as gs, Generator as _};
        let efforts = || {
            gs::sampled_from(
                std::iter::once(Effort::Auto)
                    .chain(ReasoningEffort::ALL.into_iter().map(Effort::Exact))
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
            models.settings.composer = saved;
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
        models.settings.composer = ModelChoice::new(
            "cli/one",
            Effort::Exact(heiko_ai::responses::request::ReasoningEffort::Low),
        );
        assert!(!models.admits_default("cli", "cli/one"));
        assert_eq!(models.find("cli/one"), None);
        assert_eq!(models.composer_choice().model, "pro");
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
        let choice = ModelChoice::new(
            "sol",
            Effort::Exact(heiko_ai::responses::request::ReasoningEffort::Low),
        )
        .with_speed(Speed::Ultrafast);
        let settings = ModelSettings {
            composer: choice.clone(),
            ..ModelSettings::default()
        };
        let saved = serde_json::to_string(&settings).unwrap();
        let mut models = Models {
            options: vec![ModelOption {
                speeds: vec![Speed::Ultrafast],
                ..option("sol")
            }],
            settings: serde_json::from_str(&saved).unwrap(),
            ..Models::default()
        };
        assert_eq!(models.composer_choice(), choice);
        models.options[0].speeds = vec![Speed::Fast];
        assert_eq!(
            models.composer_choice(),
            choice.clone().with_speed(Speed::Standard)
        );
        assert_eq!(
            models.settings, settings,
            "a catalog refresh doesn't overwrite the preference"
        );
        assert_eq!(models.fit(choice).speed, Speed::Standard);
    }

    #[test]
    fn app_model_and_plugin_model_resolution_and_round_trip() {
        let mut settings = ModelSettings::default();
        let app = InferenceTarget::App;
        let id = |name: &str| InferenceId::try_from(name.to_owned()).unwrap();
        let memory = InferenceTarget::Plugin(id("heiko-memory"));
        let titles = InferenceTarget::Plugin(id("heiko-titles"));
        let pinned = |name: &str| Some(InferenceOverride::Model(id(name)));
        let off = Some(InferenceOverride::Off);

        assert_eq!(settings.resolve_plugin_model("heiko-memory"), None);
        settings.set_inference(&app, pinned("gpt-5.4-mini"));
        settings.set_inference(&memory, off.clone());
        assert_eq!(
            settings.resolve_plugin_model("heiko-memory"),
            Some(InferenceOverride::Off)
        );
        assert_eq!(
            settings.resolve_plugin_model("heiko-titles"),
            pinned("gpt-5.4-mini")
        );

        settings.set_inference(&app, off);
        settings.set_inference(&titles, pinned("gemini-2.5-flash"));
        assert_eq!(
            settings.resolve_plugin_model("heiko-titles"),
            pinned("gemini-2.5-flash")
        );
        assert_eq!(
            settings.resolve_plugin_model("heiko-suggestions"),
            Some(InferenceOverride::Off)
        );

        assert_eq!(
            settings.pinned_models().collect::<Vec<_>>(),
            ["gemini-2.5-flash"]
        );
        settings.set_inference(&titles, None);
        assert!(settings.pinned_models().next().is_none());
        assert_eq!(settings.inference_override(&titles), None);
        assert_eq!(
            settings.resolve_plugin_model("heiko-titles"),
            Some(InferenceOverride::Off)
        );
        settings.set_inference(&app, None);
        assert_eq!(settings.resolve_plugin_model("heiko-titles"), None);
        assert_eq!(
            settings.resolve_plugin_model("heiko-memory"),
            Some(InferenceOverride::Off)
        );
        settings.set_inference(&app, pinned("gpt-5.4-mini"));

        assert_eq!(
            settings.pinned_models().collect::<Vec<_>>(),
            ["gpt-5.4-mini"]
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
    fn infer_options_exclude_offline_external_and_ambiguous_models() {
        let mut in_proc = option("gpt-5.4-mini");
        in_proc.provider = "chatgpt".into();
        let mut external = option("agy-pro");
        external.provider = "antigravity".into();
        let mut models = Models {
            options: vec![in_proc.clone(), external, option("  ")],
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
        assert_eq!(models.infer_options().collect::<Vec<_>>(), [&in_proc]);
        models.access.providers[0].signed_in = false;
        assert!(models.infer_options().next().is_none());
        models.access.providers[0].signed_in = true;
        models.options.push(option(&in_proc.id));
        assert!(!models.admits_default("chatgpt", &in_proc.id));
        assert!(models.infer_options().next().is_none());
    }
}
