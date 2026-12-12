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
use heiko_ai::{
    llm::{CacheLapse, Llm, LlmError, LlmSession, ReasoningEffort, Settings},
    model::PlanModel,
    oauth::SignInMachine,
    refusal::Refusal,
    responses::request::Speed,
    retry::Recovery,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use tokio::sync::oneshot;

use crate::{
    Handle,
    points::{LinkState, SetupLink},
    slots::{Fills, Slot},
    tree::{ButtonSize, Kind, Node, State},
};

/// The slot.
pub const PROVIDER: Slot<dyn Provider> = Slot::new("heiko.provider");

/// Default reasoning efforts offered for curated reasoning models outside the
/// OpenAI Responses catalog.
pub const DEFAULT_REASONING_EFFORTS: [ReasoningEffort; 4] = [
    ReasoningEffort::Minimal,
    ReasoningEffort::Low,
    ReasoningEffort::Medium,
    ReasoningEffort::High,
];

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
    /// Faster generation speeds advertised by this provider for the model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub speeds: Vec<Speed>,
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
    /// Builds a [`ModelOption`] from a fixed [`PlanModel`] catalog entry.
    pub fn from_plan_model(
        model: &PlanModel,
        provider: &str,
        provider_label: &str,
        tier: Option<ModelTier>,
    ) -> Self {
        Self {
            id: model.id.to_owned(),
            name: Some(model.name.to_owned()),
            context: model.context_window,
            reasoning: model.reasoning,
            efforts: if model.reasoning {
                DEFAULT_REASONING_EFFORTS.to_vec()
            } else {
                Vec::new()
            },
            provider: provider.to_owned(),
            speeds: Vec::new(),
            provider_label: provider_label.to_owned(),
            tier,
        }
    }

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

/// Non-transient provider refusal classification ([`Recovery::RetryLater`] is
/// excluded so transient 429/5xx retries never raise a sticky [`Stopped`]
/// banner).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoppingRecovery {
    UsageLimit,
    SignInAgain,
    EnablePlanUsage,
    Restricted,
    FixRequest,
    FixClient,
}

impl StoppingRecovery {
    pub const fn of(recovery: Recovery) -> Option<Self> {
        match recovery {
            Recovery::RetryLater => None,
            Recovery::UsageLimit => Some(Self::UsageLimit),
            Recovery::SignInAgain => Some(Self::SignInAgain),
            Recovery::EnablePlanUsage => Some(Self::EnablePlanUsage),
            Recovery::Restricted => Some(Self::Restricted),
            Recovery::FixRequest => Some(Self::FixRequest),
            Recovery::FixClient => Some(Self::FixClient),
        }
    }
}

/// Builds a [`Stopped`] banner from `refusal`, returning `None` by construction
/// whenever `refusal.recovery` is [`Recovery::RetryLater`].
pub fn refusal_stopped(
    refusal: &Refusal,
    describe: impl FnOnce(
        StoppingRecovery,
        &Refusal,
    ) -> (String, String, Option<(String, StopAction)>),
) -> Option<Stopped> {
    let stopping = StoppingRecovery::of(refusal.recovery)?;
    let (title, message, action) = describe(stopping, refusal);
    Some(Stopped {
        title,
        message,
        action,
    })
}

/// Standard setup step id shared by OAuth provider plugins.
pub const OAUTH_STEP: &str = "sign-in";
/// Standard button click action name shared by OAuth provider plugins.
pub const OAUTH_CLICK: &str = "click";
/// Standard pasted-redirect submit action name shared by OAuth provider plugins.
pub const OAUTH_PASTE: &str = "paste";
/// Internal cancellation sentinel used when an in-flight OAuth wait is aborted.
pub const OAUTH_CANCELLED: &str = "sign-in cancelled";

/// Standard OAuth sign-in state shared across browser-authenticated providers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum OAuthSignIn {
    #[default]
    None,
    Waiting {
        url: String,
    },
    Connected {
        account: String,
    },
    Failed {
        error: String,
    },
}

