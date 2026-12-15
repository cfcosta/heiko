#![allow(dead_code)]

//! Shared computer-local OAuth account adapter primitives for
//! `openrouter_account`, `google_account`, and `chatgpt_account`.
//!
//! Keeps attempt tracking, late-callback rejection, paste buffer clearing,
//! plugin action dispatch, and the trusted native sign-in slot in one place
//! while letting each provider supply its own view projection and extra
//! actions.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{Theme, Type, sp, text_style},
};
use heiko_ui_state::{
    route::Route,
    setup::SetupStep,
    workspace::WorkspaceEvent,
};
use rune::{El, TextEdit, col, edit_access, row, text_input};
use serde_json::{Value, json};

use super::{
    ContentFrame,
    canonical_digest as digest,
    display_capped as capped,
};
use crate::state::{DesktopAction, RuneShellState};

/// Static button descriptor for external account-management links rendered
/// inside a provider's native sign-in slot.
#[derive(Clone, Copy, Debug)]
pub(super) struct OAuthExternalLink {
    pub(super) label: &'static str,
    pub(super) key: &'static str,
    pub(super) url: &'static str,
}

/// Provider-specific configuration parameterizing [`OAuthTracker`],
/// [`OAuthAccountAdapter`], and [`draw_signin_slot`].
#[derive(Clone, Copy, Debug)]
pub(super) struct OAuthProviderConfig {
    pub(super) plugin: &'static str,
    pub(super) step: &'static str,
    pub(super) signin_slot: &'static str,
    pub(super) slot_dom_key: &'static str,
    pub(super) paste_input_id: &'static str,
    pub(super) paste_buffer_key: &'static str,
    pub(super) paste_placeholder: &'static str,
    pub(super) open_browser_label: &'static str,
    pub(super) open_browser_key: &'static str,
    pub(super) open_browser_before_paste: bool,
    pub(super) checks_phone_preview: bool,
    pub(super) tracks_active_account: bool,
    pub(super) default_account_label: &'static str,
    pub(super) default_error_message: &'static str,
    pub(super) sensitive_tokens: &'static [&'static str],
}

/// Native-only attempt anchor that drops late or wrong-provider callbacks
/// after cancel, retry, active-account switches, or provider/placement
/// switches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OAuthTracker<P> {
    next_attempt: u64,
    active_attempt: Option<u64>,
    active_placement: Option<P>,
    active_account: Option<String>,
    suppressed_waiting: Option<String>,
}

impl<P> Default for OAuthTracker<P> {
    fn default() -> Self {
        Self::new()
    }
}

impl<P> OAuthTracker<P> {
    pub(super) fn new() -> Self {
        Self {
            next_attempt: 0,
            active_attempt: None,
            active_placement: None,
            active_account: None,
            suppressed_waiting: None,
        }
    }

    pub(super) fn attempt(&self) -> u64 {
        self.active_attempt.unwrap_or(self.next_attempt)
    }

    pub(super) fn waiting_attempt(&self) -> u64 {
        self.active_attempt
            .unwrap_or_else(|| self.next_attempt.saturating_add(1))
    }

    pub(super) fn active_account(&self) -> Option<&str> {
        self.active_account.as_deref()
    }

    pub(super) fn accepts_callback(
        &self,
        config: &OAuthProviderConfig,
        provider: &str,
        attempt: u64,
        active_account: Option<&str>,
    ) -> bool {
        provider == config.plugin
            && self.active_attempt == Some(attempt)
            && (!config.tracks_active_account
                || self.active_account.as_deref() == active_account)
    }

    pub(super) fn is_suppressed(&self, waiting_digest: &str) -> bool {
        self.suppressed_waiting.as_deref() == Some(waiting_digest)
    }
}

