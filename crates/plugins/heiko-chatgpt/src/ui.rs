//! heiko-chatgpt's UI half (ADR 0045): shared sign-in state and actions.

pub use heiko_ui_plugin::provider::OAUTH_STEP as STEP;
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

/// Where ChatGPT says what usage counts toward the plan.
pub const USAGE_SETTINGS_URL: &str = heiko_ai::chatgpt::USAGE_SETTINGS_URL;

/// Where OpenAI says who may use their plan in apps.
pub const PLAN_HELP_URL: &str = "https://help.openai.com";

/// What heiko-chatgpt knows across repositories, from its host half.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Data {
    pub sign_in: SignIn,
    /// The saved sign-ins, by label.
    pub accounts: Vec<Account>,
}

/// How signing in stands.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SignIn {
    /// Nothing to run on yet.
    #[default]
    None,
    /// A sign-in is open in the browser at `url`; its redirect can also
    /// be pasted.
    Waiting {
        url: String,
    },
    /// Runs use `account`'s plan.
    Connected {
        account: String,
    },
    /// Signed in as `account`, without plan usage.
    PlanDisabled {
        account: String,
    },
    /// Signed in, but OpenAI says plan use is not available to this
    /// account or workspace (`Recovery::Restricted`); `detail` is the
    /// refusal as OpenAI sent it.
    NotEligible {
        account: String,
        detail: String,
    },
    Failed {
        error: String,
    },
}

/// A saved sign-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub label: String,
    pub state: AccountState,
    /// The account heiko signs in with.
    pub active: bool,
}

/// A saved sign-in's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccountState {
    Plan,
    PlanDisabled,
    SignedOut,
}

/// What the UI asks the host half.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Act {
    /// Signs in in the browser: `account` again, or a new sign-in;
    /// `consent` asks again for plan usage.
    SignIn {
        account: Option<String>,
        consent: bool,
    },
    /// Finishes the sign-in waiting with the redirect pasted.
    Callback { url: String },
    /// Stops the sign-in waiting.
    Cancel,
    /// Makes `account` the one heiko signs in with.
    Switch { account: String },
    /// Signs the active account out.
    SignOut,
}

/// heiko-chatgpt with its UI.
#[derive(Debug, Clone, Copy, Default)]
pub struct ChatGptUi;

impl UiPlugin for ChatGptUi {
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
            .network(&["chatgpt.com", "auth.openai.com"])
            .secrets(&["chatgpt"])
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

/// Onboarding step metadata for ChatGPT; Luau renders the sign-in UI.
fn step(_: &AtSetup, _: &mut ViewCx<'_, ChatGptUi>) -> Option<SetupView> {
    Some(SetupView {
        step: STEP,
        at: SetupAt::Model,
        title: "Model".into(),
        tab: Some("ChatGPT".into()),
        heading: "Connect heiko to ChatGPT".into(),
        detail: String::new(),
        body: Node::stack(Vec::new()),
        required: true,
        link: None,
        disabled: None,
    })
}