impl OAuthSignIn {
    /// Hydrates [`Self::None`] to [`Self::Connected`] when `active_id` names a
    /// signed-in account in the store (at startup or right after an account
    /// switch resets transient sign-in state).
    pub fn hydrated(
        &self,
        accounts: &[OAuthAccount],
        active_id: Option<&str>,
    ) -> Self {
        hydrate_connected_sign_in(
            self.clone(),
            active_id,
            |s| matches!(s, Self::None),
            |id| {
                accounts
                    .iter()
                    .find(|saved| saved.id == id)
                    .map(|saved| saved.label.clone())
            },
            |account| Self::Connected { account },
        )
    }

    /// Summary line and status icon for a provider's Models-screen card.
    pub fn models_summary(
        &self,
        provider_label: &str,
        active: Option<&OAuthAccount>,
        idle_line: &str,
        idle_status_label: &str,
    ) -> (String, Node) {
        match (self, active) {
            (_, Some(account)) => (
                format!("Runs use {provider_label} ({})", account.label),
                Node::status(State::Met, "Connected"),
            ),
            (Self::Connected { account }, None) => (
                format!("Runs use {provider_label} ({account})"),
                Node::status(State::Met, "Connected"),
            ),
            (Self::Waiting { .. }, None) => (
                format!(
                    "Waiting for {provider_label} sign-in in your browser…"
                ),
                Node::status(State::Working, "Signing in"),
            ),
            (Self::Failed { error }, None) => (
                format!("{provider_label} sign-in failed: {error}"),
                Node::status(State::Stopped, "Failed"),
            ),
            (Self::None, None) => (
                idle_line.to_owned(),
                Node::status(State::Idle, idle_status_label),
            ),
        }
    }
}

/// Hydrates an idle `None` sign-in state to `Connected` when `active_id` is
/// `Some`, looking up the saved account's human-readable label and falling back
/// to the raw account id.
pub fn hydrate_connected_sign_in<S>(
    current: S,
    active_id: Option<&str>,
    is_none: impl FnOnce(&S) -> bool,
    find_label: impl FnOnce(&str) -> Option<String>,
    make_connected: impl FnOnce(String) -> S,
) -> S {
    if is_none(&current)
        && let Some(id) = active_id
    {
        let label = find_label(id).unwrap_or_else(|| id.to_owned());
        return make_connected(label);
    }
    current
}

/// A saved OAuth sign-in shown on the Models screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthAccount {
    pub id: String,
    pub label: String,
    pub signed_in: bool,
    pub active: bool,
}

/// One account row rendered in [`oauth_models_card`].
pub struct OAuthAccountRow<A> {
    pub status: Node,
    pub label: String,
    /// When `Some`, renders a small ghost `"Switch"` button firing this action.
    pub switch_act: Option<A>,
}

impl OAuthAccount {
    /// Builds a standard [`OAuthAccountRow`] for [`oauth_models_card`].
    pub fn row<A>(
        &self,
        switch_act: impl FnOnce(String) -> A,
    ) -> OAuthAccountRow<A> {
        let status = if self.active && self.signed_in {
            Node::status(State::Met, "Active")
        } else if self.signed_in {
            Node::status(State::Done, "Signed in")
        } else {
            Node::status(State::Idle, "Signed out")
        };
        let switch_act = (self.signed_in && !self.active)
            .then(|| switch_act(self.id.clone()));
        OAuthAccountRow {
            status,
            label: self.label.clone(),
            switch_act,
        }
    }
}

/// Serialized payload of an [`OAUTH_CLICK`] button action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "click", rename_all = "snake_case")]
pub enum OAuthClick<A> {
    Act { act: A },
    Open { url: String },
    Continue,
}

