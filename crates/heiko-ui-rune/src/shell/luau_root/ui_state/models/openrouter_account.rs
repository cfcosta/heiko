#![allow(dead_code, unused_imports)]
pub(crate) mod types {
    // OpenRouter onboarding and Models-page account selection contract.
    //
    // Ordinary layout, account selection, and sign-in/sign-out intents belong to
    // the client. Browser launch, pasted OAuth callbacks, and external links stay
    // in the trusted native sign-in slot so tokens and callback URLs never enter
    // client view data.

    pub use heiko_ui_client::oauth_account::Placement;
    use heiko_ui_client::oauth_account::{
        CoreAction,
        CoreState,
        OAuthAccountRow,
        bind_oauth_core,
    };
    use serde::{Deserialize, Serialize};

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum SignInPhase {
        Idle,
        Waiting,
        Connected,
        Failed,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct AccountRow {
        pub id: String,
        pub revision: String,
        pub label: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub detail: Option<String>,
        pub active: bool,
        pub signed_in: bool,
    }

    impl OAuthAccountRow for AccountRow {
        fn id(&self) -> &str {
            &self.id
        }

        fn revision(&self) -> &str {
            &self.revision
        }

        fn is_active(&self) -> bool {
            self.active
        }

        fn can_switch_to(&self) -> bool {
            self.signed_in && !self.active
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct View {
        pub revision: String,
        pub placement: Placement,
        pub attempt: u64,
        pub phase: SignInPhase,
        pub summary: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub error: Option<String>,
        pub accounts: Vec<AccountRow>,
        pub can_sign_in: bool,
        pub can_cancel: bool,
        pub can_sign_out: bool,
        pub has_signin_slot: bool,
    }
}
// Computer-local OpenRouter onboarding and Models-page account adapter.
//
// Projects allowlisted account metadata and sign-in phase to the Luau client
// while keeping browser launch, pasted OAuth callbacks, and external links in
// a trusted native slot anchored to `(provider = "heiko-openrouter", attempt)`.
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

pub(crate) const PLUGIN: &str = "heiko-openrouter";
pub(crate) const STEP: &str = "sign-in";
pub(crate) const SIGNIN_SLOT: &str = "native/openrouter-signin";
pub(crate) const PASTE_INPUT_ID: &str = "openrouter-paste";

pub(crate) const CONFIG: OAuthProviderConfig = OAuthProviderConfig {
    plugin: PLUGIN,
    step: STEP,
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
pub(crate) const ADAPTER: OAuthAccountAdapter =
    OAuthAccountAdapter::new(&CONFIG);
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
pub(crate) struct Tracker {
    pub(crate) inner: Arc<Mutex<OAuthTracker<Placement>>>,
}

impl Tracker {
    pub(crate) fn lock(
        &self,
    ) -> std::sync::MutexGuard<'_, OAuthTracker<Placement>> {
        self.inner.lock().expect("openrouter tracker")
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

fn project(
    placement: Placement,
    raw: Option<&Value>,
    tracker: &Tracker,
) -> Index {
    let (account_ids, raw_accounts, active_label) =
        oauth_adapter::parse_simple_accounts(&ADAPTER, raw);
    let accounts: Vec<AccountRow> = raw_accounts
        .into_iter()
        .map(|row| {
            let detail = if row.active && row.signed_in {
                Some("Active".to_owned())
            } else if row.signed_in {
                Some("Signed in".to_owned())
            } else {
                Some("Signed out".to_owned())
            };
            AccountRow {
                id: row.id,
                revision: row.revision,
                label: row.label,
                detail,
                active: row.active,
                signed_in: row.signed_in,
            }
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
            } else {
                SignInPhase::Idle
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
