//! heiko-openrouter's UI half (ADR 0045): onboarding sign-in step for
//! OpenRouter and the Models screen's OpenRouter accounts section.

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
    points::{self, AtApp, AtSetup, SetupAt, SetupView},
    provider::{
        OAuthClick,
        OAuthSetupCopy,
        PROVIDER,
        handle_oauth_action,
        oauth_models_card,
        oauth_setup_step,
        oauth_small_button,
        oauth_wide_primary,
    },
    tree::{Kind, Node},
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

type Do = OAuthClick<Act>;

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
        Manifest::new()
            .contribute(points::SETUP, step)
            .contribute(points::MODELS, section)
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

fn step(_: &AtSetup, view: &mut ViewCx<'_, OpenRouterUi>) -> Option<SetupView> {
    let data = &view.data;
    let (heading, detail, link, body) = oauth_setup_step(
        &data.sign_in,
        OAuthSetupCopy {
            idle_heading: "Connect OpenRouter",
            idle_detail: "Sign in with OpenRouter in your browser to run \
                          Claude, Gemini, GPT, DeepSeek, and more through one \
                          account.",
            idle_body: vec![oauth_wide_primary(
                "Sign in with OpenRouter",
                Do::Act { act: Act::SignIn },
            )],
            waiting_heading: "Finish signing in in your browser",
            waiting_detail: "Approve access on OpenRouter. If the redirect \
                             page does not load, copy its full URL and paste \
                             it below.",
            paste_input_id: "openrouter-paste",
            paste_placeholder: "Paste http://127.0.0.1:8788/oauth2callback?code=…",
            cancel_act: Act::Cancel,
            connected_heading: "OpenRouter connected",
            connected_detail: "Runs can now use Claude, Gemini, GPT, and other \
                               models through OpenRouter.",
            failed_heading: "OpenRouter sign-in did not finish",
            failed_detail: "Try signing in again, or check your OpenRouter \
                            account credits and keys.",
            retry_act: Act::SignIn,
        },
    );

    Some(SetupView {
        step: STEP,
        at: SetupAt::Model,
        title: LABEL.into(),
        tab: Some(LABEL.into()),
        heading: heading.into(),
        detail: detail.into(),
        body: Node::stack(body),
        required: false,
        link,
        disabled: None,
    })
}

fn section(_: &AtApp, view: &mut ViewCx<'_, OpenRouterUi>) -> Option<Node> {
    let data = &view.data;
    let active = data.accounts.iter().find(|a| a.active && a.signed_in);
    let (line, state) = data.sign_in.models_summary(
        LABEL,
        active,
        "Not signed in to OpenRouter",
        "Not signed in",
    );

    let add = oauth_small_button(
        if active.is_some() {
            "Add OpenRouter account"
        } else {
            "Sign in with OpenRouter"
        },
        Kind::Plain,
        Do::Act { act: Act::SignIn },
    );
    let rows = data
        .accounts
        .iter()
        .map(|account| account.row(|account| Act::Switch { account }));
    let footer = if active.is_some() {
        vec![
            oauth_small_button(
                "Manage keys",
                Kind::Plain,
                Do::Open {
                    url: heiko_ai::openrouter::KEYS_URL.into(),
                },
            ),
            oauth_small_button(
                "Add credits",
                Kind::Plain,
                Do::Open {
                    url: heiko_ai::openrouter::CREDITS_URL.into(),
                },
            ),
            oauth_small_button(
                "Sign out",
                Kind::Ghost,
                Do::Act { act: Act::SignOut },
            ),
        ]
    } else {
        Vec::new()
    };

    Some(oauth_models_card(
        state,
        LABEL,
        line,
        Some(add),
        rows,
        footer,
    ))
}
