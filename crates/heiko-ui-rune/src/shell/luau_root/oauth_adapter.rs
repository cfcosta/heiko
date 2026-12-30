//! Unified computer-local OAuth account adapter for OpenRouter, Google AI
//! Ultra, and ChatGPT.
//!
//! Projects allowlisted account metadata and sign-in phase to the Luau client
//! while keeping attempt tracking, late-callback rejection, paste buffer
//! clearing, browser launch, pasted OAuth callbacks, and external links in a
//! single table-driven adapter parameterized by [`OAuthProvider`].

use std::{
    collections::BTreeMap,
    fmt::Debug,
    marker::PhantomData,
    sync::{Arc, Mutex},
};

/// Placement of an OAuth account surface (`setup` onboarding or `models` page).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Placement {
    Setup,
    Models,
}
use heiko_ui_plugin::client_surface::{bool_field, str_field};
use heiko_ui_state::{route::Route, setup::SetupStep};
use serde::Serialize;
use serde_json::{Value, json};

use super::{
    canonical_digest as digest,
    display_capped as capped,
    plugin_helpers::{
        catalog_plugin_data_raw,
        emit_plugin_act as emit_act,
        is_desktop_local,
    },
};
use crate::state::RuneShellState;

const SIGN_IN_STEP: &str = "sign-in";

