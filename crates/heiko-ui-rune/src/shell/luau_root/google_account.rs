//! Computer-local Google AI Ultra onboarding and Models-page account adapter.
//!
//! Projects allowlisted account metadata and sign-in phase to the Luau client
//! while preserving exact `force_consent` choices and keeping browser launch,
//! pasted OAuth callbacks, and external links in a trusted native slot anchored
//! to `(provider = "heiko-google", attempt)`.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use heiko_ui_client::google_account::{
    AccountRow,
    Action,
    Binding,
    Placement,
    SignInPhase,
    View,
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
use rune::{El, TextEdit, col, edit_access, text_input};
use serde_json::{Value, json};

use super::{
    ContentFrame,
    canonical_digest as digest,
    display_capped as capped,
};
use crate::state::{DesktopAction, RuneShellState};

pub(super) const PLUGIN: &str = "heiko-google";
pub(super) const STEP: &str = "sign-in";
pub(super) const SIGNIN_SLOT: &str = "native/google-signin";
pub(super) const PASTE_INPUT_ID: &str = "google-paste";

const PASTE_BUFFER_KEY: &str = "google-signin/paste";
const PASTE_PLACEHOLDER: &str =
    "Paste http://127.0.0.1:8787/oauth2callback?code=…";
const CONNECTIONS_URL: &str = heiko_ai::google::CONNECTIONS_URL;

/// Native-only attempt anchor that drops late or wrong-provider callbacks after
/// cancel, retry, or provider/placement switches.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Tracker {
    next_attempt: u64,
    active_attempt: Option<u64>,
    active_placement: Option<Placement>,
    suppressed_waiting: Option<String>,
}

impl Tracker {
    pub(super) fn attempt(&self) -> u64 {
        self.active_attempt.unwrap_or(self.next_attempt)
    }

    pub(super) fn accepts_callback(
        &self,
        provider: &str,
        attempt: u64,
    ) -> bool {
        provider == PLUGIN && self.active_attempt == Some(attempt)
    }

    pub(super) fn is_suppressed(&self, waiting_digest: &str) -> bool {
        self.suppressed_waiting.as_deref() == Some(waiting_digest)
    }

    pub(super) fn sync_without_clearing(
        &mut self,
        index: Option<&Index>,
    ) -> bool {
        let mut clear = false;
        let next_placement = index.map(|entry| entry.view.placement);
        if self.active_placement != next_placement {
            if self.active_attempt.take().is_some() {
                self.next_attempt = self.next_attempt.saturating_add(1);
                clear = true;
            }
            self.suppressed_waiting = None;
            self.active_placement = next_placement;
        }
        let Some(index) = index else {
            return clear;
        };
        match index.view.phase {
            SignInPhase::Waiting => {
                if self.active_attempt.is_none() {
                    self.next_attempt = self.next_attempt.saturating_add(1);
                    self.active_attempt = Some(self.next_attempt);
                }
            }
            SignInPhase::Unconfigured
            | SignInPhase::Idle
            | SignInPhase::Connected
            | SignInPhase::Failed => {
                if index.waiting_digest.is_none() {
                    self.suppressed_waiting = None;
                }
                if self.active_attempt.take().is_some() {
                    clear = true;
                }
            }
        }
        clear
    }

    pub(super) fn sync(
        &mut self,
        state: &mut RuneShellState,
        index: Option<&Index>,
    ) {
        if self.sync_without_clearing(index) {
            clear_paste(state);
        }
    }

    pub(super) fn on_sign_in(&mut self, state: &mut RuneShellState) -> u64 {
        self.next_attempt = self.next_attempt.saturating_add(1);
        self.active_attempt = Some(self.next_attempt);
        self.suppressed_waiting = None;
        clear_paste(state);
        self.next_attempt
    }

    pub(super) fn on_cancel(
        &mut self,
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
        clear_paste(state);
        true
    }

    pub(super) fn on_leave(&mut self, state: &mut RuneShellState) {
        if self.active_attempt.take().is_some() {
            self.next_attempt = self.next_attempt.saturating_add(1);
        }
        self.active_placement = None;
        self.suppressed_waiting = None;
        clear_paste(state);
    }
}