impl<P: Copy + PartialEq + Eq> OAuthTracker<P> {
    /// Synchronizes attempt/placement/account state from the latest projected
    /// index. Returns `true` when the caller should clear the paste buffer.
    pub(super) fn sync_without_clearing(
        &mut self,
        config: &OAuthProviderConfig,
        next_placement: Option<P>,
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

    pub(super) fn sync(
        &mut self,
        config: &OAuthProviderConfig,
        state: &mut RuneShellState,
        next_placement: Option<P>,
        is_waiting: bool,
        waiting_digest: Option<&str>,
        next_account: Option<String>,
    ) {
        if self.sync_without_clearing(
            config,
            next_placement,
            is_waiting,
            waiting_digest,
            next_account,
        ) {
            clear_paste(config, state);
        }
    }

    pub(super) fn on_sign_in(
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
        clear_paste(config, state);
        self.next_attempt
    }

    pub(super) fn on_cancel(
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
        clear_paste(config, state);
        true
    }

    pub(super) fn on_switch(
        &mut self,
        config: &OAuthProviderConfig,
        state: &mut RuneShellState,
        target_account: Option<String>,
        waiting_digest: Option<String>,
    ) {
        if self.active_attempt.take().is_some() {
            self.next_attempt = self.next_attempt.saturating_add(1);
        }
        if config.tracks_active_account {
            self.active_account = target_account;
        }
        self.suppressed_waiting = waiting_digest;
        clear_paste(config, state);
    }

    pub(super) fn on_sign_out(
        &mut self,
        config: &OAuthProviderConfig,
        state: &mut RuneShellState,
        waiting_digest: Option<String>,
    ) {
        if self.active_attempt.take().is_some() {
            self.next_attempt = self.next_attempt.saturating_add(1);
        }
        self.suppressed_waiting = waiting_digest;
        clear_paste(config, state);
    }

    pub(super) fn on_leave(
        &mut self,
        config: &OAuthProviderConfig,
        state: &mut RuneShellState,
    ) {
        if self.active_attempt.take().is_some() {
            self.next_attempt = self.next_attempt.saturating_add(1);
        }
        self.active_placement = None;
        self.active_account = None;
        self.suppressed_waiting = None;
        clear_paste(config, state);
    }
}

/// Thin wrapper binding a static [`OAuthProviderConfig`] to the shared
/// lifecycle, dispatch, sanitization, and slot-drawing helpers.
#[derive(Clone, Copy, Debug)]
pub(super) struct OAuthAccountAdapter {
    pub(super) config: &'static OAuthProviderConfig,
}

impl OAuthAccountAdapter {
    pub(super) const fn new(config: &'static OAuthProviderConfig) -> Self {
        Self { config }
    }

    pub(super) fn clear_paste(&self, state: &mut RuneShellState) {
        clear_paste(self.config, state);
    }

    pub(super) fn computer_local(&self, state: &RuneShellState) -> bool {
        computer_local(self.config, state)
    }

    pub(super) fn placement<P>(
        &self,
        route: &Route,
        setup: P,
        models: P,
    ) -> Option<P> {
        route_placement(self.config, route, setup, models)
    }

    pub(super) fn emit_plugin_act(
        &self,
        state: &mut RuneShellState,
        action: Value,
    ) {
        emit_plugin_act(self.config, state, action);
    }

    pub(super) fn submit_callback<P: Copy + PartialEq + Eq>(
        &self,
        state: &mut RuneShellState,
        tracker: &mut OAuthTracker<P>,
        provider: &str,
        attempt: u64,
        expected_account: Option<&str>,
        url: &str,
    ) -> bool {
        submit_callback(
            self.config,
            state,
            tracker,
            provider,
            attempt,
            expected_account,
            url,
        )
    }

    pub(super) fn draw_signin_slot<
        P: Copy + PartialEq + Eq + Send + 'static,
    >(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        tracker: &Arc<Mutex<OAuthTracker<P>>>,
        params: &SignInSlotParams<'_>,
    ) -> Option<El> {
        draw_signin_slot(self.config, state, frame, tracker, params)
    }

    pub(super) fn sanitize_label(&self, raw: &str) -> String {
        sanitize_label(self.config, raw)
    }

