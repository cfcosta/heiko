//! Computer-local OpenRouter onboarding and Models-page account adapter.
//!
//! Projects allowlisted account metadata and sign-in phase to the Luau client
//! while keeping browser launch, pasted OAuth callbacks, and external links in
//! a trusted native slot anchored to `(provider = "heiko-openrouter", attempt)`.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use heiko_ui_client::openrouter_account::{
    AccountRow,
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
use crate::state::RuneShellState;

pub(super) const PLUGIN: &str = "heiko-openrouter";
pub(super) const STEP: &str = "sign-in";
pub(super) const SIGNIN_SLOT: &str = "native/openrouter-signin";
pub(super) const PASTE_INPUT_ID: &str = "openrouter-paste";

const CONFIG: OAuthProviderConfig = OAuthProviderConfig {
    plugin: PLUGIN,
    step: STEP,
    signin_slot: SIGNIN_SLOT,
    slot_dom_key: "openrouter-signin-slot",
    paste_input_id: PASTE_INPUT_ID,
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
const ADAPTER: OAuthAccountAdapter = OAuthAccountAdapter::new(&CONFIG);
const MODELS_LINKS: &[OAuthExternalLink] = &[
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

/// Native-only attempt anchor that drops late callbacks after cancel, retry,
/// or provider/placement switches.
#[derive(Debug, Default)]
pub(super) struct Tracker {
    inner: Arc<Mutex<OAuthTracker<Placement>>>,
}

impl Tracker {
    fn lock(&self) -> std::sync::MutexGuard<'_, OAuthTracker<Placement>> {
        self.inner.lock().expect("openrouter tracker")
    }

    pub(super) fn attempt(&self) -> u64 {
        self.lock().attempt()
    }

    pub(super) fn accepts_callback(
        &self,
        provider: &str,
        attempt: u64,
    ) -> bool {
        self.lock()
            .accepts_callback(&CONFIG, provider, attempt, None)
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
            None,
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

    pub(super) fn on_sign_in(&mut self, state: &mut RuneShellState) -> u64 {
        self.lock().on_sign_in(&CONFIG, state, None)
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
            Action::SignIn {} => {
                tracker.on_sign_in(state);
                ADAPTER.emit_plugin_act(state, json!({ "do": "sign_in" }));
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
                oauth_adapter::emit_switch(
                    &CONFIG,
                    state,
                    &self.account_ids,
                    id,
                );
            }
            Action::SignOut {} => {
                oauth_adapter::emit_sign_out(&CONFIG, state);
            }
        }
    }

    pub(super) fn draw(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        tracker: &Arc<Mutex<Tracker>>,
    ) -> Option<El> {
        let inner =
            Arc::clone(&tracker.lock().expect("openrouter tracker").inner);
        let external_links = if self.view.placement == Placement::Models
            && self.view.can_sign_out
        {
            MODELS_LINKS
        } else {
            &[]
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
                expected_account: None,
                external_links,
            },
        )
    }
}

/// Validates and dispatches a pasted OAuth callback against `(provider, attempt)`.
/// Returns `true` only when the attempt is still active on a computer-local
/// OpenRouter surface; late callbacks after cancel or provider switch are dropped.
pub(super) fn submit_callback(
    state: &mut RuneShellState,
    tracker: &mut Tracker,
    provider: &str,
    attempt: u64,
    url: &str,
) -> bool {
    let mut guard = tracker.lock();
    ADAPTER.submit_callback(state, &mut guard, provider, attempt, None, url)
}

fn project(
    placement: Placement,
    raw: Option<&Value>,
    tracker: &Tracker,
) -> Index {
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
                .unwrap_or(CONFIG.default_account_label);
            let label = ADAPTER.sanitize_label(raw_label);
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
            let detail = if active && signed_in {
                Some("Active".to_owned())
            } else if signed_in {
                Some("Signed in".to_owned())
            } else {
                Some("Signed out".to_owned())
            };
            let revision = digest((&id, &label, active, signed_in));
            account_ids.insert(id.clone(), raw_id.to_owned());
            accounts.push(AccountRow {
                id,
                revision,
                label,
                detail,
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

    let guard = tracker.lock();
    let phase = match raw_state {
        "waiting" => {
            let parsed = oauth_adapter::parse_waiting(sign_in, &guard);
            waiting_digest = Some(parsed.waiting_digest);
            if parsed.suppressed {
                if active_label.is_some() {
                    SignInPhase::Connected
                } else {
                    SignInPhase::Idle
                }
            } else {
                waiting_url = parsed.waiting_url;
                SignInPhase::Waiting
            }
        }
        "connected" => {
            connected_account = sign_in
                .and_then(|value| value.get("account"))
                .and_then(Value::as_str)
                .map(|raw| ADAPTER.sanitize_label(raw));
            SignInPhase::Connected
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
        _ => {
            if active_label.is_some() {
                SignInPhase::Connected
            } else {
                SignInPhase::Idle
            }
        }
    };

    let attempt = match phase {
        SignInPhase::Waiting => guard.waiting_attempt(),
        _ => guard.attempt(),
    };
    drop(guard);

    let display_account =
        active_label.as_deref().or(connected_account.as_deref());
    let summary = match (placement, phase, display_account) {
        (Placement::Setup, SignInPhase::Idle, _) => {
            "Sign in with OpenRouter in your browser to run Claude, Gemini, \
             GPT, DeepSeek, and more through one account."
                .to_owned()
        }
        (Placement::Setup, SignInPhase::Waiting, _) => {
            "Approve access on OpenRouter. If the redirect page does not load, \
             copy its full URL and paste it below."
                .to_owned()
        }
        (Placement::Setup, SignInPhase::Connected, Some(account)) => {
            format!(
                "Runs can now use Claude, Gemini, GPT, and other models \
                 through OpenRouter ({account})."
            )
        }
        (Placement::Setup, SignInPhase::Connected, None) => {
            "Runs can now use Claude, Gemini, GPT, and other models through \
             OpenRouter."
                .to_owned()
        }
        (Placement::Setup, SignInPhase::Failed, _) => {
            "Try signing in again, or check your OpenRouter account credits \
             and keys."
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
        (
            Placement::Models,
            SignInPhase::Idle | SignInPhase::Connected,
            None,
        ) => "Not signed in to OpenRouter".to_owned(),
    };

    let can_sign_out = active_label.is_some();
    let can_cancel = phase == SignInPhase::Waiting;
    let can_sign_in = phase != SignInPhase::Waiting;
    let has_signin_slot = phase == SignInPhase::Waiting
        || (placement == Placement::Models && can_sign_out);

    let revision = digest((
        placement,
        attempt,
        phase,
        &summary,
        &error,
        &accounts,
        can_sign_in,
        can_cancel,
        can_sign_out,
        has_signin_slot,
    ));

    Index {
        view: View {
            revision,
            placement,
            attempt,
            phase,
            summary,
            error,
            accounts,
            can_sign_in,
            can_cancel,
            can_sign_out,
            has_signin_slot,
        },
        account_ids,
        waiting_url,
        waiting_digest,
    }
}
