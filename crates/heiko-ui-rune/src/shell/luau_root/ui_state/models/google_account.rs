#![allow(dead_code, unused_imports)]
pub(crate) mod types {
    // Google AI Ultra onboarding and Models-page account selection contract.
    //
    // Ordinary layout, account selection, and sign-in/sign-out intents belong to
    // the client while preserving the exact `force_consent` choice. Browser
    // launch, pasted OAuth callbacks, and external links stay in the trusted
    // native sign-in slot so tokens and callback URLs never enter client view
    // data.

    use heiko_ui_client::oauth_account::{
        CoreAction,
        CoreState,
        bind_oauth_core,
    };
    pub use heiko_ui_client::oauth_account::{
        Placement,
        SignedInAccountRow as AccountRow,
    };
    use serde::{Deserialize, Serialize};

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum SignInPhase {
        Unconfigured,
        Idle,
        Waiting,
        Connected,
        Failed,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct View {
        pub revision: String,
        pub placement: Placement,
        pub attempt: u64,
        pub configured: bool,
        pub phase: SignInPhase,
        pub summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub error: Option<String>,
        pub accounts: Vec<AccountRow>,
        pub can_sign_in: bool,
        pub can_retry_force_consent: bool,
        pub can_cancel: bool,
        pub can_sign_out: bool,
        pub has_signin_slot: bool,
    }
}
// Computer-local Google AI Ultra onboarding and Models-page account adapter.
//
// Projects allowlisted account metadata and sign-in phase to the Luau client
// while preserving exact `force_consent` choices and keeping browser launch,
// pasted OAuth callbacks, and external links in a trusted native slot anchored
// to `(provider = "heiko-google", attempt)`.
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use heiko_ui_state::route::Route;
use rune::El;
use serde_json::{Value, json};
pub(crate) use types::*;

pub(crate) use self::types::{AccountRow, Placement, SignInPhase, View};
use crate::{
    shell::luau_root::{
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
    },
    state::RuneShellState,
};

pub(crate) const PLUGIN: &str = "heiko-google";
pub(crate) const STEP: &str = "sign-in";
pub(crate) const SIGNIN_SLOT: &str = "native/google-signin";
pub(crate) const PASTE_INPUT_ID: &str = "google-paste";

pub(crate) const CONFIG: OAuthProviderConfig = OAuthProviderConfig {
    plugin: PLUGIN,
    step: STEP,
    slot_dom_key: "google-signin-slot",
    paste_input_id: PASTE_INPUT_ID,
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
pub(crate) const ADAPTER: OAuthAccountAdapter =
    OAuthAccountAdapter::new(&CONFIG);
const MODELS_LINKS: &[OAuthExternalLink] = &[OAuthExternalLink {
    label: "Manage connections",
    key: "google-manage-connections",
    url: heiko_ai::google::CONNECTIONS_URL,
}];

/// Native-only attempt anchor that drops late or wrong-provider callbacks after
/// cancel, retry, or provider/placement switches.
#[derive(Debug, Default)]
pub(crate) struct Tracker {
    pub(crate) inner: Arc<Mutex<OAuthTracker<Placement>>>,
}

impl Tracker {
    pub(crate) fn lock(
        &self,
    ) -> std::sync::MutexGuard<'_, OAuthTracker<Placement>> {
        self.inner.lock().expect("google tracker")
    }

    pub(crate) fn sync_without_clearing(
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

    pub(crate) fn sync(
        &mut self,
        state: &mut RuneShellState,
        index: Option<&Index>,
    ) {
        if self.sync_without_clearing(index) {
            clear_paste(state);
        }
    }

    pub(crate) fn on_sign_in(&mut self, state: &mut RuneShellState) -> u64 {
        self.lock().on_sign_in(&CONFIG, state, None)
    }
}

pub(crate) fn clear_paste(state: &mut RuneShellState) {
    ADAPTER.clear_paste(state);
}

pub(crate) fn computer_local(state: &RuneShellState) -> bool {
    ADAPTER.computer_local(state)
}

pub(crate) fn placement(route: &Route) -> Option<Placement> {
    ADAPTER.placement(route, Placement::Setup, Placement::Models)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Index {
    pub(crate) view: View,
    pub(crate) account_ids: BTreeMap<String, String>,
    waiting_url: Option<String>,
    pub(crate) waiting_digest: Option<String>,
}

impl Index {
    pub(crate) fn capture(
        state: &RuneShellState,
        tracker: &Tracker,
    ) -> Option<Self> {
        if !computer_local(state) {
            return None;
        }
        state.with_workspace(|workspace| {
            let placement = placement(workspace.route())?;
            let raw = crate::shell::luau_root::plugin_helpers::catalog_plugin_data_raw(
                workspace, PLUGIN,
            );
            Some(project(placement, raw, tracker))
        })
    }

    pub(crate) fn draw(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        tracker: &Arc<Mutex<Tracker>>,
    ) -> Option<El> {
        let inner = Arc::clone(&tracker.lock().expect("google tracker").inner);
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

fn project(
    placement: Placement,
    raw: Option<&Value>,
    tracker: &Tracker,
) -> Index {
    let configured = raw
        .and_then(|value| value.get("configured"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let (account_ids, raw_accounts, active_label) =
        oauth_adapter::parse_simple_accounts(&ADAPTER, raw);
    let accounts: Vec<AccountRow> = raw_accounts
        .into_iter()
        .map(|row| AccountRow {
            id: row.id,
            revision: row.revision,
            label: row.label,
            active: row.active,
            signed_in: row.signed_in,
        })
        .collect();

    let parsed = {
        let guard = tracker.lock();
        oauth_adapter::parse_simple_sign_in(&ADAPTER, raw, &guard)
    };
    let phase = match parsed.phase {
        oauth_adapter::SimpleSignInPhase::Waiting => SignInPhase::Waiting,
        oauth_adapter::SimpleSignInPhase::Connected => SignInPhase::Connected,
        oauth_adapter::SimpleSignInPhase::Failed => SignInPhase::Failed,
        oauth_adapter::SimpleSignInPhase::IdleOrActive => {
            if active_label.is_some() {
                SignInPhase::Connected
            } else if configured {
                SignInPhase::Idle
            } else {
                SignInPhase::Unconfigured
            }
        }
    };
    let attempt = parsed.attempt;
    let waiting_url = parsed.waiting_url;
    let waiting_digest = parsed.waiting_digest;
    let error = parsed.error;
    let connected_account = parsed.connected_account;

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
