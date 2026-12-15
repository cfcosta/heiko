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
    sync::{Arc, Mutex, MutexGuard},
};

pub(crate) use heiko_ui_client::oauth_account::Placement;
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{Theme, Type, sp, text_style},
};
use heiko_ui_state::{route::Route, setup::SetupStep};
use rune::{El, TextEdit, col, edit_access, row, text_input};
use serde::Serialize;
use serde_json::{Value, json};

use super::{
    ContentFrame,
    canonical_digest as digest,
    display_capped as capped,
    plugin_helpers::{
        catalog_plugin_data_raw,
        emit_plugin_act as emit_act,
        is_desktop_local,
    },
};
use crate::state::{DesktopAction, RuneShellState};

/// Identifies which OAuth provider's projection rules apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OAuthProviderKind {
    OpenRouter,
    Google,
    ChatGpt,
}

/// Static button descriptor for external account-management links rendered
/// inside a provider's native sign-in slot.
#[derive(Clone, Copy, Debug)]
pub(crate) struct OAuthExternalLink {
    pub(crate) label: &'static str,
    pub(crate) key: &'static str,
    pub(crate) url: &'static str,
}

/// Provider-specific configuration parameterizing [`OAuthTracker`],
/// [`ProviderIndex`], and [`draw_signin_slot`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct OAuthProviderConfig {
    pub(crate) kind: OAuthProviderKind,
    pub(crate) plugin: &'static str,
    pub(crate) step: &'static str,
    pub(crate) signin_slot: &'static str,
    pub(crate) slot_dom_key: &'static str,
    pub(crate) paste_input_id: &'static str,
    pub(crate) paste_buffer_key: &'static str,
    pub(crate) paste_placeholder: &'static str,
    pub(crate) open_browser_label: &'static str,
    pub(crate) open_browser_key: &'static str,
    pub(crate) open_browser_before_paste: bool,
    pub(crate) checks_phone_preview: bool,
    pub(crate) tracks_active_account: bool,
    pub(crate) default_account_label: &'static str,
    pub(crate) default_error_message: &'static str,
    pub(crate) sensitive_tokens: &'static [&'static str],
}

/// Marker trait binding a zero-sized provider tag to its static
/// [`OAuthProviderConfig`].
pub(crate) trait OAuthProvider:
    Copy + Clone + Debug + Default + PartialEq + Eq + Send + 'static
{
    const CONFIG: &'static OAuthProviderConfig;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct OpenRouter;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Google;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ChatGpt;

impl OAuthProvider for OpenRouter {
    const CONFIG: &'static OAuthProviderConfig = &OPENROUTER_CONFIG;
}

impl OAuthProvider for Google {
    const CONFIG: &'static OAuthProviderConfig = &GOOGLE_CONFIG;
}

impl OAuthProvider for ChatGpt {
    const CONFIG: &'static OAuthProviderConfig = &CHATGPT_CONFIG;
}

pub(crate) const OPENROUTER_CONFIG: OAuthProviderConfig = OAuthProviderConfig {
    kind: OAuthProviderKind::OpenRouter,
    plugin: "heiko-openrouter",
    step: "sign-in",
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
    sensitive_tokens: &[
        "sk-or-",
        "oauth2callback",
        "code=",
        "token=",
        "access_token",
        "api_key",
        "http://",
        "https://",
    ],
};

pub(crate) const GOOGLE_CONFIG: OAuthProviderConfig = OAuthProviderConfig {
    kind: OAuthProviderKind::Google,
    plugin: "heiko-google",
    step: "sign-in",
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
    sensitive_tokens: &[
        "ya29.",
        "1//",
        "gocspx-",
        "oauth2callback",
        "code=",
        "token=",
        "access_token",
        "refresh_token",
        "client_secret",
        "api_key",
        "dpop",
        "http://",
        "https://",
    ],
};

pub(crate) const CHATGPT_CONFIG: OAuthProviderConfig = OAuthProviderConfig {
    kind: OAuthProviderKind::ChatGpt,
    plugin: "heiko-chatgpt",
    step: "sign-in",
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
    sensitive_tokens: &[
        "sk-",
        "auth/callback",
        "oauth2callback",
        "code=",
        "token=",
        "access_token",
        "refresh_token",
        "id_token",
        "api_key",
        "bearer ",
        "http://",
        "https://",
    ],
};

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

/// Native-only attempt anchor that drops late or wrong-provider callbacks
/// after cancel, retry, active-account switches, or provider/placement
/// switches.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct OAuthTracker {
    next_attempt: u64,
    active_attempt: Option<u64>,
    active_placement: Option<Placement>,
    active_account: Option<String>,
    suppressed_waiting: Option<String>,
}