/// Dispatches [`OAUTH_PASTE`] and [`OAUTH_CLICK`] UI actions to `handle`.
pub fn handle_oauth_action<A>(
    action: &str,
    args: &Value,
    handle: &Handle,
    callback_act: impl FnOnce(String) -> A,
) where
    A: Serialize + DeserializeOwned,
{
    match action {
        OAUTH_PASTE => {
            let url = args.get("text").and_then(Value::as_str);
            if let Some(url) = url.map(str::trim).filter(|u| !u.is_empty()) {
                handle.act(callback_act(url.to_owned()));
            }
        }
        OAUTH_CLICK => {
            match serde_json::from_value::<OAuthClick<A>>(args.clone()) {
                Ok(OAuthClick::Act { act }) => handle.act(act),
                Ok(OAuthClick::Open { url }) => handle.open_url(url),
                Ok(OAuthClick::Continue) => handle.setup_done(),
                Err(_) => {}
            }
        }
        _ => {}
    }
}

/// Builds a button firing [`OAUTH_CLICK`] with `click`.
pub fn oauth_button<A: Serialize>(
    label: impl Into<String>,
    kind: Kind,
    size: ButtonSize,
    click: OAuthClick<A>,
) -> Node {
    Node::button(
        label,
        kind,
        size,
        OAUTH_CLICK,
        serde_json::to_value(click).unwrap_or_default(),
    )
}

/// Builds a small row/footer button firing [`OAUTH_CLICK`].
pub fn oauth_small_button<A: Serialize>(
    label: impl Into<String>,
    kind: Kind,
    click: OAuthClick<A>,
) -> Node {
    oauth_button(label, kind, ButtonSize::Small, click)
}

/// Builds a full-width large primary onboarding button firing [`OAUTH_CLICK`].
pub fn oauth_wide_primary<A: Serialize>(
    label: impl Into<String>,
    click: OAuthClick<A>,
) -> Node {
    Node::Button {
        label: label.into(),
        action: OAUTH_CLICK.into(),
        args: serde_json::to_value(click).unwrap_or_default(),
        kind: Kind::Primary,
        icon: None,
        size: ButtonSize::Large,
        wide: true,
    }
}

/// Secret single-line input submitting pasted OAuth redirect URLs via
/// [`OAUTH_PASTE`].
pub fn oauth_paste_input(
    id: impl Into<String>,
    placeholder: impl Into<String>,
) -> Node {
    Node::Input {
        id: id.into(),
        placeholder: Some(placeholder.into()),
        multiline: false,
        submit: Some(OAUTH_PASTE.into()),
        keep: false,
        secret: true,
        local: false,
        focus: None,
    }
}

/// Standard waiting-for-browser onboarding body: secret callback paste input +
/// `"Open browser again"` and `"Cancel"` buttons.
pub fn oauth_waiting_body<A: Serialize>(
    input_id: &str,
    placeholder: &str,
    url: &str,
    cancel_act: A,
) -> Vec<Node> {
    vec![
        oauth_paste_input(input_id, placeholder),
        Node::row([
            oauth_button(
                "Open browser again",
                Kind::Plain,
                ButtonSize::Medium,
                OAuthClick::<A>::Open {
                    url: url.to_owned(),
                },
            ),
            oauth_button(
                "Cancel",
                Kind::Ghost,
                ButtonSize::Medium,
                OAuthClick::Act { act: cancel_act },
            ),
        ]),
    ]
}

/// Provider-specific copy for the 4 standard [`OAuthSignIn`] setup screens.
pub struct OAuthSetupCopy<'a, A> {
    pub idle_heading: &'a str,
    pub idle_detail: &'a str,
    pub idle_body: Vec<Node>,
    pub waiting_heading: &'a str,
    pub waiting_detail: &'a str,
    pub paste_input_id: &'a str,
    pub paste_placeholder: &'a str,
    pub cancel_act: A,
    pub connected_heading: &'a str,
    pub connected_detail: &'a str,
    pub failed_heading: &'a str,
    pub failed_detail: &'a str,
    pub retry_act: A,
}

