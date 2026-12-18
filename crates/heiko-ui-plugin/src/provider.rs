//! The `heiko.provider` slot (ADR 0045): what runs reach models through,
//! the models the picker offers, and why the provider last refused. The
//! kernel asks the slot each time a run opens its session
//! ([`ProviderLlm`]), so a sign-in or a pick counts for every run that
//! starts after it, and runs going on keep theirs.

use std::{
    fmt,
    future::Future,
    marker::PhantomData,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};

use futures_util::future::BoxFuture;
use heiko_ai::{
    files::{AccountId, AccountStore, SavedAccount},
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
    Group,
    Handle,
    PluginInfo,
    ScopedHostCx,
    slots::{Fills, Slot},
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
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
#[serde(rename_all = "snake_case")]
pub enum ModelTier {
    /// Fast, low-cost model for auxiliary tasks (titles, suggestions, memory).
    #[n(0)]
    Fast,
    /// General-purpose coding/chat model.
    #[n(1)]
    Balanced,
    /// Heavier reasoning model.
    #[n(2)]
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
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct ModelOption {
    #[n(0)]
    pub id: String,
    /// What the picker shows: the model table's name for it; `None`
    /// shows the id.
    #[n(1)]
    pub name: Option<String>,
    #[n(2)]
    pub context: u64,
    /// Whether it accepts a reasoning effort.
    #[n(3)]
    pub reasoning: bool,
    /// The efforts it takes, lowest first: none when it does not reason.
    #[n(4)]
    #[serde(default)]
    pub efforts: Vec<ReasoningEffort>,
    /// Faster generation speeds advertised by this provider for the model.
    #[n(5)]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub speeds: Vec<Speed>,
    /// Plugin id of the provider offering this model (e.g. `heiko-chatgpt`).
    #[n(6)]
    #[serde(default)]
    pub provider: String,
    /// Human-readable plan label (e.g. `ChatGPT plan`, `Google AI`).
    #[n(7)]
    #[serde(default)]
    pub provider_label: String,
    /// Provider-neutral capability tier, for plugins selecting auxiliary models.
    #[n(8)]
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
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Stopped {
    #[n(0)]
    pub title: String,
    #[n(1)]
    pub message: String,
    /// The button that does something about it, with its label.
    #[n(2)]
    pub action: Option<(String, StopAction)>,
}

/// What a [`Stopped`]'s button does.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum StopAction {
    /// Opens a page in the person's browser: the plan's usage.
    #[n(0)]
    Open(#[n(0)] String),
    /// Opens the Models screen, where the provider's section signs in.
    #[n(1)]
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
#[serde(tag = "state", rename_all = "snake_case")]
pub enum OAuthSignIn {
    #[default]
    #[n(0)]
    None,
    #[n(1)]
    Waiting {
        #[n(0)]
        url: String,
    },
    #[n(2)]
    Connected {
        #[n(0)]
        account: String,
    },
    #[n(3)]
    Failed {
        #[n(0)]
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
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct OAuthAccount {
    #[n(0)]
    pub id: String,
    #[n(1)]
    pub label: String,
    #[n(2)]
    pub signed_in: bool,
    #[n(3)]
    pub active: bool,
}

/// Serialized payload of an [`OAUTH_CLICK`] button action.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(tag = "click", rename_all = "snake_case")]
pub enum OAuthClick<A> {
    #[n(0)]
    Act {
        #[n(0)]
        act: A,
    },
    #[n(1)]
    Open {
        #[n(0)]
        url: String,
    },
    #[n(2)]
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
pub struct OAuthSignInTracker<S> {
    inner: Arc<Mutex<SignInMachine<S, OAuthPending>>>,
}

impl<S> Clone for OAuthSignInTracker<S> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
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

/// Mutex-cached provider client keyed by the currently active account id.
pub struct AccountClientCache<Id, C> {
    inner: Mutex<Option<(Id, C)>>,
}

impl<Id, C> Default for AccountClientCache<Id, C> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Id, C> AccountClientCache<Id, C> {
    pub const fn new() -> Self {
        Self {
            inner: Mutex::new(None),
        }
    }

    pub fn clear(&self) {
        self.inner.lock().expect("not poisoned").take();
    }
}

impl<Id: PartialEq, C: Clone> AccountClientCache<Id, C> {
    /// Returns the cached client when it matches `account`, or builds and
    /// caches a new one outside the mutex.
    pub fn get_or_try_init(
        &self,
        account: Id,
        build: impl FnOnce(&Id) -> Option<C>,
    ) -> Option<C> {
        if let Some((id, client)) =
            self.inner.lock().expect("not poisoned").as_ref()
            && *id == account
        {
            return Some(client.clone());
        }
        let client = build(&account)?;
        *self.inner.lock().expect("not poisoned") =
            Some((account, client.clone()));
        Some(client)
    }
}

/// Shared host state for OAuth-backed provider plugins: the provider filling
/// `heiko.provider`, the host context, and the in-flight sign-in tracker.
pub struct OAuthHost<P, S> {
    pub provider: Arc<P>,
    pub cx: ScopedHostCx,
    pub state: OAuthSignInTracker<S>,
}

impl<P, S: Default> OAuthHost<P, S> {
    pub fn new(provider: P, cx: &ScopedHostCx) -> Self {
        Self {
            provider: Arc::new(provider),
            cx: cx.clone(),
            state: OAuthSignInTracker::default(),
        }
    }
}

impl<P: Provider + 'static, S> OAuthHost<P, S> {
    pub fn fill_provider(&self, fills: &mut Fills) {
        fills.fill(&PROVIDER, self.provider.clone() as Arc<dyn Provider>);
    }
}

impl<P, S> OAuthHost<P, S> {
    pub fn set(&self, next: S) {
        self.state.reset(next);
        self.cx.refresh();
    }

    pub fn cancel(&self, idle: S) {
        self.state.cancel(idle);
        self.cx.refresh();
    }

    pub fn paste(&self, url: String) {
        self.state.paste(url);
    }

    /// Starts an interactive browser OAuth flow: records `waiting`, opens `url`,
    /// refreshes the UI, and spawns `run` on the host runtime. Returning `None`
    /// from `run` treats the attempt as cancelled and leaves state untouched.
    pub fn spawn_sign_in<Fut>(
        &self,
        url: String,
        waiting: S,
        run: impl FnOnce(oneshot::Receiver<String>, oneshot::Receiver<()>) -> Fut,
    ) where
        S: Send + 'static,
        Fut: Future<Output = Option<S>> + Send + 'static,
    {
        let (number, pasted, cancelled) = self.state.begin(waiting);
        self.cx.open_url(url);
        self.cx.refresh();
        let state = self.state.clone();
        let cx = self.cx.clone();
        let fut = run(pasted, cancelled);
        self.cx.runtime.spawn(async move {
            let Some(next) = fut.await else {
                return;
            };
            if !state.finish(number, next) {
                return;
            }
            cx.refresh();
        });
    }
}

/// Returns `config.join(subdir)` when it already exists as a directory,
/// without creating it.
pub async fn existing_subdir(
    config: Option<&Path>,
    subdir: &str,
) -> Option<PathBuf> {
    let dir = config?.join(subdir);
    tokio::fs::metadata(&dir)
        .await
        .is_ok_and(|meta| meta.is_dir())
        .then_some(dir)
}

/// A provider plan whose sign-ins are an [`AccountStore`] in a folder of
/// heiko's config directory. The plan says where the store is and which
/// account runs use; listing the accounts, the sign-in state the UI
/// reads and switching between accounts are written here once.
pub trait OAuthPlan: Provider + 'static {
    type Store: AccountStore;

    /// The store's folder in heiko's config directory.
    const DIR: &'static str;
    /// The provider, as an error names it to the person.
    const SERVICE: &'static str;

    /// heiko's config directory, when this host keeps sign-ins.
    fn config(&self) -> Option<&Path>;

    /// The account runs use: the active one, when it is signed in.
    fn account(&self) -> Option<AccountId>;

    /// Drops what is kept for the account in use (its client, its
    /// models), so the next one asked for is the account's then.
    fn forget(&self);

    /// The store, when its folder exists. Makes nothing on disk.
    fn saved(&self) -> impl Future<Output = Option<Self::Store>> + Send {
        async move {
            existing_subdir(self.config(), Self::DIR)
                .await
                .map(Self::Store::at)
        }
    }

    /// The store and its active account, when there are both.
    fn active_saved(
        &self,
    ) -> impl Future<Output = Option<(Self::Store, AccountId)>> + Send {
        async move {
            let store = self.saved().await?;
            let account = store.active_async().await.ok().flatten()?;
            Some((store, account))
        }
    }

    /// Every saved sign-in, as the Models screen lists them.
    fn accounts(&self) -> impl Future<Output = Vec<OAuthAccount>> + Send {
        async move {
            let Some(store) = self.saved().await else {
                return Vec::new();
            };
            let active = store.active_async().await.ok().flatten();
            store
                .accounts()
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|saved| {
                    let id = saved.id();
                    OAuthAccount {
                        active: active.as_ref() == Some(&id),
                        id: id.to_string(),
                        label: saved.label().to_owned(),
                        signed_in: saved.is_signed_in(),
                    }
                })
                .collect()
        }
    }

    /// The sign-in state and the accounts the UI shows: an idle state
    /// reads as connected while an account is in use.
    fn snapshot(
        &self,
        tracker: &OAuthSignInTracker<OAuthSignIn>,
    ) -> impl Future<Output = (OAuthSignIn, Vec<OAuthAccount>)> + Send {
        async move {
            let accounts = self.accounts().await;
            let active = self.account();
            let sign_in = tracker
                .state()
                .hydrated(&accounts, active.as_ref().map(AccountId::as_str));
            (sign_in, accounts)
        }
    }

    /// Makes the saved, signed-in `account` the one in use, and the
    /// sign-in state idle.
    fn switch_account(
        &self,
        tracker: &OAuthSignInTracker<OAuthSignIn>,
        account: &str,
    ) -> impl Future<Output = Result<(), String>> + Send {
        async move {
            let service = Self::SERVICE;
            let store = self.saved().await.ok_or_else(|| {
                format!("no saved {service} accounts to switch to")
            })?;
            let id = AccountId::parse(account)
                .ok_or_else(|| format!("invalid {service} account id"))?;
            store
                .load_async(&id)
                .await
                .map_err(|e| e.to_string())?
                .filter(SavedAccount::is_signed_in)
                .ok_or_else(|| {
                    format!("that {service} account is not signed in")
                })?;
            store.set_active(&id).await.map_err(|e| e.to_string())?;
            self.forget();
            tracker.reset(OAuthSignIn::None);
            Ok(())
        }
    }
}

impl<P> OAuthHost<P, OAuthSignIn> {
    /// Shows why an action failed as the sign-in state.
    pub fn settle(&self, done: Result<(), String>) {
        if let Err(error) = done {
            self.set(OAuthSignIn::Failed { error });
        }
    }
}

impl<P: OAuthPlan> OAuthHost<P, OAuthSignIn> {
    /// [`OAuthPlan::snapshot`] of this host's sign-in.
    pub async fn snapshot(&self) -> (OAuthSignIn, Vec<OAuthAccount>) {
        self.provider.snapshot(&self.state).await
    }

    /// [`OAuthPlan::switch_account`], then the UI reads the state again.
    pub async fn switch(&self, account: &str) -> Result<(), String> {
        self.provider.switch_account(&self.state, account).await?;
        self.cx.refresh();
        Ok(())
    }
}

/// Awaits an OAuth browser callback from either the loopback listener or a
/// user-pasted redirect URL, returning `Ok(None)` if cancelled.
pub async fn await_oauth_callback<T, E, LoopFut, Parse>(
    loopback: LoopFut,
    pasted: oneshot::Receiver<String>,
    cancelled: oneshot::Receiver<()>,
    parse_pasted: Parse,
) -> Result<Option<T>, String>
where
    E: fmt::Display,
    LoopFut: Future<Output = Result<T, E>>,
    Parse: FnOnce(&str) -> Result<T, E>,
{
    tokio::select! {
        res = loopback => res.map(Some).map_err(|e| e.to_string()),
        Ok(url) = pasted => {
            parse_pasted(&url).map(Some).map_err(|e| e.to_string())
        }
        _ = cancelled => Ok(None),
    }
}

/// Provider-specific behavior plugged into [`OAuthHostHalf`].
pub trait OAuthBackend: Send + Sync + 'static {
    type Plugin: crate::UiPlugin<Settings = ()>;
    type Provider: Provider + 'static;
    type SignIn: Default + Clone + Send + Sync + 'static;

    const CATALOG_SUMMARY: &'static str;

    fn build_provider(cx: &ScopedHostCx) -> Self::Provider;

    fn is_signed_in(
        provider: &Self::Provider,
    ) -> impl Future<Output = bool> + Send;

    fn data(
        host: &OAuthHost<Self::Provider, Self::SignIn>,
        cx: &ScopedHostCx,
    ) -> impl Future<Output = <Self::Plugin as crate::UiPlugin>::Data> + Send;

    fn act(
        host: &OAuthHost<Self::Provider, Self::SignIn>,
        action: serde_json::Value,
        cx: &ScopedHostCx,
    ) -> impl Future<Output = anyhow::Result<Option<serde_json::Value>>> + Send;
}

/// Host state wrapper owned by [`OAuthHostHalf`].
pub struct OAuthPluginHost<B: OAuthBackend>(
    pub OAuthHost<B::Provider, B::SignIn>,
);

impl<B: OAuthBackend> crate::PluginHost for OAuthPluginHost<B> {
    async fn new(cx: &ScopedHostCx) -> anyhow::Result<Self> {
        Ok(Self(OAuthHost::new(B::build_provider(cx), cx)))
    }
}

/// Generic [`crate::HostHalf`] for OAuth-backed provider plugins.
pub struct OAuthHostHalf<B>(PhantomData<fn() -> B>);

impl<B> OAuthHostHalf<B> {
    pub const fn new() -> Self {
        Self(PhantomData)
    }
}

impl<B> fmt::Debug for OAuthHostHalf<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthHostHalf").finish()
    }
}

impl<B> Clone for OAuthHostHalf<B> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B> Copy for OAuthHostHalf<B> {}

impl<B> Default for OAuthHostHalf<B> {
    fn default() -> Self {
        Self(PhantomData)
    }
}

impl<B: OAuthBackend> crate::HostHalf for OAuthHostHalf<B> {
    type Plugin = B::Plugin;
    type Host = OAuthPluginHost<B>;

    fn fill(&self, host: &Self::Host, fills: &mut Fills) {
        host.0.fill_provider(fills);
    }

    async fn catalog(
        &self,
        host: &Self::Host,
        _cx: &ScopedHostCx,
        _settings: &(),
    ) -> PluginInfo {
        provider_catalog_info(
            B::is_signed_in(&host.0.provider).await,
            B::CATALOG_SUMMARY,
        )
    }

    async fn data(
        &self,
        host: &Self::Host,
        cx: &ScopedHostCx,
    ) -> <B::Plugin as crate::UiPlugin>::Data {
        B::data(&host.0, cx).await
    }

    async fn act(
        &self,
        host: &Self::Host,
        action: serde_json::Value,
        cx: &ScopedHostCx,
    ) -> anyhow::Result<Option<serde_json::Value>> {
        B::act(&host.0, action, cx).await
    }
}

/// Standard [`PluginInfo`] description for an OAuth provider plugin.
pub fn provider_catalog_info(signed_in: bool, summary: &str) -> PluginInfo {
    let description = if signed_in {
        format!("{summary}.")
    } else {
        format!("{summary} — sign in on the Models screen.")
    };
    PluginInfo {
        description,
        group: Group::App,
        ..Default::default()
    }
}

/// Default timeout for background live model-catalog syncs.
pub const MODEL_SYNC_TIMEOUT: Duration = Duration::from_secs(15);

/// Spawns a background live model-catalog sync and refreshes the UI when the
/// offered model list changes.
pub fn spawn_model_sync(provider: Arc<dyn Provider>, cx: ScopedHostCx) {
    let runtime = cx.runtime.clone();
    runtime.spawn(async move {
        if let Ok(true) = provider.sync_models(&[]).await {
            cx.refresh();
        }
    });
}

/// Runs a timeout-bounded live model fetch and updates `catalog` while checking
/// that `account_id` is still the active account when the fetch finishes.
pub async fn sync_account_models<FetchFut, ActiveFut, E>(
    catalog: &ModelCatalogCache,
    provider_name: &str,
    empty_error: &str,
    account_id: &str,
    fetch: FetchFut,
    is_still_active: impl FnOnce() -> ActiveFut,
) -> Result<bool, String>
where
    FetchFut: Future<Output = Result<Vec<ModelOption>, E>>,
    ActiveFut: Future<Output = bool>,
    E: std::fmt::Display,
{
    let live = tokio::time::timeout(MODEL_SYNC_TIMEOUT, fetch)
        .await
        .map_err(|_| format!("{provider_name} model sync timed out"))?
        .map_err(|e| format!("{provider_name} model sync failed: {e}"))?;
    if live.is_empty() {
        return Err(empty_error.to_owned());
    }
    let still_active = is_still_active().await;
    Ok(catalog.apply_synced(account_id, live, still_active))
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

/// A provider the person set up that cannot run now: why, in its own
/// words, and the models it offers once it can. The Models screen lists
/// them, off, with the reason; no run is fitted to one.
#[derive(Debug, Clone, PartialEq)]
pub struct NotReady {
    /// The provider as people read it: `Claude Code`.
    pub label: String,
    /// Why it cannot run: `Disabled`, or what was wrong with its CLI.
    pub reason: String,
    pub models: Vec<ModelOption>,
}

/// What runs reach models through.
pub trait Provider: Send + Sync {
    /// What runs use, as the picker's footer says it: `ChatGPT plan`.
    /// None while there is nothing to run on, such as signed out.
    fn label(&self) -> Option<String>;

    /// The client runs open their sessions with now; none while there is
    /// nothing to run on.
    fn llm(&self) -> Option<Arc<dyn Llm>>;

    /// External CLI agent backend for providers whose runtime owns the agent
    /// loop and tool execution (e.g. Claude Code, Antigravity CLI).
    ///
    /// Providers returning `Some(_)` do not need to return an [`Llm`] from
    /// [`Self::llm`]; runs targeting their models execute through this backend
    /// instead of heiko's in-process LLM + tool loop.
    fn external_agent(
        &self,
    ) -> Option<Arc<dyn heiko_agent::external::ExternalAgent>> {
        None
    }

    /// Whether this provider is ready to run models right now (either via an
    /// in-process [`Llm`] or an [`heiko_agent::external::ExternalAgent`]).
    fn is_ready(&self) -> bool {
        self.llm().is_some() || self.external_agent().is_some()
    }

    /// The models the picker offers now: none while signed out.
    fn models(&self) -> Vec<ModelOption>;

    /// Why a provider the person set up cannot run now, with the models
    /// it would offer: one turned off, or whose CLI cannot be run. None
    /// while it is ready, and for one that was never set up, such as
    /// signed out: that one offers nothing.
    fn not_ready(&self) -> Option<NotReady> {
        None
    }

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
        if !settings.model.is_empty()
            && self.providers().iter().any(|provider| {
                provider.is_ready()
                    && provider.owns_model(&settings.model)
                    && provider.llm().is_none()
            })
        {
            return Box::pin(std::future::ready(Err(LlmError {
                message: format!(
                    "model `{}` runs through an external CLI agent and does \
                     not support direct model requests",
                    settings.model
                ),
            })));
        }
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

impl heiko_agent::external::ExternalResolver for ProviderLlm {
    fn resolve(
        &self,
        model: &str,
    ) -> Option<Arc<dyn heiko_agent::external::ExternalAgent>> {
        let providers = self.providers();
        if !model.is_empty()
            && let Some(ext) = providers.iter().find_map(|provider| {
                let ext = provider.external_agent()?;
                provider.owns_model(model).then_some(ext)
            })
        {
            return Some(ext);
        }
        // Only fall back to an external provider if no in-process LLM provider
        // is ready (so native models never accidentally route to a CLI).
        if providers.iter().any(|provider| provider.llm().is_some()) {
            return None;
        }
        providers
            .into_iter()
            .find_map(|provider| provider.external_agent())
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

    struct FakeExternalOnlyProvider {
        tag: &'static str,
        model: &'static str,
    }

    impl Provider for FakeExternalOnlyProvider {
        fn label(&self) -> Option<String> {
            Some(self.tag.to_owned())
        }

        fn llm(&self) -> Option<Arc<dyn Llm>> {
            None
        }

        fn is_ready(&self) -> bool {
            true
        }

        fn models(&self) -> Vec<ModelOption> {
            vec![ModelOption {
                id: self.model.to_owned(),
                name: None,
                context: 128_000,
                reasoning: false,
                speeds: Vec::new(),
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
    fn provider_llm_does_not_fall_back_from_external_model_to_other_provider() {
        use futures_util::FutureExt as _;

        let gpt_in = Arc::new(AtomicBool::new(true));
        let mut fills = Fills::default();
        fills.declare(PROVIDER.name(), &["heiko-chatgpt", "heiko-antigravity"]);
        fills.filling("heiko-chatgpt", &[PROVIDER.name().to_owned()]);
        fills.fill(
            &PROVIDER,
            Arc::new(FakeProvider {
                tag: "chatgpt",
                model: "gpt-6-luna",
                signed_in: gpt_in,
            }) as Arc<dyn Provider>,
        );
        fills.filling("heiko-antigravity", &[PROVIDER.name().to_owned()]);
        fills.fill(
            &PROVIDER,
            Arc::new(FakeExternalOnlyProvider {
                tag: "antigravity",
                model: "antigravity/gemini-3-pro",
            }) as Arc<dyn Provider>,
        );

        let llm = ProviderLlm::new(Arc::new(Mutex::new(fills)));
        let err = llm
            .open(Settings {
                model: "antigravity/gemini-3-pro".to_owned(),
                ..Settings::default()
            })
            .now_or_never()
            .expect("ready immediately")
            .err()
            .expect("external model must not fall back to chatgpt");
        assert!(
            !err.message.starts_with("routed:chatgpt:"),
            "unexpectedly routed external model to chatgpt: {}",
            err.message
        );
        assert!(
            err.message.contains("external CLI agent"),
            "unexpected error: {}",
            err.message
        );
    }
}