impl OAuthTracker {
    fn attempt(&self) -> u64 {
        self.active_attempt.unwrap_or(self.next_attempt)
    }

    fn waiting_attempt(&self) -> u64 {
        self.active_attempt
            .unwrap_or_else(|| self.next_attempt.saturating_add(1))
    }

    fn accepts_callback(
        &self,
        config: &OAuthProviderConfig,
        attempt: u64,
        active_account: Option<&str>,
    ) -> bool {
        self.active_attempt == Some(attempt)
            && (!config.tracks_active_account
                || self.active_account.as_deref() == active_account)
    }

    fn is_suppressed(&self, waiting_digest: &str) -> bool {
        self.suppressed_waiting.as_deref() == Some(waiting_digest)
    }

    /// Synchronizes attempt/placement/account state from the latest projected
    /// index. Returns `true` when the caller should clear the paste buffer.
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
            if self.active_attempt.take().is_some() {
                self.next_attempt = self.next_attempt.saturating_add(1);
                clear = true;
            }
            self.suppressed_waiting = None;
            self.active_placement = next_placement;
            if config.tracks_active_account {
                self.active_account = next_account;
            }
        } else if config.tracks_active_account
            && self.active_account != next_account
        {
            let was_active = self.active_attempt.take().is_some();
            if was_active {
                self.next_attempt = self.next_attempt.saturating_add(1);
                clear = true;
                self.suppressed_waiting = waiting_digest.map(str::to_owned);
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
            if self.active_attempt.is_none() {
                self.next_attempt = self.next_attempt.saturating_add(1);
                self.active_attempt = Some(self.next_attempt);
            }
        } else {
            if waiting_digest.is_none() {
                self.suppressed_waiting = None;
            }
            if self.active_attempt.take().is_some() {
                clear = true;
            }
        }
        clear
    }

    fn on_sign_in(
        &mut self,
        config: &OAuthProviderConfig,
        state: &mut RuneShellState,
        active_account: Option<String>,
    ) -> u64 {
        self.next_attempt = self.next_attempt.saturating_add(1);
        self.active_attempt = Some(self.next_attempt);
        if config.tracks_active_account {
            self.active_account = active_account;
        }
        self.suppressed_waiting = None;
        config.clear_paste(state);
        self.next_attempt
    }

    fn on_cancel(
        &mut self,
        config: &OAuthProviderConfig,
        state: &mut RuneShellState,
        attempt: u64,
        waiting_digest: Option<String>,
    ) -> bool {
        if self.active_attempt != Some(attempt) {
            return false;
        }
        self.active_attempt = None;
        self.next_attempt = self.next_attempt.saturating_add(1);
        self.suppressed_waiting = waiting_digest;
        config.clear_paste(state);
        true
    }

    fn cancel_active_attempt(
        &mut self,
        config: &OAuthProviderConfig,
        state: &mut RuneShellState,
        waiting_digest: Option<String>,
    ) {
        if self.active_attempt.take().is_some() {
            self.next_attempt = self.next_attempt.saturating_add(1);
        }
        self.suppressed_waiting = waiting_digest;
        config.clear_paste(state);
    }

    fn on_switch(
        &mut self,
        config: &OAuthProviderConfig,
        state: &mut RuneShellState,
        target_account: Option<String>,
        waiting_digest: Option<String>,
    ) {
        if config.tracks_active_account {
            self.active_account = target_account;
        }
        self.cancel_active_attempt(config, state, waiting_digest);
    }

    fn on_sign_out(
        &mut self,
        config: &OAuthProviderConfig,
        state: &mut RuneShellState,
        waiting_digest: Option<String>,
    ) {
        self.cancel_active_attempt(config, state, waiting_digest);
    }

    fn on_leave(
        &mut self,
        config: &OAuthProviderConfig,
        state: &mut RuneShellState,
    ) {
        self.active_placement = None;
        self.active_account = None;
        self.cancel_active_attempt(config, state, None);
    }
}

/// Typed per-provider handle wrapping a shared [`OAuthTracker`].
#[derive(Debug)]
pub(crate) struct ProviderTracker<P: OAuthProvider> {
    inner: Arc<Mutex<OAuthTracker>>,
    _provider: PhantomData<P>,
}