/// Builds `(heading, detail, link, body)` for a standard [`OAuthSignIn`] setup
/// step.
pub fn oauth_setup_step<'a, A: Serialize>(
    sign_in: &OAuthSignIn,
    copy: OAuthSetupCopy<'a, A>,
) -> (&'a str, &'a str, Option<SetupLink>, Vec<Node>) {
    match sign_in {
        OAuthSignIn::None => (
            copy.idle_heading,
            copy.idle_detail,
            Some(SetupLink {
                state: LinkState::Idle,
                above: None,
                below: Some("not connected".into()),
            }),
            copy.idle_body,
        ),
        OAuthSignIn::Waiting { url } => (
            copy.waiting_heading,
            copy.waiting_detail,
            Some(SetupLink {
                state: LinkState::Waiting,
                above: Some("waiting".into()),
                below: Some("in browser".into()),
            }),
            oauth_waiting_body(
                copy.paste_input_id,
                copy.paste_placeholder,
                url,
                copy.cancel_act,
            ),
        ),
        OAuthSignIn::Connected { account } => (
            copy.connected_heading,
            copy.connected_detail,
            Some(SetupLink {
                state: LinkState::Connected,
                above: Some("connected".into()),
                below: Some(account.clone()),
            }),
            vec![oauth_wide_primary("Continue", OAuthClick::<A>::Continue)],
        ),
        OAuthSignIn::Failed { error } => (
            copy.failed_heading,
            copy.failed_detail,
            Some(SetupLink {
                state: LinkState::Failed,
                above: Some("failed".into()),
                below: Some("try again".into()),
            }),
            vec![
                Node::problem(error.clone()),
                oauth_wide_primary(
                    "Try again",
                    OAuthClick::Act {
                        act: copy.retry_act,
                    },
                ),
            ],
        ),
    }
}

/// Builds a provider's Models-screen account card: header with status + bold
/// title + optional add-account button, quiet summary line, ruled account rows
/// with `"Switch"` buttons, and optional ruled footer action row.
pub fn oauth_models_card<A: Serialize>(
    status: Node,
    title: &str,
    summary: impl Into<String>,
    add_button: Option<Node>,
    accounts: impl IntoIterator<Item = OAuthAccountRow<A>>,
    footer: Vec<Node>,
) -> Node {
    let mut header =
        vec![status, Node::rich(format!("**{title}**")), Node::Spacer];
    if let Some(add) = add_button {
        header.push(add);
    }
    let mut children = vec![Node::row(header), Node::quiet(summary)];
    let mut flat_rows = Vec::new();
    for account in accounts {
        let mut row =
            vec![account.status, Node::text(account.label), Node::Spacer];
        if let Some(act) = account.switch_act {
            row.push(oauth_small_button(
                "Switch",
                Kind::Ghost,
                OAuthClick::Act { act },
            ));
        }
        flat_rows.push(Node::row(row));
    }
    if !footer.is_empty() {
        flat_rows.push(Node::row(footer));
    }
    if !flat_rows.is_empty() {
        children.push(Node::Rule);
        children.extend(Node::ruled(flat_rows));
    }
    Node::Card { children }
}

/// In-flight browser sign-in channels held by [`OAuthSignInTracker`]; dropping
/// cancels the background listener task.
pub struct OAuthPending {
    paste: Option<oneshot::Sender<String>>,
    _cancel: oneshot::Sender<()>,
}

impl OAuthPending {
    pub fn channels() -> (Self, oneshot::Receiver<String>, oneshot::Receiver<()>)
    {
        let (paste, pasted) = oneshot::channel();
        let (cancel, cancelled) = oneshot::channel();
        (
            Self {
                paste: Some(paste),
                _cancel: cancel,
            },
            pasted,
            cancelled,
        )
    }
}

/// Thread-safe host-half sign-in state machine shared by OAuth provider plugins.
#[derive(Clone)]
pub struct OAuthSignInTracker<S> {
    inner: Arc<Mutex<SignInMachine<S, OAuthPending>>>,
}

impl<S: Default> Default for OAuthSignInTracker<S> {
    fn default() -> Self {
        Self {
            inner: Arc::default(),
        }
    }
}

