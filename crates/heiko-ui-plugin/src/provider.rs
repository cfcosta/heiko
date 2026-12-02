//! The `heiko.provider` slot (ADR 0045): what runs reach models through,
//! the models the picker offers, and why the provider last refused. The
//! kernel asks the slot each time a run opens its session
//! ([`ProviderLlm`]), so a sign-in or a pick counts for every run that
//! starts after it, and runs going on keep theirs.

use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
};

use futures_util::future::BoxFuture;
use heiko_ai::llm::{
    CacheLapse,
    Llm,
    LlmError,
    LlmSession,
    ReasoningEffort,
    Settings,
};
use serde::{Deserialize, Serialize};

use crate::slots::{Fills, Slot};

/// The slot.
pub const PROVIDER: Slot<dyn Provider> = Slot::new("heiko.provider");

/// Semantic capability tier of a model, independent of provider-specific
/// family names (`luna`/`sol` vs `gemini-flash`/`gemini-pro`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelTier {
    /// Fast, low-cost model for auxiliary tasks (titles, suggestions, memory).
    Fast,
    /// General-purpose coding/chat model.
    Balanced,
    /// Heavier reasoning model.
    Deep,
}

impl ModelTier {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "fast" => Some(Self::Fast),
            "balanced" => Some(Self::Balanced),
            "deep" => Some(Self::Deep),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Balanced => "balanced",
            Self::Deep => "deep",
        }
    }
}

/// One model the picker can offer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelOption {
    pub id: String,
    /// What the picker shows: the model table's name for it; `None`
    /// shows the id.
    pub name: Option<String>,
    pub context: u64,
    /// Whether it accepts a reasoning effort.
    pub reasoning: bool,
    /// The efforts it takes, lowest first: none when it does not reason.
    #[serde(default)]
    pub efforts: Vec<ReasoningEffort>,
    /// Plugin id of the provider offering this model (e.g. `heiko-chatgpt`).
    #[serde(default)]
    pub provider: String,
    /// Human-readable plan label (e.g. `ChatGPT plan`, `Google AI`).
    #[serde(default)]
    pub provider_label: String,
    /// Provider-neutral capability tier, for plugins selecting auxiliary models.
    #[serde(default)]
    pub tier: Option<ModelTier>,
}

impl ModelOption {
    /// What the picker shows for it.
    pub fn label(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }

    /// `1.05M`, `400k`.
    pub fn context_label(&self) -> String {
        if self.context >= 1_000_000 {
            let millions = self.context as f64 / 1e6;
            let text = format!("{millions:.2}");
            format!("{}M", text.trim_end_matches('0').trim_end_matches('.'))
        } else {
            format!("{}k", self.context / 1000)
        }
    }
}

/// What the interface says once the provider stopped a run, and what it
/// offers to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stopped {
    pub title: String,
    pub message: String,
    /// The button that does something about it, with its label.
    pub action: Option<(String, StopAction)>,
}

/// What a [`Stopped`]'s button does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StopAction {
    /// Opens a page in the person's browser: the plan's usage.
    Open(String),
    /// Opens the Models screen, where the provider's section signs in.
    Models,
}

/// When a conversation's prompt cache lapses, as the provider knows it.
pub type Lapse<'a> =
    Pin<Box<dyn Future<Output = Option<CacheLapse>> + Send + 'a>>;

/// What runs reach models through.
pub trait Provider: Send + Sync {
    /// What runs use, as the picker's footer says it: `ChatGPT plan`.
    /// None while there is nothing to run on, such as signed out.
    fn label(&self) -> Option<String>;

    /// The client runs open their sessions with now; none while there is
    /// nothing to run on.
    fn llm(&self) -> Option<Arc<dyn Llm>>;

    /// The models the picker offers now: none while signed out.
    fn models(&self) -> Vec<ModelOption>;

    /// Whether this provider owns `model` (for multi-provider routing in
    /// [`ProviderLlm`]). Defaults to checking [`Self::models`].
    fn owns_model(&self, model: &str) -> bool {
        self.models().iter().any(|option| option.id == model)
    }

    /// Why the provider last stopped a run, in its words, while runs
    /// use it: a usage limit, a sign-in it no longer takes, a
    /// restriction. None for nothing, or a temporary refusal the run
    /// already retried.
    fn stopped(&self) -> Option<Stopped>;

    /// When the prompt cache of the conversation `path` lapses, when the
    /// provider can tell: what idle compaction waits for.
    fn cache_lapse<'a>(&'a self, path: &'a str) -> Lapse<'a>;
}

/// A client over every plugin filling `heiko.provider` as each session opens:
/// routes each request to the signed-in provider that owns `settings.model`,
/// falling back to the first signed-in provider in slot priority order.
#[derive(Clone)]
pub struct ProviderLlm {
    slots: Arc<Mutex<Fills>>,
}

impl ProviderLlm {
    pub fn new(slots: Arc<Mutex<Fills>>) -> Self {
        Self { slots }
    }

