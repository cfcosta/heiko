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
use heiko_ui_state::route::Route;
use rune::El;
use serde_json::{Value, json};

use super::{
    ContentFrame,
    canonical_digest as digest,
    oauth_adapter::{
        self,
        OAuthAccountAdapter,
        OAuthExternalLink,
        OAuthProviderConfig,
        OAuthTracker,
        SignInSlotParams,
    },
};
use crate::{plugins::plugin_setup_meta, state::RuneShellState};

pub(super) const PLUGIN: &str = "heiko-chatgpt";
pub(super) const STEP: &str = "sign-in";
pub(super) const SIGNIN_SLOT: &str = "native/chatgpt-signin";
pub(super) const PASTE_INPUT_ID: &str = "chatgpt-callback";

const CONFIG: OAuthProviderConfig = OAuthProviderConfig {
    plugin: PLUGIN,
    step: STEP,
    signin_slot: SIGNIN_SLOT,
    slot_dom_key: "chatgpt-signin-slot",
    paste_input_id: PASTE_INPUT_ID,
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
const ADAPTER: OAuthAccountAdapter = OAuthAccountAdapter::new(&CONFIG);
const CONNECTED_LINKS: &[OAuthExternalLink] = &[OAuthExternalLink {
    label: "Manage usage",
    key: "chatgpt-manage-usage",
    url: heiko_ai::chatgpt::USAGE_SETTINGS_URL,
}];
const NOT_ELIGIBLE_LINKS: &[OAuthExternalLink] = &[OAuthExternalLink {
    label: "Learn more",
    key: "chatgpt-plan-help",
    url: "https://help.openai.com",
}];

/// Native-only attempt anchor that drops late callbacks after cancel, retry,
/// active-account switches, or provider/placement switches.
#[derive(Debug, Default)]
pub(super) struct Tracker {
    inner: Arc<Mutex<OAuthTracker<Placement>>>,
}

impl Tracker {
    fn lock(&self) -> std::sync::MutexGuard<'_, OAuthTracker<Placement>> {
        self.inner.lock().expect("chatgpt tracker")
    }

    pub(super) fn attempt(&self) -> u64 {
        self.lock().attempt()
    }

    pub(super) fn active_account(&self) -> Option<String> {
        self.lock().active_account().map(str::to_owned)
    }

    pub(super) fn accepts_callback(
        &self,
        provider: &str,
        attempt: u64,
        active_account: Option<&str>,
    ) -> bool {
        self.lock()
            .accepts_callback(&CONFIG, provider, attempt, active_account)
    }

    pub(super) fn is_suppressed(&self, waiting_digest: &str) -> bool {
        self.lock().is_suppressed(waiting_digest)
    }

    pub(super) fn sync_without_clearing(
        &mut self,
        index: Option<&Index>,
    ) -> bool {
        self.lock().sync_without_clearing(
            &CONFIG,
            index.map(|entry| entry.view.placement),
            index.is_some_and(|entry| entry.view.phase == SignInPhase::Waiting),
            index.and_then(|entry| entry.waiting_digest.as_deref()),
            index.and_then(|entry| entry.active_account_key.clone()),
        )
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
        self.lock().on_sign_in(&CONFIG, state, active_account)
    }

    pub(super) fn on_cancel(
        &mut self,
        state: &mut RuneShellState,
        attempt: u64,
        waiting_digest: Option<String>,
    ) -> bool {
        self.lock()
            .on_cancel(&CONFIG, state, attempt, waiting_digest)
    }

    pub(super) fn on_switch(
        &mut self,
        state: &mut RuneShellState,
        target_account: Option<String>,
        waiting_digest: Option<String>,
    ) {
        self.lock()
            .on_switch(&CONFIG, state, target_account, waiting_digest);
    }

    pub(super) fn on_sign_out(
        &mut self,
        state: &mut RuneShellState,
        waiting_digest: Option<String>,
    ) {
        self.lock().on_sign_out(&CONFIG, state, waiting_digest);
    }

    pub(super) fn on_leave(&mut self, state: &mut RuneShellState) {
        self.lock().on_leave(&CONFIG, state);
    }
}