impl<S: Clone> OAuthSignInTracker<S> {
    pub fn state(&self) -> S {
        self.inner.lock().expect("not poisoned").state().clone()
    }
}

impl<S> OAuthSignInTracker<S> {
    pub fn begin(
        &self,
        waiting: S,
    ) -> (u64, oneshot::Receiver<String>, oneshot::Receiver<()>) {
        let (pending, pasted, cancelled) = OAuthPending::channels();
        let attempt = self
            .inner
            .lock()
            .expect("not poisoned")
            .begin(waiting, pending);
        (attempt, pasted, cancelled)
    }

    pub fn paste(&self, url: String) {
        let sender = self
            .inner
            .lock()
            .expect("not poisoned")
            .in_flight_handle_mut()
            .and_then(|pending| pending.paste.take());
        if let Some(sender) = sender {
            let _ = sender.send(url);
        }
    }

    pub fn cancel(&self, idle: S) {
        self.inner.lock().expect("not poisoned").cancel(idle);
    }

    pub fn reset(&self, next: S) {
        self.inner.lock().expect("not poisoned").reset(next);
    }

    pub fn finish(&self, attempt: u64, next: S) -> bool {
        self.inner
            .lock()
            .expect("not poisoned")
            .finish(attempt, next)
    }
}

/// When a conversation's prompt cache lapses, as the provider knows it.
pub type Lapse<'a> =
    Pin<Box<dyn Future<Output = Option<CacheLapse>> + Send + 'a>>;

/// Result of syncing a provider's live model catalog: `Ok(true)` if the
/// offered model list changed, `Ok(false)` if unchanged or not applicable, or
/// `Err(message)` if the network sync failed (preserving the cached list).
pub type SyncModels<'a> =
    Pin<Box<dyn Future<Output = Result<bool, String>> + Send + 'a>>;

