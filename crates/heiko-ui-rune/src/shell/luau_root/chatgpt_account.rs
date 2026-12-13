//! Computer-local ChatGPT onboarding and Models-page account adapter (#369).
//!
//! Projects allowlisted account metadata and sign-in/plan-usage phase to the
//! Luau client while keeping browser launch, pasted OAuth callbacks, and
//! external links in a trusted native slot anchored to
//! `(provider = "heiko-chatgpt", attempt, active_account)`.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use heiko_ui_client::chatgpt_account::{
    AccountRow,
    AccountState,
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
use crate::{
    plugins::plugin_setup_meta,
    state::{DesktopAction, RuneShellState},
};

pub(super) const PLUGIN: &str = "heiko-chatgpt";
pub(super) const STEP: &str = "sign-in";
pub(super) const SIGNIN_SLOT: &str = "native/chatgpt-signin";
pub(super) const PASTE_INPUT_ID: &str = "chatgpt-callback";

const PASTE_BUFFER_KEY: &str = "chatgpt-signin/paste";
const PASTE_PLACEHOLDER: &str = "http://localhost:1455/auth/callback?…";
const USAGE_SETTINGS_URL: &str = heiko_ai::chatgpt::USAGE_SETTINGS_URL;
const PLAN_HELP_URL: &str = "https://help.openai.com";

/// Native-only attempt anchor that drops late callbacks after cancel, retry,
/// active-account switches, or provider/placement switches.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Tracker {
    next_attempt: u64,
    active_attempt: Option<u64>,
    active_placement: Option<Placement>,
    active_account: Option<String>,
    suppressed_waiting: Option<String>,
}

impl Tracker {
    pub(super) fn attempt(&self) -> u64 {
        self.active_attempt.unwrap_or(self.next_attempt)
    }

    pub(super) fn active_account(&self) -> Option<&str> {
        self.active_account.as_deref()
    }

