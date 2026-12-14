//! heiko-openrouter's UI half (ADR 0045): shared sign-in state and actions.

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

use crate::{LABEL, NAME};

/// What heiko-openrouter knows across repositories, from its host half.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Data {
    pub sign_in: SignIn,
    pub accounts: Vec<Account>,
}

/// What the UI asks the host half.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Act {
    SignIn,
    Callback { url: String },
    Cancel,
    Switch { account: String },
    SignOut,
}

/// heiko-openrouter with its UI.
#[derive(Debug, Clone, Copy, Default)]
pub struct OpenRouterUi;

impl UiPlugin for OpenRouterUi {
    type State = ();
    type Data = Data;
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        NAME
    }

    fn declaration(&self) -> Declaration {
        Declaration::new()
            .before(&["heiko-google"])
            .fills(&[PROVIDER.name()])
            .network(&["openrouter.ai"])
            .secrets(&["openrouter"])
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

/// Onboarding step metadata for OpenRouter; Luau renders the sign-in UI.
fn step(_: &AtSetup, _: &mut ViewCx<'_, OpenRouterUi>) -> Option<SetupView> {
    Some(SetupView {
        step: STEP,
        at: SetupAt::Model,
        title: LABEL.into(),
        tab: Some(LABEL.into()),
        heading: "Connect OpenRouter".into(),
        detail: String::new(),
        body: Node::stack(Vec::new()),
        required: false,
        link: None,
        disabled: None,
    })
}