const COMMON_SENSITIVE_TOKENS: &[&str] = &[
    "oauth2callback",
    "code=",
    "token=",
    "access_token",
    "api_key",
    "http://",
    "https://",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OAuthProviderKind {
    OpenRouter,
    Google,
    ChatGpt,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct OAuthExternalLink {
    pub(crate) label: &'static str,
    pub(crate) key: &'static str,
    pub(crate) url: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct OAuthProviderConfig {
    pub(crate) kind: OAuthProviderKind,
    pub(crate) plugin: &'static str,
    pub(super) display_name: &'static str,
    pub(crate) signin_slot: &'static str,
    pub(crate) slot_dom_key: &'static str,
    pub(crate) paste_input_id: &'static str,
    pub(crate) paste_buffer_key: &'static str,
    pub(crate) paste_placeholder: &'static str,
    pub(crate) open_browser_label: &'static str,
    pub(crate) open_browser_key: &'static str,
    pub(crate) open_browser_before_paste: bool,
    checks_phone_preview: bool,
    pub(crate) tracks_active_account: bool,
    default_account_label: &'static str,
    default_error_message: &'static str,
    extra_sensitive_tokens: &'static [&'static str],
}

pub(crate) trait OAuthProvider:
    Copy + Clone + Debug + Default + PartialEq + Eq + Send + 'static
{
    const CONFIG: &'static OAuthProviderConfig;

    fn tracker(trackers: &OAuthTrackers) -> &Arc<Mutex<ProviderTracker<Self>>>;
}

/// All computer-local OAuth sign-in trackers held by [`RuneShellState`].
#[derive(Clone, Default)]
pub(crate) struct OAuthTrackers {
    pub(crate) openrouter: Arc<Mutex<ProviderTracker<OpenRouter>>>,
    pub(crate) google: Arc<Mutex<ProviderTracker<Google>>>,
    pub(crate) chatgpt: Arc<Mutex<ProviderTracker<ChatGpt>>>,
}

impl OAuthTrackers {
    pub(crate) fn get<P: OAuthProvider>(
        &self,
    ) -> &Arc<Mutex<ProviderTracker<P>>> {
        P::tracker(self)
    }

    pub(crate) fn sync_all(state: &mut RuneShellState) {
        fn sync<P: OAuthProvider>(state: &mut RuneShellState) {
            let tracker_arc = Arc::clone(state.oauth_signins.get::<P>());
            let mut tracker = tracker_arc.lock().expect("oauth signin tracker");
            let index = ProviderIndex::<P>::capture(state, &tracker);
            tracker.sync(state, index.as_ref());
        }
        sync::<OpenRouter>(state);
        sync::<Google>(state);
        sync::<ChatGpt>(state);
    }
}

macro_rules! define_provider {
    ($name:ident, $cfg:ident, $field:ident) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        pub(crate) struct $name;

        impl OAuthProvider for $name {
            const CONFIG: &'static OAuthProviderConfig = &$cfg;

            fn tracker(
                trackers: &OAuthTrackers,
            ) -> &Arc<Mutex<ProviderTracker<Self>>> {
                &trackers.$field
            }
        }
    };
}

define_provider!(OpenRouter, OPENROUTER_CONFIG, openrouter);
define_provider!(Google, GOOGLE_CONFIG, google);
define_provider!(ChatGpt, CHATGPT_CONFIG, chatgpt);

pub(crate) const OPENROUTER_CONFIG: OAuthProviderConfig = OAuthProviderConfig {
    kind: OAuthProviderKind::OpenRouter,
    plugin: "heiko-openrouter",
    display_name: "OpenRouter",
    signin_slot: "native/openrouter-signin",
    slot_dom_key: "openrouter-signin-slot",
    paste_input_id: "openrouter-paste",
    paste_buffer_key: "openrouter-signin/paste",
    paste_placeholder: "Paste http://127.0.0.1:8788/oauth2callback?code=…",
    open_browser_label: "Open browser again",
    open_browser_key: "openrouter-open-browser",
    open_browser_before_paste: false,
    checks_phone_preview: false,
    tracks_active_account: false,
    default_account_label: "OpenRouter account",
    default_error_message: "OpenRouter sign-in did not finish. Try again.",
    extra_sensitive_tokens: &["sk-or-"],
};

pub(crate) const GOOGLE_CONFIG: OAuthProviderConfig = OAuthProviderConfig {
    kind: OAuthProviderKind::Google,
    plugin: "heiko-google",
    display_name: "Google AI Ultra",
    signin_slot: "native/google-signin",
    slot_dom_key: "google-signin-slot",
    paste_input_id: "google-paste",
    paste_buffer_key: "google-signin/paste",
    paste_placeholder: "Paste http://127.0.0.1:8787/oauth2callback?code=…",
    open_browser_label: "Open browser again",
    open_browser_key: "google-open-browser",
    open_browser_before_paste: false,
    checks_phone_preview: true,
    tracks_active_account: false,
    default_account_label: "Google account",
    default_error_message: "Google sign-in did not finish. Try again.",
    extra_sensitive_tokens: &[
        "ya29.",
        "1//",
        "gocspx-",
        "refresh_token",
        "client_secret",
        "dpop",
    ],
};

pub(crate) const CHATGPT_CONFIG: OAuthProviderConfig = OAuthProviderConfig {
    kind: OAuthProviderKind::ChatGpt,
    plugin: "heiko-chatgpt",
    display_name: "ChatGPT",
    signin_slot: "native/chatgpt-signin",
    slot_dom_key: "chatgpt-signin-slot",
    paste_input_id: "chatgpt-callback",
    paste_buffer_key: "chatgpt-signin/paste",
    paste_placeholder: "http://localhost:1455/auth/callback?…",
    open_browser_label: "Open the page again",
    open_browser_key: "chatgpt-open-browser",
    open_browser_before_paste: true,
    checks_phone_preview: false,
    tracks_active_account: true,
    default_account_label: "ChatGPT account",
    default_error_message: "ChatGPT sign-in did not finish. Try again.",
    extra_sensitive_tokens: &[
        "sk-",
        "auth/callback",
        "refresh_token",
        "id_token",
        "bearer ",
    ],
};

pub(crate) fn is_computer_local_oauth_plugin(
    state: &RuneShellState,
    plugin: &str,
) -> bool {
    [OPENROUTER_CONFIG, GOOGLE_CONFIG, CHATGPT_CONFIG]
        .iter()
        .any(|cfg| cfg.plugin == plugin && cfg.computer_local(state))
}

const OPENROUTER_MODELS_LINKS: &[OAuthExternalLink] = &[
    OAuthExternalLink {
        label: "Manage keys",
        key: "openrouter-manage-keys",
        url: heiko_ai::openrouter::KEYS_URL,
    },
    OAuthExternalLink {
        label: "Add credits",
        key: "openrouter-add-credits",
        url: heiko_ai::openrouter::CREDITS_URL,
    },
];

const GOOGLE_MODELS_LINKS: &[OAuthExternalLink] = &[OAuthExternalLink {
    label: "Manage connections",
    key: "google-manage-connections",
    url: heiko_ai::google::CONNECTIONS_URL,
}];

const CHATGPT_CONNECTED_LINKS: &[OAuthExternalLink] = &[OAuthExternalLink {
    label: "Manage usage",
    key: "chatgpt-manage-usage",
    url: heiko_ai::chatgpt::USAGE_SETTINGS_URL,
}];

const CHATGPT_NOT_ELIGIBLE_LINKS: &[OAuthExternalLink] = &[OAuthExternalLink {
    label: "Learn more",
    key: "chatgpt-plan-help",
    url: "https://help.openai.com",
}];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SignInPhase {
    Unconfigured,
    Idle,
    Waiting,
    Connected,
    PlanDisabled,
    NotEligible,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AccountState {
    Plan,
    PlanDisabled,
    SignedOut,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct AccountRow {
    pub(crate) id: String,
    pub(crate) label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) state: Option<AccountState>,
    pub(crate) active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) signed_in: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct View {
    pub(crate) placement: Placement,
    pub(crate) attempt: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) configured: Option<bool>,
    pub(crate) phase: SignInPhase,
    pub(crate) summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) active_account: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) ineligible_detail: Option<String>,
    pub(crate) accounts: Vec<AccountRow>,
    pub(crate) can_sign_in: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) can_retry_force_consent: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) can_enable_plan_use: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) can_reauth: Option<bool>,
    pub(crate) can_cancel: bool,
    pub(crate) can_sign_out: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) can_continue: Option<bool>,
    pub(crate) has_signin_slot: bool,
}