impl<P: OAuthProvider> Default for ProviderTracker<P> {
    fn default() -> Self {
        Self {
            inner: Arc::default(),
            _provider: PhantomData,
        }
    }
}

impl<P: OAuthProvider> ProviderTracker<P> {
    pub(crate) fn lock(&self) -> MutexGuard<'_, OAuthTracker> {
        self.inner.lock().expect("oauth tracker")
    }

    pub(crate) fn sync_without_clearing(
        &mut self,
        index: Option<&ProviderIndex<P>>,
    ) -> bool {
        self.lock().sync_without_clearing(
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
    ) -> u64 {
        self.lock().on_sign_in(P::CONFIG, state, active_account)
    }

    pub(crate) fn on_switch(
        &mut self,
        state: &mut RuneShellState,
        target_account: Option<String>,
        waiting_digest: Option<String>,
    ) {
        self.lock()
            .on_switch(P::CONFIG, state, target_account, waiting_digest);
    }

    pub(crate) fn on_sign_out(
        &mut self,
        state: &mut RuneShellState,
        waiting_digest: Option<String>,
    ) {
        self.lock().on_sign_out(P::CONFIG, state, waiting_digest);
    }

    pub(crate) fn on_leave(&mut self, state: &mut RuneShellState) {
        self.lock().on_leave(P::CONFIG, state);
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
            Some(project(P::CONFIG, placement, raw, tracker))
        })
    }

    pub(crate) fn draw(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        tracker: &Arc<Mutex<ProviderTracker<P>>>,
    ) -> Option<El> {
        let inner = Arc::clone(&tracker.lock().expect("oauth tracker").inner);
        let external_links = match P::CONFIG.kind {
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
        };
        draw_signin_slot(
            P::CONFIG,
            state,
            frame,
            &inner,
            &self.view,
            self.waiting_url.as_deref(),
            self.active_account_key.as_deref(),
            external_links,
        )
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
            Route::Setup(SetupStep::Plugin { plugin, step })
                if *plugin == self.plugin && *step == self.step =>
            {
                Some(Placement::Setup)
            }
            Route::Models => Some(Placement::Models),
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

    pub(crate) fn emit_cancel(
        &self,
        state: &mut RuneShellState,
        tracker: &mut OAuthTracker,
        attempt: u64,
        waiting_digest: Option<String>,
    ) {
        if tracker.on_cancel(self, state, attempt, waiting_digest) {
            self.emit_plugin_act(state, json!({ "do": "cancel" }));
        }
    }

    fn contains_sensitive_material(&self, text: &str) -> bool {
        let lower = text.to_ascii_lowercase();
        self.sensitive_tokens
            .iter()
            .any(|token| lower.contains(token))
    }

    fn sanitize_field(
        &self,
        raw: &str,
        limit: usize,
        fallback: &str,
    ) -> String {
        let cleaned = capped(raw.trim(), limit);
        if cleaned.is_empty() || self.contains_sensitive_material(&cleaned) {
            fallback.to_owned()
        } else {
            cleaned
        }
    }

    fn sanitize_label(&self, raw: &str) -> String {
        self.sanitize_field(raw, 96, self.default_account_label)
    }

    fn sanitize_error(&self, raw: &str) -> String {
        self.sanitize_field(raw, 200, self.default_error_message)
    }

    fn sanitize_detail(&self, raw: &str) -> String {
        self.sanitize_field(raw, 240, "")
    }
}

fn live_active_account_key(raw: Option<&Value>) -> Option<String> {
    raw.and_then(|value| value.get("accounts"))
        .and_then(Value::as_array)
        .and_then(|list| {
            list.iter().find_map(|entry| {
                let active = entry
                    .get("active")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if !active {
                    return None;
                }
                entry
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.trim().is_empty())
                    .map(digest)
            })
        })
}

/// Validates and dispatches a pasted OAuth callback against
/// `(attempt[, expected_account])`. Returns `true` only when the attempt is
/// still active on a computer-local surface for this provider.
fn submit_callback(
    config: &OAuthProviderConfig,
    state: &mut RuneShellState,
    tracker: &mut OAuthTracker,
    attempt: u64,
    expected_account: Option<&str>,
    url: &str,
) -> bool {
    config.clear_paste(state);
    if !config.computer_local(state)
        || !tracker.accepts_callback(config, attempt, expected_account)
    {
        return false;
    }
    let (active_surface, live_account) = state.with_workspace(|ws| {
        let on_surface = config.placement(ws.route()).is_some();
        let live_account = if config.tracks_active_account {
            live_active_account_key(catalog_plugin_data_raw(ws, config.plugin))
        } else {
            None
        };
        (on_surface, live_account)
    });
    if !active_surface {
        return false;
    }
    if config.tracks_active_account
        && live_account.as_deref() != expected_account
    {
        return false;
    }
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return false;
    }
    config.emit_plugin_act(state, json!({ "do": "callback", "url": trimmed }));
    true
}