pub use crate::model_cache::{
    CachedAccountModels,
    DiskModelCache,
    MODEL_CACHE_FILE,
    ModelCatalogCache,
};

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

    /// Syncs the provider's live model catalog in the background, replacing
    /// the account's cached list on success and preserving the existing cache
    /// on failure/offline.
    ///
    /// `saved_model_ids` lists user-configured or saved model IDs (e.g. agent
    /// defaults or hidden models) so filtered providers like OpenRouter can
    /// also refresh metadata for user-referenced models.
    fn sync_models<'a>(
        &'a self,
        saved_model_ids: &'a [String],
    ) -> SyncModels<'a> {
        let _ = saved_model_ids;
        Box::pin(std::future::ready(Ok(false)))
    }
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

    fn for_model(
        &self,
        model: &str,
    ) -> Option<(Arc<dyn Provider>, Arc<dyn Llm>)> {
        let providers = self.providers();
        // Prefer a signed-in provider that explicitly owns `model`.
        if !model.is_empty()
            && let Some(route) = providers.iter().find_map(|provider| {
                let llm = provider.llm()?;
                provider.owns_model(model).then(|| (provider.clone(), llm))
            })
        {
            return Some(route);
        }
        // Fallback: first signed-in provider in slot priority order.
        providers.into_iter().find_map(|provider| {
            let llm = provider.llm()?;
            Some((provider, llm))
        })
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
        mut settings: Settings,
    ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
        match self.for_model(&settings.model) {
            Some((provider, llm)) => {
                // The active account or provider may have changed since the host built
                // the run. Never ask the selected route for an unadvertised faster tier.
                if !settings.speed.is_standard()
                    && !provider.models().iter().any(|model| {
                        model.id == settings.model
                            && model.speeds.contains(&settings.speed)
                    })
                {
                    settings.speed = Speed::Standard;
                }
                llm.open(settings)
            }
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
                message: format!(
                    "routed:{tag}:{model}:{}",
                    settings.speed.label()
                ),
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
                speeds: if self.tag == "chatgpt" {
                    vec![Speed::Ultrafast]
                } else {
                    Vec::new()
                },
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
        let open = |model: &str, speed| {
            llm.open(Settings {
                model: model.to_owned(),
                speed,
                ..Settings::default()
            })
            .now_or_never()
            .expect("ready immediately")
            .err()
            .unwrap()
            .message
        };

        assert_eq!(
            open("gpt-6-sol", Speed::Ultrafast),
            "routed:chatgpt:gpt-6-sol:Ultrafast"
        );
        assert_eq!(
            open("gpt-6-sol", Speed::Fast),
            "routed:chatgpt:gpt-6-sol:Standard"
        );
        assert_eq!(
            open("gemini-2.5-pro", Speed::Standard),
            "routed:google:gemini-2.5-pro:Standard"
        );

        // ChatGPT signs out: Google still handles its models and serves as fallback.
        gpt_in.store(false, Ordering::SeqCst);
        assert_eq!(
            open("gemini-2.5-pro", Speed::Standard),
            "routed:google:gemini-2.5-pro:Standard"
        );
        assert_eq!(
            open("gpt-6-sol", Speed::Ultrafast),
            "routed:google:gpt-6-sol:Standard"
        );
        assert_eq!(
            open("unknown-model", Speed::Standard),
            "routed:google:unknown-model:Standard"
        );

        // Both signed out: clear error.
        google_in.store(false, Ordering::SeqCst);
        assert!(
            open("gemini-2.5-pro", Speed::Standard)
                .contains("no model to run on")
        );
    }

    #[test]
    fn refusal_stopped_ignores_retry_later_and_surfaces_lasting_stops() {
        let retry = Refusal::new(
            Recovery::RetryLater,
            Some(429),
            Some("rate_limit".into()),
            None,
            String::new(),
            "Rate limited",
        );
        assert_eq!(
            refusal_stopped(&retry, |_, _| {
                panic!("RetryLater must never invoke describe")
            }),
            None
        );

        let limit = Refusal::usage_limit(
            Some(402),
            Some("insufficient_credits".into()),
            String::new(),
            "Out of credits",
        );
        let stopped = refusal_stopped(&limit, |kind, refusal| {
            assert_eq!(kind, StoppingRecovery::UsageLimit);
            (
                "Credits exhausted".into(),
                refusal.message.clone(),
                Some((
                    "Add credits".into(),
                    StopAction::Open("https://example.test/credits".into()),
                )),
            )
        })
        .unwrap();
        assert_eq!(stopped.title, "Credits exhausted");
        assert_eq!(stopped.message, "Out of credits");
    }

    #[hegel::test(test_cases = 200)]
    fn refusal_stopped_returns_none_iff_recovery_is_retry_later(
        tc: hegel::TestCase,
    ) {
        use hegel::{Generator as _, generators as gs};

        let recovery = tc.draw(
            gs::sampled_from(vec![
                Recovery::RetryLater,
                Recovery::UsageLimit,
                Recovery::SignInAgain,
                Recovery::EnablePlanUsage,
                Recovery::Restricted,
                Recovery::FixRequest,
                Recovery::FixClient,
            ])
            .print_as_debug(),
        );
        let status = tc.draw(gs::optional(gs::sampled_from(vec![
            400u16, 401, 402, 403, 429, 500, 503,
        ])));
        let msg = tc.draw(gs::text().max_size(32));
        let refusal =
            Refusal::new(recovery, status, None, None, String::new(), &msg);

        let got = refusal_stopped(&refusal, |stopping, r| {
            (format!("{stopping:?}"), r.message.clone(), None)
        });
        if recovery == Recovery::RetryLater {
            assert_eq!(got, None);
        } else {
            let stopped = got.expect("lasting refusal produces Stopped");
            assert_eq!(stopped.message, msg);
        }
    }

    #[test]
    fn oauth_sign_in_hydrates_from_active_account_and_resets_cleanly_on_switch()
    {
        let accounts = vec![
            OAuthAccount {
                id: "acct-a".into(),
                label: "alice@example.com".into(),
                signed_in: true,
                active: false,
            },
            OAuthAccount {
                id: "acct-b".into(),
                label: "bob@example.com".into(),
                signed_in: true,
                active: true,
            },
        ];

        // Startup with SignIn::None hydrates Connected from active store account.
        let tracker: OAuthSignInTracker<OAuthSignIn> =
            OAuthSignInTracker::default();
        assert_eq!(
            tracker.state().hydrated(&accounts, Some("acct-b")),
            OAuthSignIn::Connected {
                account: "bob@example.com".into(),
            }
        );

        // Stale Failed or old Connected state cleared by reset(None) on switch
        // immediately hydrates the newly active account.
        tracker.reset(OAuthSignIn::Failed {
            error: "previous attempt failed".into(),
        });
        assert!(matches!(
            tracker.state().hydrated(&accounts, Some("acct-b")),
            OAuthSignIn::Failed { .. }
        ));
        tracker.reset(OAuthSignIn::None);
        assert_eq!(
            tracker.state().hydrated(&accounts, Some("acct-b")),
            OAuthSignIn::Connected {
                account: "bob@example.com".into(),
            }
        );
    }

    #[hegel::test(test_cases = 150)]
    fn oauth_sign_in_tracker_hydration_and_switch_model(tc: hegel::TestCase) {
        use hegel::generators as gs;

        let catalog = [("a", "Alice"), ("b", "Bob"), ("c", "Carol")];
        let ops = tc.draw(
            gs::vecs(gs::tuples!(
                gs::integers::<u8>().min_value(0).max_value(5),
                gs::integers::<usize>().min_value(0).max_value(2),
            ))
            .min_size(1)
            .max_size(30),
        );

        let tracker: OAuthSignInTracker<OAuthSignIn> =
            OAuthSignInTracker::default();
        let mut active_idx: Option<usize> = Some(0);
        let mut in_flight: Option<u64> = None;

        for (op, idx) in ops {
            let (id, label) = catalog[idx];
            match op {
                0 => {
                    // Start browser sign-in.
                    let (attempt, _, _) = tracker.begin(OAuthSignIn::Waiting {
                        url: format!("https://auth.example/{id}"),
                    });
                    in_flight = Some(attempt);
                }
                1 => {
                    // Finish active sign-in successfully -> updates store active.
                    if let Some(attempt) = in_flight.take() {
                        active_idx = Some(idx);
                        assert!(tracker.finish(
                            attempt,
                            OAuthSignIn::Connected {
                                account: label.to_owned(),
                            },
                        ));
                    }
                }
                2 => {
                    // Finish active sign-in with failure.
                    if let Some(attempt) = in_flight.take() {
                        assert!(tracker.finish(
                            attempt,
                            OAuthSignIn::Failed {
                                error: "denied".into(),
                            },
                        ));
                    }
                }
                3 => {
                    // Switch active account in store -> resets transient SignIn state!
                    active_idx = Some(idx);
                    in_flight = None;
                    tracker.reset(OAuthSignIn::None);
                }
                4 => {
                    // Cancel waiting sign-in.
                    in_flight = None;
                    tracker.cancel(OAuthSignIn::None);
                }
                _ => {
                    // Sign out active account.
                    active_idx = None;
                    in_flight = None;
                    tracker.reset(OAuthSignIn::None);
                }
            }

            let accounts: Vec<OAuthAccount> = catalog
                .iter()
                .enumerate()
                .map(|(i, (aid, alabel))| OAuthAccount {
                    id: (*aid).to_owned(),
                    label: (*alabel).to_owned(),
                    signed_in: active_idx.is_some(),
                    active: active_idx == Some(i),
                })
                .collect();
            let active_id = active_idx.map(|i| catalog[i].0);
            let shown = tracker.state().hydrated(&accounts, active_id);

            match tracker.state() {
                OAuthSignIn::None => match active_idx {
                    Some(i) => assert_eq!(
                        shown,
                        OAuthSignIn::Connected {
                            account: catalog[i].1.to_owned(),
                        }
                    ),
                    None => assert_eq!(shown, OAuthSignIn::None),
                },
                other => assert_eq!(shown, other),
            }
        }
    }
}