/// Mutually exclusive lifecycle phase of a single OAuth sign-in attempt.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum AttemptPhase {
    #[default]
    Idle,
    /// An in-flight attempt tagged with its monotonic attempt id.
    Active(u64),
    /// A cancelled/superseded waiting state whose digest is suppressed until it clears.
    Suppressed(String),
}

/// Native-only attempt anchor that drops late or wrong-provider callbacks
/// after cancel, retry, active-account switches, or provider/placement
/// switches.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct OAuthTracker {
    next_attempt: u64,
    phase: AttemptPhase,
    active_placement: Option<Placement>,
    active_account: Option<String>,
}

impl OAuthTracker {
    fn active_attempt(&self) -> Option<u64> {
        match self.phase {
            AttemptPhase::Active(id) => Some(id),
            AttemptPhase::Idle | AttemptPhase::Suppressed(_) => None,
        }
    }

    fn is_suppressed(&self, digest: &str) -> bool {
        matches!(&self.phase, AttemptPhase::Suppressed(d) if d == digest)
    }

    fn take_active(&mut self) -> Option<u64> {
        match std::mem::take(&mut self.phase) {
            AttemptPhase::Active(id) => Some(id),
            other => {
                self.phase = other;
                None
            }
        }
    }

    fn start_attempt(&mut self) {
        self.next_attempt = self.next_attempt.saturating_add(1);
        self.phase = AttemptPhase::Active(self.next_attempt);
    }

    fn attempt(&self) -> u64 {
        self.active_attempt().unwrap_or(self.next_attempt)
    }

    fn waiting_attempt(&self) -> u64 {
        self.active_attempt()
            .unwrap_or_else(|| self.next_attempt.saturating_add(1))
    }

    fn accepts_callback(
        &self,
        config: &OAuthProviderConfig,
        attempt: u64,
        active_account: Option<&str>,
    ) -> bool {
        self.active_attempt() == Some(attempt)
            && (!config.tracks_active_account
                || self.active_account.as_deref() == active_account)
    }

    fn sync_without_clearing(
        &mut self,
        config: &OAuthProviderConfig,
        next_placement: Option<Placement>,
        is_waiting: bool,
        waiting_digest: Option<&str>,
        next_account: Option<String>,
    ) -> bool {
        let mut clear = false;
        if self.active_placement != next_placement {
            if self.take_active().is_some() {
                self.next_attempt = self.next_attempt.saturating_add(1);
                clear = true;
            }
            self.phase = AttemptPhase::Idle;
            self.active_placement = next_placement;
            if config.tracks_active_account {
                self.active_account = next_account;
            }
        } else if config.tracks_active_account
            && self.active_account != next_account
        {
            let was_active = self.take_active().is_some();
            if was_active {
                self.next_attempt = self.next_attempt.saturating_add(1);
                clear = true;
                self.phase = waiting_digest
                    .map(|d| AttemptPhase::Suppressed(d.to_owned()))
                    .unwrap_or(AttemptPhase::Idle);
            }
            self.active_account = next_account;
            if was_active {
                return clear;
            }
        }

        if next_placement.is_none() {
            return clear;
        }

        if is_waiting {
            if self.active_attempt().is_none() {
                self.start_attempt();
            }
        } else {
            if self.take_active().is_some() {
                clear = true;
            }
            if waiting_digest.is_none() {
                self.phase = AttemptPhase::Idle;
            }
        }
        clear
    }