    pub(super) fn sanitize_error(&self, raw: &str) -> String {
        sanitize_error(self.config, raw)
    }

    pub(super) fn sanitize_detail(&self, raw: &str) -> String {
        sanitize_detail(self.config, raw)
    }
}

pub(super) fn clear_paste(
    config: &OAuthProviderConfig,
    state: &mut RuneShellState,
) {
    state.plugin_inputs.remove(config.paste_buffer_key);
}

pub(super) fn computer_local(
    config: &OAuthProviderConfig,
    state: &RuneShellState,
) -> bool {
    (!config.checks_phone_preview || !state.phone_preview)
        && !cfg!(any(target_os = "android", target_os = "ios"))
        && state.client_scope.is_none()
        && state.remote_page_connection().is_none()
        && !state
            .plugins
            .iter()
            .any(|plugin| plugin.name == config.plugin && !plugin.enabled)
}

pub(super) fn route_placement<P>(
    config: &OAuthProviderConfig,
    route: &Route,
    setup: P,
    models: P,
) -> Option<P> {
    match route {
        Route::Setup(SetupStep::Plugin { plugin, step })
            if *plugin == config.plugin && *step == config.step =>
        {
            Some(setup)
        }
        Route::Models => Some(models),
        _ => None,
    }
}

pub(super) fn emit_plugin_act(
    config: &OAuthProviderConfig,
    state: &mut RuneShellState,
    action: Value,
) {
    state
        .pending_workspace_events
        .push(WorkspaceEvent::PluginAct {
            plugin: config.plugin.to_owned(),
            action,
            asker: None,
            setup_scope: None,
            request: None,
        });
}

pub(super) fn emit_cancel<P: Copy + PartialEq + Eq>(
    config: &OAuthProviderConfig,
    state: &mut RuneShellState,
    tracker: &mut OAuthTracker<P>,
    attempt: u64,
    waiting_digest: Option<String>,
) {
    if tracker.on_cancel(config, state, attempt, waiting_digest) {
        emit_plugin_act(config, state, json!({ "do": "cancel" }));
    }
}

pub(super) fn emit_switch(
    config: &OAuthProviderConfig,
    state: &mut RuneShellState,
    account_ids: &BTreeMap<String, String>,
    id: &str,
) -> bool {
    let Some(raw_id) = account_ids.get(id) else {
        return false;
    };
    emit_plugin_act(
        config,
        state,
        json!({ "do": "switch", "account": raw_id }),
    );
    true
}

pub(super) fn emit_sign_out(
    config: &OAuthProviderConfig,
    state: &mut RuneShellState,
) {
    clear_paste(config, state);
    emit_plugin_act(config, state, json!({ "do": "sign_out" }));
}

pub(super) fn live_active_account_key(raw: Option<&Value>) -> Option<String> {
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
/// `(provider, attempt[, expected_account])`. Returns `true` only when the
/// attempt is still active on a computer-local surface for this provider.
pub(super) fn submit_callback<P: Copy + PartialEq + Eq>(
    config: &OAuthProviderConfig,
    state: &mut RuneShellState,
    tracker: &mut OAuthTracker<P>,
    provider: &str,
    attempt: u64,
    expected_account: Option<&str>,
    url: &str,
) -> bool {
    clear_paste(config, state);
    if !computer_local(config, state)
        || !tracker.accepts_callback(
            config,
            provider,
            attempt,
            expected_account,
        )
    {
        return false;
    }
    let (active_surface, live_account) = state.with_workspace(|ws| {
        let on_surface = route_placement(config, ws.route(), (), ()).is_some();
        let live_account = if config.tracks_active_account {
            let raw = ws
                .synced
                .catalog
                .plugin_data
                .get(config.plugin)
                .map(|value| value.json());
            live_active_account_key(raw)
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
    emit_plugin_act(config, state, json!({ "do": "callback", "url": trimmed }));
    true
}

/// Per-frame parameters for [`draw_signin_slot`].
pub(super) struct SignInSlotParams<'a> {
    pub(super) has_signin_slot: bool,
    pub(super) is_waiting: bool,
    pub(super) attempt: u64,
    pub(super) waiting_url: Option<&'a str>,
    pub(super) expected_account: Option<&'a str>,
    pub(super) external_links: &'a [OAuthExternalLink],
}

pub(super) fn draw_signin_slot<P: Copy + PartialEq + Eq + Send + 'static>(
    config: &'static OAuthProviderConfig,
    state: &RuneShellState,
    frame: &ContentFrame<'_>,
    tracker: &Arc<Mutex<OAuthTracker<P>>>,
    params: &SignInSlotParams<'_>,
) -> Option<El> {
    if !params.has_signin_slot || !computer_local(config, state) {
        return None;
    }
    let t = Theme::heiko();
    let sz = if frame.layout.is_phone() {
        BtnSize::Touch
    } else {
        BtnSize::Small
    };
    let mut children: Vec<El> = Vec::new();

    if params.is_waiting {
        let attempt = params.attempt;
        let expected_account = params.expected_account.map(str::to_owned);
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
                let allowed = computer_local(config, s)
                    && tracker_for_edit
                        .lock()
                        .expect("oauth tracker")
                        .accepts_callback(
                            config,
                            config.plugin,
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
                    config.plugin,
                    attempt,
                    account_for_submit.as_deref(),
                    &submitted,
                );
            });

        let open_btn = params.waiting_url.map(|url| {
            let url = url.to_owned();
            let tracker_for_open = Arc::clone(tracker);
            let account_for_open = expected_account;
            pieces::btn(config.open_browser_label, BtnKind::Secondary, sz, &t)
                .key(config.open_browser_key)
                .on_press(move |s: &mut RuneShellState| {
                    let allowed = computer_local(config, s)
                        && tracker_for_open
                            .lock()
                            .expect("oauth tracker")
                            .accepts_callback(
                                config,
                                config.plugin,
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

    if !params.external_links.is_empty() {
        let mut buttons: Vec<El> = params
            .external_links
            .iter()
            .map(|link| {
                let url = link.url;
                pieces::btn(link.label, BtnKind::Secondary, sz, &t)
                    .key(link.key)
                    .on_press(move |s: &mut RuneShellState| {
                        if computer_local(config, s) {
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

/// Parsed `"waiting"` sign-in payload checked against [`OAuthTracker::is_suppressed`].
pub(super) struct ParsedSignInWaiting {
    pub(super) waiting_url: Option<String>,
    pub(super) waiting_digest: String,
    pub(super) suppressed: bool,
}

pub(super) fn parse_waiting<P>(
    sign_in: Option<&Value>,
    tracker: &OAuthTracker<P>,
) -> ParsedSignInWaiting {
    let url = sign_in
        .and_then(|value| value.get("url"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(str::to_owned);
    let waiting_digest = digest(("waiting", url.as_deref().unwrap_or("")));
    let suppressed = tracker.is_suppressed(&waiting_digest);
    ParsedSignInWaiting {
        waiting_url: if suppressed { None } else { url },
        waiting_digest,
        suppressed,
    }
}

pub(super) fn contains_sensitive_material(
    config: &OAuthProviderConfig,
    text: &str,
) -> bool {
    let lower = text.to_ascii_lowercase();
    config
        .sensitive_tokens
        .iter()
        .any(|token| lower.contains(token))
}

pub(super) fn sanitize_label(
    config: &OAuthProviderConfig,
    raw: &str,
) -> String {
    let cleaned = capped(raw.trim(), 96);
    if cleaned.is_empty() || contains_sensitive_material(config, &cleaned) {
        config.default_account_label.to_owned()
    } else {
        cleaned
    }
}

pub(super) fn sanitize_error(
    config: &OAuthProviderConfig,
    raw: &str,
) -> String {
    let cleaned = capped(raw.trim(), 200);
    if cleaned.is_empty() || contains_sensitive_material(config, &cleaned) {
        config.default_error_message.to_owned()
    } else {
        cleaned
    }
}

pub(super) fn sanitize_detail(
    config: &OAuthProviderConfig,
    raw: &str,
) -> String {
    let cleaned = capped(raw.trim(), 240);
    if cleaned.is_empty() || contains_sensitive_material(config, &cleaned) {
        String::new()
    } else {
        cleaned
    }
}

pub(super) struct SimpleAccount {
    pub(super) id: String,
    pub(super) revision: String,
    pub(super) label: String,
    pub(super) active: bool,
    pub(super) signed_in: bool,
}

pub(super) fn parse_simple_accounts(
    adapter: &OAuthAccountAdapter,
    raw: Option<&Value>,
) -> (BTreeMap<String, String>, Vec<SimpleAccount>, Option<String>) {
    let mut account_ids = BTreeMap::new();
    let mut accounts = Vec::new();
    let mut active_label: Option<String> = None;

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
                .unwrap_or(adapter.config.default_account_label);
            let label = adapter.sanitize_label(raw_label);
            let active = entry
                .get("active")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let signed_in = entry
                .get("signed_in")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let id = digest(raw_id);
            if account_ids.contains_key(&id) {
                continue;
            }
            if active && signed_in && active_label.is_none() {
                active_label = Some(label.clone());
            }
            let revision = digest((&id, &label, active, signed_in));
            account_ids.insert(id.clone(), raw_id.to_owned());
            accounts.push(SimpleAccount {
                id,
                revision,
                label,
                active,
                signed_in,
            });
        }
    }

    (account_ids, accounts, active_label)
}

pub(super) enum SimpleSignInPhase {
    Waiting,
    Connected,
    Failed,
    IdleOrActive,
}

pub(super) struct ParsedSimpleSignIn {
    pub(super) phase: SimpleSignInPhase,
    pub(super) attempt: u64,
    pub(super) waiting_url: Option<String>,
    pub(super) waiting_digest: Option<String>,
    pub(super) error: Option<String>,
    pub(super) connected_account: Option<String>,
}

pub(super) fn parse_simple_sign_in<P>(
    adapter: &OAuthAccountAdapter,
    raw: Option<&Value>,
    tracker: &OAuthTracker<P>,
) -> ParsedSimpleSignIn {
    let sign_in = raw.and_then(|value| value.get("sign_in"));
    let raw_state = sign_in
        .and_then(|value| value.get("state"))
        .and_then(Value::as_str)
        .unwrap_or("none");

    let mut waiting_url = None;
    let mut waiting_digest = None;
    let mut error = None;
    let mut connected_account = None;

    let phase = match raw_state {
        "waiting" => {
            let parsed = parse_waiting(sign_in, tracker);
            waiting_digest = Some(parsed.waiting_digest);
            if parsed.suppressed {
                SimpleSignInPhase::IdleOrActive
            } else {
                waiting_url = parsed.waiting_url;
                SimpleSignInPhase::Waiting
            }
        }
        "connected" => {
            connected_account = sign_in
                .and_then(|value| value.get("account"))
                .and_then(Value::as_str)
                .map(|raw| adapter.sanitize_label(raw));
            SimpleSignInPhase::Connected
        }
        "failed" => {
            error = Some(
                adapter.sanitize_error(
                    sign_in
                        .and_then(|value| value.get("error"))
                        .and_then(Value::as_str)
                        .unwrap_or(""),
                ),
            );
            SimpleSignInPhase::Failed
        }
        _ => SimpleSignInPhase::IdleOrActive,
    };

    let attempt = match phase {
        SimpleSignInPhase::Waiting => tracker.waiting_attempt(),
        _ => tracker.attempt(),
    };

    ParsedSimpleSignIn {
        phase,
        attempt,
        waiting_url,
        waiting_digest,
        error,
        connected_account,
    }
}