pub(super) fn clear_paste(state: &mut RuneShellState) {
    ADAPTER.clear_paste(state);
}

pub(super) fn computer_local(state: &RuneShellState) -> bool {
    ADAPTER.computer_local(state)
}

pub(super) fn placement(route: &Route) -> Option<Placement> {
    ADAPTER.placement(route, Placement::Setup, Placement::Models)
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
            let raw = super::plugin_helpers::catalog_plugin_data_raw(
                workspace, PLUGIN,
            );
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
                ADAPTER.emit_plugin_act(
                    state,
                    json!({
                        "do": "sign_in",
                        "account": raw_account,
                        "consent": consent,
                    }),
                );
            }
            Action::Cancel { attempt } => {
                let mut guard = tracker.lock();
                oauth_adapter::emit_cancel(
                    &CONFIG,
                    state,
                    &mut guard,
                    *attempt,
                    self.waiting_digest,
                );
            }
            Action::Switch { id } => {
                if let Some(raw_id) = self.account_ids.get(id) {
                    tracker.on_switch(
                        state,
                        Some(id.clone()),
                        self.waiting_digest,
                    );
                    ADAPTER.emit_plugin_act(
                        state,
                        json!({ "do": "switch", "account": raw_id }),
                    );
                }
            }
            Action::SignOut {} => {
                tracker.on_sign_out(state, self.waiting_digest);
                ADAPTER.emit_plugin_act(state, json!({ "do": "sign_out" }));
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
        let inner = Arc::clone(&tracker.lock().expect("chatgpt tracker").inner);
        let external_links = match self.view.phase {
            SignInPhase::Connected => CONNECTED_LINKS,
            SignInPhase::NotEligible => NOT_ELIGIBLE_LINKS,
            _ => &[],
        };
        ADAPTER.draw_signin_slot(
            state,
            frame,
            &inner,
            &SignInSlotParams {
                has_signin_slot: self.view.has_signin_slot,
                is_waiting: self.view.phase == SignInPhase::Waiting,
                attempt: self.view.attempt,
                waiting_url: self.waiting_url.as_deref(),
                expected_account: self.active_account_key.as_deref(),
                external_links,
            },
        )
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
    let mut guard = tracker.lock();
    ADAPTER.submit_callback(
        state,
        &mut guard,
        provider,
        attempt,
        expected_account,
        url,
    )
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
                .unwrap_or(CONFIG.default_account_label);
            let label = ADAPTER.sanitize_label(raw_label);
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

    let guard = tracker.lock();
    let phase = match raw_state {
        "waiting" => {
            let parsed = oauth_adapter::parse_waiting(sign_in, &guard);
            waiting_digest = Some(parsed.waiting_digest);
            if parsed.suppressed {
                phase_from_active()
            } else {
                waiting_url = parsed.waiting_url;
                SignInPhase::Waiting
            }
        }
        "connected" => {
            sign_in_account = sign_in
                .and_then(|value| value.get("account"))
                .and_then(Value::as_str)
                .map(|raw| ADAPTER.sanitize_label(raw));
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
                .map(|raw| ADAPTER.sanitize_label(raw));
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
                .map(|raw| ADAPTER.sanitize_label(raw));
            ineligible_detail = sign_in
                .and_then(|value| value.get("detail"))
                .and_then(Value::as_str)
                .map(|raw| ADAPTER.sanitize_detail(raw))
                .filter(|detail| !detail.is_empty());
            SignInPhase::NotEligible
        }
        "failed" => {
            error = Some(
                ADAPTER.sanitize_error(
                    sign_in
                        .and_then(|value| value.get("error"))
                        .and_then(Value::as_str)
                        .unwrap_or(""),
                ),
            );
            SignInPhase::Failed
        }
        _ => phase_from_active(),
    };

    let attempt = match phase {
        SignInPhase::Waiting => guard.waiting_attempt(),
        _ => guard.attempt(),
    };
    drop(guard);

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