    fn cancel_active_attempt(
        &mut self,
        config: &OAuthProviderConfig,
        state: &mut RuneShellState,
        waiting_digest: Option<String>,
    ) {
        if self.take_active().is_some() {
            self.next_attempt = self.next_attempt.saturating_add(1);
        }
        self.phase = waiting_digest
            .map(AttemptPhase::Suppressed)
            .unwrap_or(AttemptPhase::Idle);
        config.clear_paste(state);
    }
}

/// Typed per-provider handle wrapping [`OAuthTracker`].
#[derive(Debug, Default)]
pub(crate) struct ProviderTracker<P: OAuthProvider> {
    pub(crate) inner: OAuthTracker,
    _provider: PhantomData<P>,
}

impl<P: OAuthProvider> ProviderTracker<P> {
    pub(crate) fn sync_without_clearing(
        &mut self,
        index: Option<&ProviderIndex<P>>,
    ) -> bool {
        self.inner.sync_without_clearing(
            P::CONFIG,
            index.map(|entry| entry.view.placement),
            index.is_some_and(|entry| entry.view.phase == SignInPhase::Waiting),
            index.and_then(|entry| entry.waiting_digest.as_deref()),
            index.and_then(|entry| entry.active_account_key.clone()),
        )
    }

    pub(crate) fn sync(
        &mut self,
        state: &mut RuneShellState,
        index: Option<&ProviderIndex<P>>,
    ) {
        if self.sync_without_clearing(index) {
            P::CONFIG.clear_paste(state);
        }
    }

    pub(crate) fn on_sign_in(
        &mut self,
        state: &mut RuneShellState,
        active_account: Option<String>,
    ) {
        self.inner.start_attempt();
        if P::CONFIG.tracks_active_account {
            self.inner.active_account = active_account;
        }
        P::CONFIG.clear_paste(state);
    }

    pub(crate) fn emit_cancel(
        &mut self,
        state: &mut RuneShellState,
        attempt: u64,
        waiting_digest: Option<String>,
    ) {
        if self.inner.active_attempt() != Some(attempt) {
            return;
        }
        self.inner
            .cancel_active_attempt(P::CONFIG, state, waiting_digest);
        P::CONFIG.emit_plugin_act(state, json!({ "do": "cancel" }));
    }

    pub(crate) fn on_switch(
        &mut self,
        state: &mut RuneShellState,
        target_account: Option<String>,
        waiting_digest: Option<String>,
    ) {
        if P::CONFIG.tracks_active_account {
            self.inner.active_account = target_account;
        }
        self.inner
            .cancel_active_attempt(P::CONFIG, state, waiting_digest);
    }

    pub(crate) fn on_sign_out(
        &mut self,
        state: &mut RuneShellState,
        waiting_digest: Option<String>,
    ) {
        self.inner
            .cancel_active_attempt(P::CONFIG, state, waiting_digest);
    }