#[allow(clippy::too_many_arguments)]
fn draw_signin_slot(
    config: &'static OAuthProviderConfig,
    state: &RuneShellState,
    frame: &ContentFrame<'_>,
    tracker: &Arc<Mutex<OAuthTracker>>,
    view: &View,
    waiting_url: Option<&str>,
    expected_account: Option<&str>,
    external_links: &[OAuthExternalLink],
) -> Option<El> {
    if !view.has_signin_slot || !config.computer_local(state) {
        return None;
    }
    let t = Theme::heiko();
    let sz = if frame.layout.is_phone() {
        BtnSize::Touch
    } else {
        BtnSize::Small
    };
    let mut children: Vec<El> = Vec::new();

    if view.phase == SignInPhase::Waiting {
        let attempt = view.attempt;
        let expected_account = expected_account.map(str::to_owned);
        let fallback = TextEdit::new("").secure();
        let edit_ref = state
            .plugin_inputs
            .get(config.paste_buffer_key)
            .unwrap_or(&fallback);
        let tracker_for_edit = Arc::clone(tracker);
        let tracker_for_submit = Arc::clone(tracker);
        let account_for_edit = expected_account.clone();
        let account_for_submit = expected_account.clone();

        let paste = text_input(edit_ref, text_style(Type::BODY))
            .key(config.paste_input_id)
            .color(t.text)
            .placeholder(config.paste_placeholder, t.dim)
            .w_full()
            .min_w(0.0)
            .single_line()
            .on_edit(edit_access(move |s: &mut RuneShellState| {
                let allowed = config.computer_local(s)
                    && tracker_for_edit
                        .lock()
                        .expect("oauth tracker")
                        .accepts_callback(
                            config,
                            attempt,
                            account_for_edit.as_deref(),
                        );
                if !allowed {
                    return s.client_editors.ignore();
                }
                s.plugin_inputs
                    .entry(config.paste_buffer_key.to_owned())
                    .or_insert_with(|| TextEdit::new("").secure())
            }))
            .on_submit(move |s: &mut RuneShellState, _tx| {
                let submitted = s
                    .plugin_inputs
                    .get(config.paste_buffer_key)
                    .map(|edit| edit.text.clone())
                    .unwrap_or_default();
                let mut guard =
                    tracker_for_submit.lock().expect("oauth tracker");
                let _ = submit_callback(
                    config,
                    s,
                    &mut guard,
                    attempt,
                    account_for_submit.as_deref(),
                    &submitted,
                );
            });

        let open_btn = waiting_url.map(|url| {
            let url = url.to_owned();
            let tracker_for_open = Arc::clone(tracker);
            let account_for_open = expected_account;
            pieces::btn(config.open_browser_label, BtnKind::Secondary, sz, &t)
                .key(config.open_browser_key)
                .on_press(move |s: &mut RuneShellState| {
                    let allowed = config.computer_local(s)
                        && tracker_for_open
                            .lock()
                            .expect("oauth tracker")
                            .accepts_callback(
                                config,
                                attempt,
                                account_for_open.as_deref(),
                            );
                    if allowed {
                        s.push_desktop_action(DesktopAction::OpenUrl(
                            url.clone(),
                        ));
                    }
                })
        });

        if config.open_browser_before_paste {
            if let Some(btn) = open_btn {
                children.push(btn);
            }
            children.push(paste);
        } else {
            children.push(paste);
            if let Some(btn) = open_btn {
                children.push(btn);
            }
        }
    }

    if !external_links.is_empty() {
        let mut buttons: Vec<El> = external_links
            .iter()
            .map(|link| {
                let url = link.url;
                pieces::btn(link.label, BtnKind::Secondary, sz, &t)
                    .key(link.key)
                    .on_press(move |s: &mut RuneShellState| {
                        if config.computer_local(s) {
                            s.push_desktop_action(DesktopAction::OpenUrl(
                                url.to_owned(),
                            ));
                        }
                    })
            })
            .collect();
        if buttons.len() == 1 {
            children.push(buttons.pop().expect("single external link button"));
        } else {
            children.push(row().gap(sp(1.0)).children(buttons));
        }
    }

    (!children.is_empty()).then(|| {
        col()
            .key(config.slot_dom_key)
            .w_full()
            .min_w(0.0)
            .gap(sp(1.0))
            .children(children)
    })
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
    tracker: &ProviderTracker<P>,
) -> ProviderIndex<P> {
    let configured = raw
        .and_then(|value| value.get("configured"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let mut account_ids = BTreeMap::new();
    let mut accounts = Vec::new();
    let mut active_account_key: Option<String> = None;
    let mut active_account_label: Option<String> = None;
    let mut active_account_state: Option<AccountState> = None;

    if let Some(list) = raw
        .and_then(|value| value.get("accounts"))
        .and_then(Value::as_array)
    {
        for entry in list {
            let Some(raw_id) = entry
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.trim().is_empty())
            else {
                continue;
            };
            let raw_label = entry
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or(config.default_account_label);
            let label = config.sanitize_label(raw_label);
            let active = entry
                .get("active")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let id = digest(raw_id);
            if account_ids.contains_key(&id) {
                continue;
            }
            account_ids.insert(id.clone(), raw_id.to_owned());

            match config.kind {
                OAuthProviderKind::ChatGpt => {
                    let state = parse_account_state(
                        entry.get("state").and_then(Value::as_str),
                    );
                    if active && active_account_key.is_none() {
                        active_account_key = Some(id.clone());
                        active_account_label = Some(label.clone());
                        active_account_state = Some(state);
                    }
                    accounts.push(AccountRow {
                        id,
                        label,
                        detail: None,
                        state: Some(state),
                        active,
                        signed_in: None,
                    });
                }
                OAuthProviderKind::OpenRouter | OAuthProviderKind::Google => {
                    let signed_in = entry
                        .get("signed_in")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if active && signed_in && active_account_label.is_none() {
                        active_account_label = Some(label.clone());
                    }
                    let detail = (config.kind == OAuthProviderKind::OpenRouter)
                        .then(|| {
                            if active && signed_in {
                                "Active".to_owned()
                            } else if signed_in {
                                "Signed in".to_owned()
                            } else {
                                "Signed out".to_owned()
                            }
                        });
                    accounts.push(AccountRow {
                        id,
                        label,
                        detail,
                        state: None,
                        active,
                        signed_in: Some(signed_in),
                    });
                }
            }
        }
    }

    let sign_in = raw.and_then(|value| value.get("sign_in"));
    let raw_state = sign_in
        .and_then(|value| value.get("state"))
        .and_then(Value::as_str)
        .unwrap_or("none");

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

    let guard = tracker.lock();
    let phase = match raw_state {
        "waiting" => {
            let url = sign_in
                .and_then(|value| value.get("url"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|url| !url.is_empty())
                .map(str::to_owned);
            let digest_str = digest(("waiting", url.as_deref().unwrap_or("")));
            let suppressed = guard.is_suppressed(&digest_str);
            waiting_digest = Some(digest_str);
            if suppressed {
                idle_or_active_phase()
            } else {
                waiting_url = url;
                SignInPhase::Waiting
            }
        }
        "connected" => {
            sign_in_account = sign_in
                .and_then(|value| value.get("account"))
                .and_then(Value::as_str)
                .map(|raw| config.sanitize_label(raw));
            if config.kind == OAuthProviderKind::ChatGpt
                && placement == Placement::Models
                && active_account_state.is_some()
            {
                idle_or_active_phase()
            } else {
                SignInPhase::Connected
            }
        }
        "plan_disabled" if config.kind == OAuthProviderKind::ChatGpt => {
            sign_in_account = sign_in
                .and_then(|value| value.get("account"))
                .and_then(Value::as_str)
                .map(|raw| config.sanitize_label(raw));
            if placement == Placement::Models && active_account_state.is_some()
            {
                idle_or_active_phase()
            } else {
                SignInPhase::PlanDisabled
            }
        }
        "not_eligible" if config.kind == OAuthProviderKind::ChatGpt => {
            sign_in_account = sign_in
                .and_then(|value| value.get("account"))
                .and_then(Value::as_str)
                .map(|raw| config.sanitize_label(raw));
            ineligible_detail = sign_in
                .and_then(|value| value.get("detail"))
                .and_then(Value::as_str)
                .map(|raw| config.sanitize_detail(raw))
                .filter(|detail| !detail.is_empty());
            SignInPhase::NotEligible
        }
        "failed" => {
            error = Some(
                config.sanitize_error(
                    sign_in
                        .and_then(|value| value.get("error"))
                        .and_then(Value::as_str)
                        .unwrap_or(""),
                ),
            );
            SignInPhase::Failed
        }
        _ => idle_or_active_phase(),
    };

    let attempt = match phase {
        SignInPhase::Waiting => guard.waiting_attempt(),
        _ => guard.attempt(),
    };
    drop(guard);

    let display_account = active_account_label
        .as_deref()
        .or(sign_in_account.as_deref());
    let summary = build_summary(
        config.kind,
        placement,
        phase,
        display_account,
        active_account_state,
    );

    let is_chatgpt = config.kind == OAuthProviderKind::ChatGpt;
    let is_google = config.kind == OAuthProviderKind::Google;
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

fn build_summary(
    kind: OAuthProviderKind,
    placement: Placement,
    phase: SignInPhase,
    display_account: Option<&str>,
    active_account_state: Option<AccountState>,
) -> String {
    match kind {
        OAuthProviderKind::OpenRouter => match (
            placement,
            phase,
            display_account,
        ) {
            (Placement::Setup, SignInPhase::Idle, _) => {
                "Sign in with OpenRouter in your browser to run Claude, \
                 Gemini, GPT, DeepSeek, and more through one account."
                    .to_owned()
            }
            (Placement::Setup, SignInPhase::Waiting, _) => {
                "Approve access on OpenRouter. If the redirect page does not \
                 load, copy its full URL and paste it below."
                    .to_owned()
            }
            (Placement::Setup, SignInPhase::Connected, Some(account)) => {
                format!(
                    "Runs can now use Claude, Gemini, GPT, and other models \
                     through OpenRouter ({account})."
                )
            }
            (Placement::Setup, SignInPhase::Connected, None) => {
                "Runs can now use Claude, Gemini, GPT, and other models \
                 through OpenRouter."
                    .to_owned()
            }
            (Placement::Setup, SignInPhase::Failed, _) => {
                "Try signing in again, or check your OpenRouter account \
                 credits and keys."
                    .to_owned()
            }
            (Placement::Models, SignInPhase::Waiting, _) => {
                "Waiting for OpenRouter sign-in in your browser…".to_owned()
            }
            (Placement::Models, _, Some(account)) => {
                format!("Runs use OpenRouter ({account})")
            }
            (Placement::Models, SignInPhase::Failed, None) => {
                "OpenRouter sign-in failed.".to_owned()
            }
            _ => "Not signed in to OpenRouter".to_owned(),
        },
        OAuthProviderKind::Google => match (placement, phase, display_account) {
            (Placement::Setup, SignInPhase::Unconfigured, _) => {
                "Coming soon — pending Google OAuth approval.".to_owned()
            }
            (Placement::Setup, SignInPhase::Idle, _) => {
                "Sign in with your Google AI Ultra account to run Gemini \
                 models on your plan."
                    .to_owned()
            }
            (Placement::Setup, SignInPhase::Waiting, _) => {
                "Approve Google AI Ultra access in the browser. If the \
                 redirect page does not load, copy its full URL and paste it \
                 below."
                    .to_owned()
            }
            (Placement::Setup, SignInPhase::Connected, Some(account)) => {
                format!(
                    "Runs can now use Gemini models on your Google AI Ultra \
                     plan ({account})."
                )
            }
            (Placement::Setup, SignInPhase::Connected, None) => {
                "Runs can now use Gemini models on your Google AI Ultra plan."
                    .to_owned()
            }
            (Placement::Setup, SignInPhase::Failed, _) => {
                "Try signing in again, or check that your Google account is \
                 enabled for Google AI Ultra."
                    .to_owned()
            }
            (Placement::Models, SignInPhase::Waiting, _) => {
                "Waiting for Google AI Ultra sign-in in your browser…"
                    .to_owned()
            }
            (Placement::Models, _, Some(account)) => {
                format!("Runs use Google AI Ultra ({account})")
            }
            (Placement::Models, SignInPhase::Failed, None) => {
                "Google AI Ultra sign-in failed.".to_owned()
            }
            (Placement::Models, SignInPhase::Unconfigured, None) => {
                "Coming soon — pending Google OAuth approval".to_owned()
            }
            _ => "Not signed in to Google AI Ultra".to_owned(),
        },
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
                (Placement::Models, SignInPhase::Waiting, _) => {
                    "Waiting for ChatGPT sign-in in your browser…".to_owned()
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