pub(super) fn clear_paste(state: &mut RuneShellState) {
    state.plugin_inputs.remove(PASTE_BUFFER_KEY);
}

pub(super) fn computer_local(state: &RuneShellState) -> bool {
    !state.phone_preview
        && !cfg!(any(target_os = "android", target_os = "ios"))
        && state.client_scope.is_none()
        && state.remote_page_connection().is_none()
        && !state
            .plugins
            .iter()
            .any(|plugin| plugin.name == PLUGIN && !plugin.enabled)
}

pub(super) fn placement(route: &Route) -> Option<Placement> {
    match route {
        Route::Setup(SetupStep::Plugin {
            plugin: PLUGIN,
            step: STEP,
        }) => Some(Placement::Setup),
        Route::Models => Some(Placement::Models),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Index {
    pub(super) view: View,
    account_ids: BTreeMap<String, String>,
    waiting_url: Option<String>,
    waiting_digest: Option<String>,
}

impl Index {
    pub(super) fn capture(
        state: &RuneShellState,
        tracker: &Tracker,
    ) -> Option<Self> {
        if !computer_local(state) {
            return None;
        }
        state.with_workspace(|workspace| {
            let placement = placement(workspace.route())?;
            let raw = workspace
                .synced
                .catalog
                .plugin_data
                .get(PLUGIN)
                .map(|value| value.json());
            Some(project(placement, raw, tracker))
        })
    }

    pub(super) fn view(&self) -> View {
        self.view.clone()
    }

    pub(super) fn admits(
        &self,
        state: &RuneShellState,
        binding: &Binding,
    ) -> bool {
        computer_local(state) && self.view.admits(binding)
    }

    pub(super) fn apply(
        self,
        state: &mut RuneShellState,
        tracker: &mut Tracker,
        binding: &Binding,
    ) {
        if !self.admits(state, binding) {
            return;
        }
        match &binding.action {
            Action::SignIn { force_consent } => {
                tracker.on_sign_in(state);
                emit_plugin_act(
                    state,
                    json!({
                        "do": "sign_in",
                        "force_consent": force_consent,
                    }),
                );
            }
            Action::Cancel { attempt } => {
                if tracker.on_cancel(state, *attempt, self.waiting_digest) {
                    emit_plugin_act(state, json!({ "do": "cancel" }));
                }
            }
            Action::Switch { id } => {
                if let Some(raw_id) = self.account_ids.get(id) {
                    emit_plugin_act(
                        state,
                        json!({ "do": "switch", "account": raw_id }),
                    );
                }
            }
            Action::SignOut {} => {
                clear_paste(state);
                emit_plugin_act(state, json!({ "do": "sign_out" }));
            }
        }
    }

    pub(super) fn draw(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        tracker: &Arc<Mutex<Tracker>>,
    ) -> Option<El> {
        if !self.view.has_signin_slot || !computer_local(state) {
            return None;
        }
        let t = Theme::heiko();
        let sz = if frame.layout.is_phone() {
            BtnSize::Touch
        } else {
            BtnSize::Small
        };
        let mut children: Vec<El> = Vec::new();

        if self.view.phase == SignInPhase::Waiting {
            let attempt = self.view.attempt;
            let fallback = TextEdit::new("").secure();
            let edit_ref = state
                .plugin_inputs
                .get(PASTE_BUFFER_KEY)
                .unwrap_or(&fallback);
            let tracker_for_edit = Arc::clone(tracker);
            let tracker_for_submit = Arc::clone(tracker);
            let paste = text_input(edit_ref, text_style(Type::BODY))
                .key(PASTE_INPUT_ID)
                .color(t.text)
                .placeholder(PASTE_PLACEHOLDER, t.dim)
                .w_full()
                .min_w(0.0)
                .single_line()
                .on_edit(edit_access(move |s: &mut RuneShellState| {
                    let allowed = computer_local(s)
                        && tracker_for_edit
                            .lock()
                            .expect("google tracker")
                            .accepts_callback(PLUGIN, attempt);
                    if !allowed {
                        return s.client_editors.ignore();
                    }
                    s.plugin_inputs
                        .entry(PASTE_BUFFER_KEY.to_owned())
                        .or_insert_with(|| TextEdit::new("").secure())
                }))
                .on_submit(move |s: &mut RuneShellState, _tx| {
                    let submitted = s
                        .plugin_inputs
                        .get(PASTE_BUFFER_KEY)
                        .map(|edit| edit.text.clone())
                        .unwrap_or_default();
                    let mut guard =
                        tracker_for_submit.lock().expect("google tracker");
                    let _ = submit_callback(
                        s, &mut guard, PLUGIN, attempt, &submitted,
                    );
                });
            children.push(paste);

            if let Some(url) = self.waiting_url.clone() {
                let tracker_for_open = Arc::clone(tracker);
                let open_btn = pieces::btn(
                    "Open browser again",
                    BtnKind::Secondary,
                    sz,
                    &t,
                )
                .key("google-open-browser")
                .on_press(move |s: &mut RuneShellState| {
                    let allowed = computer_local(s)
                        && tracker_for_open
                            .lock()
                            .expect("google tracker")
                            .accepts_callback(PLUGIN, attempt);
                    if allowed {
                        s.push_desktop_action(DesktopAction::OpenUrl(
                            url.clone(),
                        ));
                    }
                });
                children.push(open_btn);
            }
        }

        if self.view.placement == Placement::Models && self.view.can_sign_out {
            let connections =
                pieces::btn("Manage connections", BtnKind::Secondary, sz, &t)
                    .key("google-manage-connections")
                    .on_press(|s: &mut RuneShellState| {
                        if computer_local(s) {
                            s.push_desktop_action(DesktopAction::OpenUrl(
                                CONNECTIONS_URL.to_owned(),
                            ));
                        }
                    });
            children.push(connections);
        }

        (!children.is_empty()).then(|| {
            col()
                .key("google-signin-slot")
                .w_full()
                .min_w(0.0)
                .gap(sp(1.0))
                .children(children)
        })
    }
}

/// Validates and dispatches a pasted OAuth callback against `(provider, attempt)`.
/// Returns `true` only when the attempt is still active on a computer-local
/// Google surface; stale or wrong-provider callbacks are dropped.
pub(super) fn submit_callback(
    state: &mut RuneShellState,
    tracker: &mut Tracker,
    provider: &str,
    attempt: u64,
    url: &str,
) -> bool {
    clear_paste(state);
    if !computer_local(state) || !tracker.accepts_callback(provider, attempt) {
        return false;
    }
    let active_surface =
        state.with_workspace(|ws| placement(ws.route()).is_some());
    if !active_surface {
        return false;
    }
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return false;
    }
    emit_plugin_act(state, json!({ "do": "callback", "url": trimmed }));
    true
}

fn emit_plugin_act(state: &mut RuneShellState, action: Value) {
    state
        .pending_workspace_events
        .push(WorkspaceEvent::PluginAct {
            plugin: PLUGIN.to_owned(),
            action,
            asker: None,
            setup_scope: None,
            request: None,
        });
}

fn project(
    placement: Placement,
    raw: Option<&Value>,
    tracker: &Tracker,
) -> Index {
    let configured = raw
        .and_then(|value| value.get("configured"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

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
                .unwrap_or("Google account");
            let label = sanitize_label(raw_label);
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
            accounts.push(AccountRow {
                id,
                revision,
                label,
                active,
                signed_in,
            });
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
    let mut connected_account = None;

    let phase = match raw_state {
        "waiting" => {
            let url = sign_in
                .and_then(|value| value.get("url"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|url| !url.is_empty())
                .map(str::to_owned);
            let candidate_digest =
                digest(("waiting", url.as_deref().unwrap_or("")));
            if tracker.is_suppressed(&candidate_digest) {
                waiting_digest = Some(candidate_digest);
                if active_label.is_some() {
                    SignInPhase::Connected
                } else if configured {
                    SignInPhase::Idle
                } else {
                    SignInPhase::Unconfigured
                }
            } else {
                waiting_url = url;
                waiting_digest = Some(candidate_digest);
                SignInPhase::Waiting
            }
        }
        "connected" => {
            connected_account = sign_in
                .and_then(|value| value.get("account"))
                .and_then(Value::as_str)
                .map(sanitize_label);
            SignInPhase::Connected
        }
        "failed" => {
            error = Some(sanitize_error(
                sign_in
                    .and_then(|value| value.get("error"))
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            ));
            SignInPhase::Failed
        }
        _ => {
            if active_label.is_some() {
                SignInPhase::Connected
            } else if configured {
                SignInPhase::Idle
            } else {
                SignInPhase::Unconfigured
            }
        }
    };

    let attempt = match phase {
        SignInPhase::Waiting => tracker
            .active_attempt
            .unwrap_or_else(|| tracker.next_attempt.saturating_add(1)),
        _ => tracker.attempt(),
    };

    let display_account =
        active_label.as_deref().or(connected_account.as_deref());
    let summary = match (placement, phase, display_account) {
        (Placement::Setup, SignInPhase::Unconfigured, _) => {
            "Coming soon — pending Google OAuth approval.".to_owned()
        }
        (Placement::Setup, SignInPhase::Idle, _) => {
            "Sign in with your Google AI Ultra account to run Gemini models on \
             your plan."
                .to_owned()
        }
        (Placement::Setup, SignInPhase::Waiting, _) => {
            "Approve Google AI Ultra access in the browser. If the redirect \
             page does not load, copy its full URL and paste it below."
                .to_owned()
        }
        (Placement::Setup, SignInPhase::Connected, Some(account)) => {
            format!(
                "Runs can now use Gemini models on your Google AI Ultra plan \
                 ({account})."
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
            "Waiting for Google AI Ultra sign-in in your browser…".to_owned()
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
        (
            Placement::Models,
            SignInPhase::Idle | SignInPhase::Connected,
            None,
        ) => "Not signed in to Google AI Ultra".to_owned(),
    };

    let can_sign_out = active_label.is_some();
    let can_cancel = phase == SignInPhase::Waiting;
    let can_retry_force_consent = configured && phase == SignInPhase::Failed;
    let can_sign_in = configured
        && !matches!(phase, SignInPhase::Unconfigured | SignInPhase::Waiting)
        && !(placement == Placement::Setup && phase == SignInPhase::Failed);
    let has_signin_slot = phase == SignInPhase::Waiting
        || (placement == Placement::Models && can_sign_out);

    let revision = digest((
        placement,
        attempt,
        configured,
        phase,
        &summary,
        &error,
        &accounts,
        can_sign_in,
        can_retry_force_consent,
        can_cancel,
        can_sign_out,
        has_signin_slot,
    ));

    Index {
        view: View {
            revision,
            placement,
            attempt,
            configured,
            phase,
            summary,
            error,
            accounts,
            can_sign_in,
            can_retry_force_consent,
            can_cancel,
            can_sign_out,
            has_signin_slot,
        },
        account_ids,
        waiting_url,
        waiting_digest,
    }
}

fn contains_sensitive_material(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("ya29.")
        || lower.contains("1//")
        || lower.contains("gocspx-")
        || lower.contains("oauth2callback")
        || lower.contains("code=")
        || lower.contains("token=")
        || lower.contains("access_token")
        || lower.contains("refresh_token")
        || lower.contains("client_secret")
        || lower.contains("api_key")
        || lower.contains("dpop")
        || lower.contains("http://")
        || lower.contains("https://")
}

fn sanitize_label(raw: &str) -> String {
    let cleaned = capped(raw.trim(), 96);
    if cleaned.is_empty() || contains_sensitive_material(&cleaned) {
        "Google account".to_owned()
    } else {
        cleaned
    }
}

fn sanitize_error(raw: &str) -> String {
    let cleaned = capped(raw.trim(), 200);
    if cleaned.is_empty() || contains_sensitive_material(&cleaned) {
        "Google sign-in did not finish. Try again.".to_owned()
    } else {
        cleaned
    }
}