    pub(crate) fn on_leave(&mut self, state: &mut RuneShellState) {
        self.inner.active_placement = None;
        self.inner.active_account = None;
        self.inner.cancel_active_attempt(P::CONFIG, state, None);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProviderIndex<P: OAuthProvider> {
    pub(crate) view: View,
    pub(crate) account_ids: BTreeMap<String, String>,
    pub(crate) active_account_key: Option<String>,
    waiting_url: Option<String>,
    pub(crate) waiting_digest: Option<String>,
    _provider: PhantomData<P>,
}

impl<P: OAuthProvider> ProviderIndex<P> {
    pub(crate) fn capture(
        state: &RuneShellState,
        tracker: &ProviderTracker<P>,
    ) -> Option<Self> {
        if !P::CONFIG.computer_local(state) {
            return None;
        }
        state.with_workspace(|workspace| {
            let placement = P::CONFIG.placement(workspace.route())?;
            let raw = catalog_plugin_data_raw(workspace, P::CONFIG.plugin);
            Some(project(P::CONFIG, placement, raw, &tracker.inner))
        })
    }

    pub(crate) fn external_links(&self) -> &'static [OAuthExternalLink] {
        match P::CONFIG.kind {
            OAuthProviderKind::OpenRouter
                if self.view.placement == Placement::Models
                    && self.view.can_sign_out =>
            {
                OPENROUTER_MODELS_LINKS
            }
            OAuthProviderKind::Google
                if self.view.placement == Placement::Models
                    && self.view.can_sign_out =>
            {
                GOOGLE_MODELS_LINKS
            }
            OAuthProviderKind::ChatGpt => match self.view.phase {
                SignInPhase::Connected => CHATGPT_CONNECTED_LINKS,
                SignInPhase::NotEligible => CHATGPT_NOT_ELIGIBLE_LINKS,
                _ => &[],
            },
            _ => &[],
        }
    }

    pub(crate) fn waiting_url(&self) -> Option<&str> {
        self.waiting_url.as_deref()
    }

    pub(crate) fn active_account_key(&self) -> Option<&str> {
        self.active_account_key.as_deref()
    }
}

impl OAuthProviderConfig {
    pub(crate) fn clear_paste(&self, state: &mut RuneShellState) {
        state.plugin_inputs.remove(self.paste_buffer_key);
    }

    pub(crate) fn computer_local(&self, state: &RuneShellState) -> bool {
        is_desktop_local(state, self.checks_phone_preview)
            && !state.with_workspace(|ws| {
                crate::plugins::is_plugin_disabled(
                    &ws.synced.catalog,
                    self.plugin,
                )
            })
    }

    fn placement(&self, route: &Route) -> Option<Placement> {
        match route {
            Route::Setup(SetupStep::Plugin(
                heiko_ui_state::setup::SetupPage { plugin, step, .. },
            )) if *plugin == self.plugin && *step == SIGN_IN_STEP => {
                Some(Placement::Setup)
            }
            Route::Models | Route::Accounts => Some(Placement::Models),
            _ => None,
        }
    }

    pub(crate) fn emit_plugin_act(
        &self,
        state: &mut RuneShellState,
        action: Value,
    ) {
        emit_act(state, self.plugin, action);
    }

    fn sanitize_field(
        &self,
        raw: &str,
        limit: usize,
        fallback: &str,
    ) -> String {
        let cleaned = capped(raw.trim(), limit);
        let lower = cleaned.to_ascii_lowercase();
        let sensitive = COMMON_SENSITIVE_TOKENS
            .iter()
            .chain(self.extra_sensitive_tokens)
            .any(|token| lower.contains(token));
        if cleaned.is_empty() || sensitive {
            fallback.to_owned()
        } else {
            cleaned
        }
    }

