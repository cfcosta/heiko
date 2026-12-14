//! heiko-google's UI half (ADR 0045): shared sign-in state and actions.

pub use heiko_ui_plugin::provider::{
    OAUTH_STEP as STEP,
    OAuthAccount as Account,
    OAuthSignIn as SignIn,
};
use heiko_ui_plugin::{
    Declaration,
    Manifest,
    UiPlugin,
    ViewCx,
    points::{self, AtSetup, SetupAt, SetupView},
    provider::{PROVIDER, handle_oauth_action},
    tree::Node,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::NAME;

/// What heiko-google knows across repositories, from its host half.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Data {
    pub sign_in: SignIn,
    pub accounts: Vec<Account>,
    /// Whether `HEIKO_GOOGLE_CLIENT_ID` and `HEIKO_GOOGLE_CLIENT_SECRET` are
    /// configured on the host.
    #[serde(default)]
    pub configured: bool,
}

/// What the UI asks the host half.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Act {
    SignIn { force_consent: bool },
    Callback { url: String },
    Cancel,
    Switch { account: String },
    SignOut,
}

/// heiko-google with its UI.
#[derive(Debug, Clone, Copy, Default)]
pub struct GoogleUi;

impl UiPlugin for GoogleUi {
    type State = ();
    type Data = Data;
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        NAME
    }

    fn declaration(&self) -> Declaration {
        Declaration::new()
            .fills(&[PROVIDER.name()])
            .network(&[
                "accounts.google.com",
                "oauth2.googleapis.com",
                "generativelanguage.googleapis.com",
            ])
            .secrets(&["google"])
            .computer_only()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(points::SETUP, step)
    }

    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        handle_oauth_action(action, args, &view.handle, |url| Act::Callback {
            url,
        });
    }
}

/// Onboarding step metadata for Google AI Ultra; Luau renders the sign-in UI.
fn step(_: &AtSetup, view: &mut ViewCx<'_, GoogleUi>) -> Option<SetupView> {
    let data = &view.data;
    // Show Google as a disabled "Soon" choice in onboarding until OAuth
    // client credentials are configured (or an account/sign-in state already
    // exists), so people see it is on the roadmap without hitting an unusable
    // env-var screen.
    let disabled = (!data.configured
        && data.accounts.is_empty()
        && matches!(data.sign_in, SignIn::None))
    .then(|| "Soon".into());

    Some(SetupView {
        step: STEP,
        at: SetupAt::Model,
        title: "Google".into(),
        tab: None,
        heading: "Connect Google AI Ultra".into(),
        detail: String::new(),
        body: Node::stack(Vec::new()),
        required: false,
        link: None,
        disabled,
    })
}