    pub(super) fn accepts_callback(
        &self,
        provider: &str,
        attempt: u64,
        active_account: Option<&str>,
    ) -> bool {
        provider == PLUGIN
            && self.active_attempt == Some(attempt)
            && self.active_account.as_deref() == active_account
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
        let next_account =
            index.and_then(|entry| entry.active_account_key.clone());

        if self.active_placement != next_placement {
            if self.active_attempt.take().is_some() {
                self.next_attempt = self.next_attempt.saturating_add(1);
                clear = true;
            }
            self.suppressed_waiting = None;
            self.active_placement = next_placement;
            self.active_account = next_account;
        } else if self.active_account != next_account {
            let was_active = self.active_attempt.take().is_some();
            if was_active {
                self.next_attempt = self.next_attempt.saturating_add(1);
                clear = true;
                self.suppressed_waiting =
                    index.and_then(|entry| entry.waiting_digest.clone());
            }
            self.active_account = next_account;
            if was_active {
                return clear;
            }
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
            SignInPhase::Idle
            | SignInPhase::Connected
            | SignInPhase::PlanDisabled
            | SignInPhase::NotEligible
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

    pub(super) fn on_sign_in(
        &mut self,
        state: &mut RuneShellState,
        active_account: Option<String>,
    ) -> u64 {
        self.next_attempt = self.next_attempt.saturating_add(1);
        self.active_attempt = Some(self.next_attempt);
        self.active_account = active_account;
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

    pub(super) fn on_switch(
        &mut self,
        state: &mut RuneShellState,
        target_account: Option<String>,
        waiting_digest: Option<String>,
    ) {
        if self.active_attempt.take().is_some() {
            self.next_attempt = self.next_attempt.saturating_add(1);
        }
        self.active_account = target_account;
        self.suppressed_waiting = waiting_digest;
        clear_paste(state);
    }

    pub(super) fn on_sign_out(
        &mut self,
        state: &mut RuneShellState,
        waiting_digest: Option<String>,
    ) {
        if self.active_attempt.take().is_some() {
            self.next_attempt = self.next_attempt.saturating_add(1);
        }
        self.suppressed_waiting = waiting_digest;
        clear_paste(state);
    }

    pub(super) fn on_leave(&mut self, state: &mut RuneShellState) {
        if self.active_attempt.take().is_some() {
            self.next_attempt = self.next_attempt.saturating_add(1);
        }
        self.active_placement = None;
        self.active_account = None;
        self.suppressed_waiting = None;
        clear_paste(state);
    }
}

pub(super) fn clear_paste(state: &mut RuneShellState) {
    state.plugin_inputs.remove(PASTE_BUFFER_KEY);
}

pub(super) fn computer_local(state: &RuneShellState) -> bool {
    !cfg!(any(target_os = "android", target_os = "ios"))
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
    active_account_key: Option<String>,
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

    pub(super) fn active_account_key(&self) -> Option<&str> {
        self.active_account_key.as_deref()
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
            Action::SignIn { account, consent } => {
                let raw_account = match account {
                    Some(id) => {
                        let Some(raw_id) = self.account_ids.get(id) else {
                            return;
                        };
                        Some(raw_id.clone())
                    }
                    None => None,
                };
                tracker.on_sign_in(state, self.active_account_key);
                emit_plugin_act(
                    state,
                    json!({
                        "do": "sign_in",
                        "account": raw_account,
                        "consent": consent,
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
                    tracker.on_switch(
                        state,
                        Some(id.clone()),
                        self.waiting_digest,
                    );
                    emit_plugin_act(
                        state,
                        json!({ "do": "switch", "account": raw_id }),
                    );
                }
            }
            Action::SignOut {} => {
                tracker.on_sign_out(state, self.waiting_digest);
                emit_plugin_act(state, json!({ "do": "sign_out" }));
            }
            Action::Continue {} => {
                tracker.on_leave(state);
                let steps = plugin_setup_meta(state);
                state.update_workspace(|ws| {
                    let events = ws.plugin_setup_step_done(PLUGIN, &steps);
                    ((), events)
                });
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
            let expected_account = self.active_account_key.clone();
            let fallback = TextEdit::new("").secure();
            let edit_ref = state
                .plugin_inputs
                .get(PASTE_BUFFER_KEY)
                .unwrap_or(&fallback);
            let tracker_for_edit = Arc::clone(tracker);
            let tracker_for_submit = Arc::clone(tracker);
            let account_for_edit = expected_account.clone();
            let account_for_submit = expected_account.clone();

            if let Some(url) = self.waiting_url.clone() {
                let tracker_for_open = Arc::clone(tracker);
                let account_for_open = expected_account;
                let open_btn = pieces::btn(
                    "Open the page again",
                    BtnKind::Secondary,
                    sz,
                    &t,
                )
                .key("chatgpt-open-browser")
                .on_press(move |s: &mut RuneShellState| {
                    let allowed = computer_local(s)
                        && tracker_for_open
                            .lock()
                            .expect("chatgpt tracker")
                            .accepts_callback(
                                PLUGIN,
                                attempt,
                                account_for_open.as_deref(),
                            );
                    if allowed {
                        s.push_desktop_action(DesktopAction::OpenUrl(
                            url.clone(),
                        ));
                    }
                });
                children.push(open_btn);
            }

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
                            .expect("chatgpt tracker")
                            .accepts_callback(
                                PLUGIN,
                                attempt,
                                account_for_edit.as_deref(),
                            );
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
                        tracker_for_submit.lock().expect("chatgpt tracker");
                    let _ = submit_callback(
                        s,
                        &mut guard,
                        PLUGIN,
                        attempt,
                        account_for_submit.as_deref(),
                        &submitted,
                    );
                });
            children.push(paste);
        }

        if self.view.phase == SignInPhase::Connected {
            let manage =
                pieces::btn("Manage usage", BtnKind::Secondary, sz, &t)
                    .key("chatgpt-manage-usage")
                    .on_press(|s: &mut RuneShellState| {
                        if computer_local(s) {
                            s.push_desktop_action(DesktopAction::OpenUrl(
                                USAGE_SETTINGS_URL.to_owned(),
                            ));
                        }
                    });
            children.push(manage);
        }

        if self.view.phase == SignInPhase::NotEligible {
            let help = pieces::btn("Learn more", BtnKind::Secondary, sz, &t)
                .key("chatgpt-plan-help")
                .on_press(|s: &mut RuneShellState| {
                    if computer_local(s) {
                        s.push_desktop_action(DesktopAction::OpenUrl(
                            PLAN_HELP_URL.to_owned(),
                        ));
                    }
                });
            children.push(help);
        }

        (!children.is_empty()).then(|| {
            col()
                .key("chatgpt-signin-slot")
                .w_full()
                .min_w(0.0)
                .gap(sp(1.0))
                .children(children)
        })
    }
}

/// Validates and dispatches a pasted OAuth callback against
/// `(provider, attempt, active_account)`. Returns `true` only when the attempt
/// is still active on a computer-local ChatGPT surface for the same active
/// account; late callbacks after cancel, active-account switch, or provider
/// switch are dropped.
pub(super) fn submit_callback(
    state: &mut RuneShellState,
    tracker: &mut Tracker,
    provider: &str,
    attempt: u64,
    expected_account: Option<&str>,
    url: &str,
) -> bool {
    clear_paste(state);
    if !computer_local(state)
        || !tracker.accepts_callback(provider, attempt, expected_account)
    {
        return false;
    }
    let (active_surface, live_account) = state.with_workspace(|ws| {
        let on_surface = placement(ws.route()).is_some();
        let raw = ws
            .synced
            .catalog
            .plugin_data
            .get(PLUGIN)
            .map(|value| value.json());
        (on_surface, live_active_account_key(raw))
    });
    if !active_surface || live_account.as_deref() != expected_account {
        return false;
    }
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return false;
    }
    emit_plugin_act(state, json!({ "do": "callback", "url": trimmed }));
    true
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

fn parse_account_state(raw: Option<&str>) -> AccountState {
    match raw {
        Some("Plan" | "plan") => AccountState::Plan,
        Some("PlanDisabled" | "plan_disabled") => AccountState::PlanDisabled,
        _ => AccountState::SignedOut,
    }
}

fn project(
    placement: Placement,
    raw: Option<&Value>,
    tracker: &Tracker,
) -> Index {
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
                .unwrap_or("ChatGPT account");
            let label = sanitize_label(raw_label);
            let state =
                parse_account_state(entry.get("state").and_then(Value::as_str));
            let active = entry
                .get("active")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let id = digest(raw_id);
            if account_ids.contains_key(&id) {
                continue;
            }
            if active && active_account_key.is_none() {
                active_account_key = Some(id.clone());
                active_account_label = Some(label.clone());
                active_account_state = Some(state);
            }
            let revision = digest((&id, &label, state, active));
            account_ids.insert(id.clone(), raw_id.to_owned());
            accounts.push(AccountRow {
                id,
                revision,
                label,
                state,
                active,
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
    let mut ineligible_detail = None;
    let mut sign_in_account = None;

    let phase_from_active = || match active_account_state {
        Some(AccountState::Plan) => SignInPhase::Connected,
        Some(AccountState::PlanDisabled) => SignInPhase::PlanDisabled,
        Some(AccountState::SignedOut) | None => SignInPhase::Idle,
    };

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
                phase_from_active()
            } else {
                waiting_url = url;
                waiting_digest = Some(candidate_digest);
                SignInPhase::Waiting
            }
        }
        "connected" => {
            sign_in_account = sign_in
                .and_then(|value| value.get("account"))
                .and_then(Value::as_str)
                .map(sanitize_label);
            if placement == Placement::Models && active_account_state.is_some()
            {
                phase_from_active()
            } else {
                SignInPhase::Connected
            }
        }
        "plan_disabled" => {
            sign_in_account = sign_in
                .and_then(|value| value.get("account"))
                .and_then(Value::as_str)
                .map(sanitize_label);
            if placement == Placement::Models && active_account_state.is_some()
            {
                phase_from_active()
            } else {
                SignInPhase::PlanDisabled
            }
        }
        "not_eligible" => {
            sign_in_account = sign_in
                .and_then(|value| value.get("account"))
                .and_then(Value::as_str)
                .map(sanitize_label);
            ineligible_detail = sign_in
                .and_then(|value| value.get("detail"))
                .and_then(Value::as_str)
                .map(sanitize_detail)
                .filter(|detail| !detail.is_empty());
            SignInPhase::NotEligible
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
        _ => phase_from_active(),
    };

    let attempt = match phase {
        SignInPhase::Waiting => tracker
            .active_attempt
            .unwrap_or_else(|| tracker.next_attempt.saturating_add(1)),
        _ => tracker.attempt(),
    };

    let active_account = active_account_label.or(sign_in_account);

    let summary = match (placement, phase, active_account_state) {
        (Placement::Setup, SignInPhase::Idle | SignInPhase::Failed, _) => {
            "Sign in with your ChatGPT Plus or Pro account in the browser."
                .to_owned()
        }
        (Placement::Setup, SignInPhase::Waiting, _) => {
            "A ChatGPT page just opened. Allow plan use there and this screen \
             moves on by itself."
                .to_owned()
        }
        (Placement::Setup, SignInPhase::Connected, _) => {
            "Eligible usage in heiko now counts toward your plan. Pick the \
             model runs start with on the Models screen; you can change it \
             per run."
                .to_owned()
        }
        (Placement::Setup, SignInPhase::PlanDisabled, _) => {
            "You're signed in, but plan use wasn't allowed. heiko runs only \
             on your ChatGPT plan, so it can't start a run without it."
                .to_owned()
        }
        (Placement::Setup, SignInPhase::NotEligible, _) => {
            "OpenAI says ChatGPT plan use isn't available for this account or \
             workspace."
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
        (Placement::Models, SignInPhase::Idle, _) => {
            "Sign in to run on your ChatGPT plan.".to_owned()
        }
    };

    let can_cancel = phase == SignInPhase::Waiting;
    let can_enable_plan_use = phase == SignInPhase::PlanDisabled;
    let can_reauth = placement == Placement::Models
        && phase == SignInPhase::Idle
        && active_account_state == Some(AccountState::SignedOut);
    let can_sign_in = match placement {
        Placement::Setup => matches!(
            phase,
            SignInPhase::Idle
                | SignInPhase::Failed
                | SignInPhase::PlanDisabled
                | SignInPhase::NotEligible
        ),
        Placement::Models => phase != SignInPhase::Waiting,
    };
    let can_sign_out =
        placement == Placement::Models && active_account_key.is_some();
    let can_continue =
        placement == Placement::Setup && phase == SignInPhase::Connected;
    let has_signin_slot = matches!(
        phase,
        SignInPhase::Waiting
            | SignInPhase::Connected
            | SignInPhase::NotEligible
    );

    let revision = digest((
        placement,
        attempt,
        phase,
        &summary,
        &active_account,
        &error,
        &ineligible_detail,
        &accounts,
        can_sign_in,
        can_enable_plan_use,
        can_reauth,
        can_cancel,
        can_sign_out,
        can_continue,
        has_signin_slot,
    ));

    Index {
        view: View {
            revision,
            placement,
            attempt,
            phase,
            summary,
            active_account,
            error,
            ineligible_detail,
            accounts,
            can_sign_in,
            can_enable_plan_use,
            can_reauth,
            can_cancel,
            can_sign_out,
            can_continue,
            has_signin_slot,
        },
        account_ids,
        active_account_key,
        waiting_url,
        waiting_digest,
    }
}

fn contains_sensitive_material(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("sk-")
        || lower.contains("auth/callback")
        || lower.contains("oauth2callback")
        || lower.contains("code=")
        || lower.contains("token=")
        || lower.contains("access_token")
        || lower.contains("refresh_token")
        || lower.contains("id_token")
        || lower.contains("api_key")
        || lower.contains("bearer ")
        || lower.contains("http://")
        || lower.contains("https://")
}

fn sanitize_label(raw: &str) -> String {
    let cleaned = capped(raw.trim(), 96);
    if cleaned.is_empty() || contains_sensitive_material(&cleaned) {
        "ChatGPT account".to_owned()
    } else {
        cleaned
    }
}

fn sanitize_error(raw: &str) -> String {
    let cleaned = capped(raw.trim(), 200);
    if cleaned.is_empty() || contains_sensitive_material(&cleaned) {
        "ChatGPT sign-in did not finish. Try again.".to_owned()
    } else {
        cleaned
    }
}

fn sanitize_detail(raw: &str) -> String {
    let cleaned = capped(raw.trim(), 240);
    if cleaned.is_empty() || contains_sensitive_material(&cleaned) {
        String::new()
    } else {
        cleaned
    }
}