    fn sanitize_label(&self, raw: &str) -> String {
        self.sanitize_field(raw, 96, self.default_account_label)
    }
}

fn live_active_account_key(raw: Option<&Value>) -> Option<String> {
    raw?.get("accounts")?.as_array()?.iter().find_map(|entry| {
        entry.get("active")?.as_bool().filter(|&a| a)?;
        entry
            .get("id")?
            .as_str()
            .filter(|id| !id.trim().is_empty())
            .map(digest)
    })
}

pub(crate) fn submit_callback(
    config: &OAuthProviderConfig,
    state: &mut RuneShellState,
    tracker: &OAuthTracker,
    attempt: u64,
    expected_account: Option<&str>,
    url: &str,
) {
    config.clear_paste(state);
    if !config.computer_local(state)
        || !tracker.accepts_callback(config, attempt, expected_account)
    {
        return;
    }
    let (active_surface, live_account) = state.with_workspace(|ws| {
        let on_surface = config.placement(ws.route()).is_some();
        let live_account = config.tracks_active_account.then(|| {
            live_active_account_key(catalog_plugin_data_raw(ws, config.plugin))
        });
        (on_surface, live_account.flatten())
    });
    if !active_surface
        || (config.tracks_active_account
            && live_account.as_deref() != expected_account)
    {
        return;
    }
    let trimmed = url.trim();
    if !trimmed.is_empty() {
        config.emit_plugin_act(
            state,
            json!({ "do": "callback", "url": trimmed }),
        );
    }
}

pub(crate) fn can_accept_input<P: OAuthProvider>(
    state: &RuneShellState,
    tracker: &Mutex<ProviderTracker<P>>,
    attempt: u64,
    expected_account: Option<&str>,
) -> bool {
    P::CONFIG.computer_local(state)
        && tracker
            .lock()
            .expect("oauth tracker")
            .inner
            .accepts_callback(P::CONFIG, attempt, expected_account)
}

fn parse_account_state(raw: Option<&str>) -> AccountState {
    match raw {
        Some("Plan" | "plan") => AccountState::Plan,
        Some("PlanDisabled" | "plan_disabled") => AccountState::PlanDisabled,
        _ => AccountState::SignedOut,
    }
}

fn project<P: OAuthProvider>(
    config: &OAuthProviderConfig,
    placement: Placement,
    raw: Option<&Value>,
    tracker: &OAuthTracker,
) -> ProviderIndex<P> {
    let is_chatgpt = config.kind == OAuthProviderKind::ChatGpt;
    let is_google = config.kind == OAuthProviderKind::Google;
    let configured = raw.is_some_and(|v| bool_field(v, "configured"));
    let mut account_ids = BTreeMap::new();
    let mut accounts = Vec::new();
    let mut active_account_key = None;
    let mut active_account_label = None;
    let mut active_account_state = None;

    if let Some(list) = raw.and_then(|v| v.get("accounts")?.as_array()) {
        for entry in list {
            let Some(raw_id) =
                str_field(entry, "id").filter(|id| !id.trim().is_empty())
            else {
                continue;
            };
            let id = digest(raw_id);
            if account_ids.contains_key(&id) {
                continue;
            }
            let label = config.sanitize_label(
                str_field(entry, "label")
                    .unwrap_or(config.default_account_label),
            );
            let active = bool_field(entry, "active");
            account_ids.insert(id.clone(), raw_id.to_owned());

            let (detail, state, signed_in) = if is_chatgpt {
                let state = parse_account_state(str_field(entry, "state"));
                if active && active_account_key.is_none() {
                    active_account_key = Some(id.clone());
                    active_account_label = Some(label.clone());
                    active_account_state = Some(state);
                }
                (None, Some(state), None)
            } else {
                let signed_in = bool_field(entry, "signed_in");
                if active && signed_in && active_account_label.is_none() {
                    active_account_label = Some(label.clone());
                }
                let detail = (config.kind == OAuthProviderKind::OpenRouter)
                    .then(|| {
                        match (active, signed_in) {
                            (true, true) => "Active",
                            (false, true) => "Signed in",
                            (_, false) => "Signed out",
                        }
                        .to_owned()
                    });
                (detail, None, Some(signed_in))
            };
            accounts.push(AccountRow {
                id,
                label,
                detail,
                state,
                active,
                signed_in,
            });
        }
    }

    let sign_in = raw.and_then(|v| v.get("sign_in"));
    let sign_in_str = |k: &str| sign_in.and_then(|v| str_field(v, k));
    let raw_state = sign_in_str("state").unwrap_or("none");

    let mut waiting_url = None;
    let mut waiting_digest = None;
    let mut error = None;
    let mut ineligible_detail = None;
    let mut sign_in_account = None;

    let idle_or_active_phase = || match config.kind {
        OAuthProviderKind::OpenRouter => {
            if active_account_label.is_some() {
                SignInPhase::Connected
            } else {
                SignInPhase::Idle
            }
        }
        OAuthProviderKind::Google => {
            if active_account_label.is_some() {
                SignInPhase::Connected
            } else if configured {
                SignInPhase::Idle
            } else {
                SignInPhase::Unconfigured
            }
        }
        OAuthProviderKind::ChatGpt => match active_account_state {
            Some(AccountState::Plan) => SignInPhase::Connected,
            Some(AccountState::PlanDisabled) => SignInPhase::PlanDisabled,
            Some(AccountState::SignedOut) | None => SignInPhase::Idle,
        },
    };

    let phase = match raw_state {
        "waiting" => {
            let url = sign_in_str("url")
                .map(str::trim)
                .filter(|u| !u.is_empty())
                .map(str::to_owned);
            let digest_str = digest(("waiting", url.as_deref().unwrap_or("")));
            let suppressed = tracker.is_suppressed(&digest_str);
            waiting_digest = Some(digest_str);
            if suppressed {
                idle_or_active_phase()
            } else {
                waiting_url = url;
                SignInPhase::Waiting
            }
        }
        "connected" | "plan_disabled"
            if raw_state == "connected" || is_chatgpt =>
        {
            sign_in_account =
                sign_in_str("account").map(|r| config.sanitize_label(r));
            if is_chatgpt
                && placement == Placement::Models
                && active_account_state.is_some()
            {
                idle_or_active_phase()
            } else if raw_state == "plan_disabled" {
                SignInPhase::PlanDisabled
            } else {
                SignInPhase::Connected
            }
        }
        "not_eligible" if is_chatgpt => {
            sign_in_account =
                sign_in_str("account").map(|r| config.sanitize_label(r));
            ineligible_detail = sign_in_str("detail")
                .map(|r| config.sanitize_field(r, 240, ""))
                .filter(|d| !d.is_empty());
            SignInPhase::NotEligible
        }
        "failed" => {
            error = Some(config.sanitize_field(
                sign_in_str("error").unwrap_or(""),
                200,
                config.default_error_message,
            ));
            SignInPhase::Failed
        }
        _ => idle_or_active_phase(),
    };

    let attempt = if phase == SignInPhase::Waiting {
        tracker.waiting_attempt()
    } else {
        tracker.attempt()
    };

    let display_account = active_account_label
        .as_deref()
        .or(sign_in_account.as_deref());
    let summary = build_summary(
        config,
        placement,
        phase,
        display_account,
        active_account_state,
    );

    let can_cancel = phase == SignInPhase::Waiting;
    let can_sign_out = if is_chatgpt {
        placement == Placement::Models && active_account_key.is_some()
    } else {
        active_account_label.is_some()
    };
    let can_sign_in = match config.kind {
        OAuthProviderKind::OpenRouter => phase != SignInPhase::Waiting,
        OAuthProviderKind::Google => {
            configured
                && !matches!(
                    phase,
                    SignInPhase::Unconfigured | SignInPhase::Waiting
                )
                && !(placement == Placement::Setup
                    && phase == SignInPhase::Failed)
        }
        OAuthProviderKind::ChatGpt => match placement {
            Placement::Setup => matches!(
                phase,
                SignInPhase::Idle
                    | SignInPhase::Failed
                    | SignInPhase::PlanDisabled
                    | SignInPhase::NotEligible
            ),
            Placement::Models => phase != SignInPhase::Waiting,
        },
    };
    let has_signin_slot = if is_chatgpt {
        matches!(
            phase,
            SignInPhase::Waiting
                | SignInPhase::Connected
                | SignInPhase::NotEligible
        )
    } else {
        phase == SignInPhase::Waiting
            || (placement == Placement::Models && can_sign_out)
    };

    let view = View {
        placement,
        attempt,
        configured: is_google.then_some(configured),
        phase,
        summary,
        active_account: is_chatgpt
            .then(|| active_account_label.or(sign_in_account))
            .flatten(),
        error,
        ineligible_detail,
        accounts,
        can_sign_in,
        can_retry_force_consent: is_google
            .then_some(configured && phase == SignInPhase::Failed),
        can_enable_plan_use: is_chatgpt
            .then_some(phase == SignInPhase::PlanDisabled),
        can_reauth: is_chatgpt.then_some(
            placement == Placement::Models
                && phase == SignInPhase::Idle
                && active_account_state == Some(AccountState::SignedOut),
        ),
        can_cancel,
        can_sign_out,
        can_continue: is_chatgpt.then_some(
            placement == Placement::Setup && phase == SignInPhase::Connected,
        ),
        has_signin_slot,
    };

    ProviderIndex {
        view,
        account_ids,
        active_account_key,
        waiting_url,
        waiting_digest,
        _provider: PhantomData,
    }
}

fn with_optional_account(prefix: &str, account: Option<&str>) -> String {
    match account {
        Some(a) => format!("{prefix} ({a})."),
        None => format!("{prefix}."),
    }
}

fn build_summary(
    config: &OAuthProviderConfig,
    placement: Placement,
    phase: SignInPhase,
    display_account: Option<&str>,
    active_account_state: Option<AccountState>,
) -> String {
    let name = config.display_name;
    if placement == Placement::Models && phase == SignInPhase::Waiting {
        return format!("Waiting for {name} sign-in in your browser…");
    }
    match config.kind {
        OAuthProviderKind::OpenRouter | OAuthProviderKind::Google => {
            if placement == Placement::Models {
                return match (phase, display_account) {
                    (_, Some(a)) => format!("Runs use {name} ({a})"),
                    (SignInPhase::Failed, None) => {
                        format!("{name} sign-in failed.")
                    }
                    (SignInPhase::Unconfigured, None)
                        if config.kind == OAuthProviderKind::Google =>
                    {
                        "Coming soon — pending Google OAuth approval".to_owned()
                    }
                    _ => format!("Not signed in to {name}"),
                };
            }
            match (config.kind, phase) {
                (OAuthProviderKind::OpenRouter, SignInPhase::Idle) => {
                    "Sign in with OpenRouter in your browser to run Claude, \
                     Gemini, GPT, DeepSeek, and more through one account."
                        .to_owned()
                }
                (OAuthProviderKind::OpenRouter, SignInPhase::Waiting) => {
                    "Approve access on OpenRouter. If the redirect page does \
                     not load, copy its full URL and paste it below."
                        .to_owned()
                }
                (OAuthProviderKind::OpenRouter, SignInPhase::Connected) => {
                    with_optional_account(
                        "Runs can now use Claude, Gemini, GPT, and other \
                         models through OpenRouter",
                        display_account,
                    )
                }
                (OAuthProviderKind::OpenRouter, SignInPhase::Failed) => {
                    "Try signing in again, or check your OpenRouter account \
                     credits and keys."
                        .to_owned()
                }
                (OAuthProviderKind::Google, SignInPhase::Unconfigured) => {
                    "Coming soon — pending Google OAuth approval.".to_owned()
                }
                (OAuthProviderKind::Google, SignInPhase::Idle) => {
                    "Sign in with your Google AI Ultra account to run Gemini \
                     models on your plan."
                        .to_owned()
                }
                (OAuthProviderKind::Google, SignInPhase::Waiting) => {
                    "Approve Google AI Ultra access in the browser. If the \
                     redirect page does not load, copy its full URL and paste \
                     it below."
                        .to_owned()
                }
                (OAuthProviderKind::Google, SignInPhase::Connected) => {
                    with_optional_account(
                        "Runs can now use Gemini models on your Google AI \
                         Ultra plan",
                        display_account,
                    )
                }
                (OAuthProviderKind::Google, SignInPhase::Failed) => {
                    "Try signing in again, or check that your Google account \
                     is enabled for Google AI Ultra."
                        .to_owned()
                }
                _ => format!("Not signed in to {name}"),
            }
        }
        OAuthProviderKind::ChatGpt => {
            match (placement, phase, active_account_state) {
                (
                    Placement::Setup,
                    SignInPhase::Idle | SignInPhase::Failed,
                    _,
                ) => "Sign in with your ChatGPT Plus or Pro account in the \
                     browser."
                    .to_owned(),
                (Placement::Setup, SignInPhase::Waiting, _) => {
                    "A ChatGPT page just opened. Allow plan use there and this \
                     screen moves on by itself."
                        .to_owned()
                }
                (Placement::Setup, SignInPhase::Connected, _) => {
                    "Eligible usage in heiko now counts toward your plan. Pick \
                     the model runs start with on the Models screen; you can \
                     change it per run."
                        .to_owned()
                }
                (Placement::Setup, SignInPhase::PlanDisabled, _) => {
                    "You're signed in, but plan use wasn't allowed. heiko runs \
                     only on your ChatGPT plan, so it can't start a run \
                     without it."
                        .to_owned()
                }
                (Placement::Setup, SignInPhase::NotEligible, _) => {
                    "OpenAI says ChatGPT plan use isn't available for this \
                     account or workspace."
                        .to_owned()
                }
                (Placement::Models, SignInPhase::Connected, _) => {
                    "Runs use your ChatGPT plan".to_owned()
                }
                (Placement::Models, SignInPhase::PlanDisabled, _) => {
                    "Plan use isn't enabled. Enable it to run tasks.".to_owned()
                }
                (Placement::Models, SignInPhase::NotEligible, _) => {
                    "This account can't share its ChatGPT plan.".to_owned()
                }
                (Placement::Models, SignInPhase::Failed, _) => {
                    "ChatGPT sign-in did not finish.".to_owned()
                }
                (
                    Placement::Models,
                    SignInPhase::Idle,
                    Some(AccountState::SignedOut),
                ) => "Sign in again to run tasks.".to_owned(),
                _ => "Sign in to run on your ChatGPT plan.".to_owned(),
            }
        }
    }
}