    fn providers(&self) -> Vec<Arc<dyn Provider>> {
        self.slots
            .lock()
            .expect("not poisoned")
            .all(&PROVIDER)
            .into_iter()
            .map(|(_, provider)| provider)
            .collect()
    }

    fn for_model(&self, model: &str) -> Option<Arc<dyn Llm>> {
        let providers = self.providers();
        // Prefer a signed-in provider that explicitly owns `model`.
        if !model.is_empty()
            && let Some(llm) = providers.iter().find_map(|provider| {
                let llm = provider.llm()?;
                provider.owns_model(model).then_some(llm)
            })
        {
            return Some(llm);
        }
        // Fallback: first signed-in provider in slot priority order.
        providers.into_iter().find_map(|provider| provider.llm())
    }
}

impl Llm for ProviderLlm {
    fn supports_output_token_limit(&self) -> bool {
        self.providers()
            .into_iter()
            .find_map(|provider| provider.llm())
            .is_some_and(|llm| llm.supports_output_token_limit())
    }

    fn open(
        &self,
        settings: Settings,
    ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
        match self.for_model(&settings.model) {
            Some(llm) => llm.open(settings),
            None => Box::pin(std::future::ready(Err(LlmError {
                message: "heiko has no model to run on: sign in on the Models \
                          screen"
                    .to_owned(),
            }))),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    struct FakeLlm {
        tag: &'static str,
    }

    impl Llm for FakeLlm {
        fn open(
            &self,
            settings: Settings,
        ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
            let tag = self.tag;
            let model = settings.model;
            Box::pin(std::future::ready(Err(LlmError {
                message: format!("routed:{tag}:{model}"),
            })))
        }
    }

    struct FakeProvider {
        tag: &'static str,
        model: &'static str,
        signed_in: Arc<AtomicBool>,
    }

    impl Provider for FakeProvider {
        fn label(&self) -> Option<String> {
            self.signed_in
                .load(Ordering::SeqCst)
                .then(|| self.tag.to_owned())
        }

        fn llm(&self) -> Option<Arc<dyn Llm>> {
            self.signed_in
                .load(Ordering::SeqCst)
                .then(|| Arc::new(FakeLlm { tag: self.tag }) as Arc<dyn Llm>)
        }

        fn models(&self) -> Vec<ModelOption> {
            if !self.signed_in.load(Ordering::SeqCst) {
                return Vec::new();
            }
            vec![ModelOption {
                id: self.model.to_owned(),
                name: None,
                context: 128_000,
                reasoning: false,
                efforts: Vec::new(),
                provider: self.tag.to_owned(),
                provider_label: self.tag.to_owned(),
                tier: Some(ModelTier::Balanced),
            }]
        }

        fn stopped(&self) -> Option<Stopped> {
            None
        }

        fn cache_lapse<'a>(&'a self, _: &'a str) -> Lapse<'a> {
            Box::pin(std::future::ready(None))
        }
    }

    #[test]
    fn provider_llm_routes_by_model_and_falls_back_when_one_signs_out() {
        use futures_util::FutureExt as _;

        let gpt_in = Arc::new(AtomicBool::new(true));
        let google_in = Arc::new(AtomicBool::new(true));
        let mut fills = Fills::default();
        fills.declare(PROVIDER.name(), &["heiko-chatgpt", "heiko-google"]);
        fills.filling("heiko-chatgpt", &[PROVIDER.name().to_owned()]);
        fills.fill(
            &PROVIDER,
            Arc::new(FakeProvider {
                tag: "chatgpt",
                model: "gpt-6-sol",
                signed_in: gpt_in.clone(),
            }) as Arc<dyn Provider>,
        );
        fills.filling("heiko-google", &[PROVIDER.name().to_owned()]);
        fills.fill(
            &PROVIDER,
            Arc::new(FakeProvider {
                tag: "google",
                model: "gemini-2.5-pro",
                signed_in: google_in.clone(),
            }) as Arc<dyn Provider>,
        );

        let llm = ProviderLlm::new(Arc::new(Mutex::new(fills)));
        let open = |model: &str| {
            llm.open(Settings {
                model: model.to_owned(),
                ..Settings::default()
            })
            .now_or_never()
            .expect("ready immediately")
            .err()
            .unwrap()
            .message
        };

        assert_eq!(open("gpt-6-sol"), "routed:chatgpt:gpt-6-sol");
        assert_eq!(open("gemini-2.5-pro"), "routed:google:gemini-2.5-pro");

        // ChatGPT signs out: Google still handles its models and serves as fallback.
        gpt_in.store(false, Ordering::SeqCst);
        assert_eq!(open("gemini-2.5-pro"), "routed:google:gemini-2.5-pro");
        assert_eq!(open("unknown-model"), "routed:google:unknown-model");

        // Both signed out: clear error.
        google_in.store(false, Ordering::SeqCst);
        assert!(open("gemini-2.5-pro").contains("no model to run on"));
    }
}
