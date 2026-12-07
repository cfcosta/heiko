//! heiko-google's UI half (ADR 0045): onboarding sign-in step for Google AI
//! Ultra and the Models screen's Google accounts section.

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

type Do = OAuthClick<Act>;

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

fn step(_: &AtSetup, view: &mut ViewCx<'_, GoogleUi>) -> Option<SetupView> {
    let data = &view.data;
    // Show Google as a disabled "Soon" choice in onboarding until OAuth
    // client credentials are configured (or an account/sign-in state already
    // exists), so people see it is on the roadmap without hitting an unusable
    // env-var screen.
    if !data.configured
        && data.accounts.is_empty()
        && matches!(data.sign_in, SignIn::None)
    {
        return Some(SetupView {
            step: STEP,
            at: SetupAt::Model,
            title: "Google".into(),
            tab: None,
            heading: "Connect Google AI Ultra".into(),
            detail: "Coming soon — pending Google OAuth approval.".into(),
            body: Node::stack(Vec::new()),
            required: false,
            link: None,
            disabled: Some("Soon".into()),
        });
    }

    let idle_body = if data.configured {
        vec![oauth_wide_primary(
            "Sign in with Google",
            Do::Act {
                act: Act::SignIn {
                    force_consent: false,
                },
            },
        )]
    } else {
        vec![Node::quiet(format!(
            "Set {} and {} to enable Google AI Ultra sign-in.",
            heiko_ai::google::CLIENT_ID_ENV,
            heiko_ai::google::CLIENT_SECRET_ENV
        ))]
    };

    let (heading, detail, link, body) = oauth_setup_step(
        &data.sign_in,
        OAuthSetupCopy {
            idle_heading: "Connect Google AI Ultra",
            idle_detail: "Sign in with your Google AI Ultra account to run \
                          Gemini models on your plan.",
            idle_body,
            waiting_heading: "Finish signing in in your browser",
            waiting_detail: "Approve Google AI Ultra access in the browser. \
                             If the redirect page does not load, copy its full \
                             URL and paste it below.",
            paste_input_id: "google-paste",
            paste_placeholder: "Paste http://127.0.0.1:8787/oauth2callback?code=…",
            cancel_act: Act::Cancel,
            connected_heading: "Google AI Ultra connected",
            connected_detail: "Runs can now use Gemini models on your Google \
                               AI Ultra plan.",
            failed_heading: "Google sign-in did not finish",
            failed_detail: "Try signing in again, or check that your Google \
                            account is enabled for Google AI Ultra.",
            retry_act: Act::SignIn {
                force_consent: true,
            },
        },
    );

    Some(SetupView {
        step: STEP,
        at: SetupAt::Model,
        title: "Google".into(),
        tab: None,
        heading: heading.into(),
        detail: detail.into(),
        body: Node::stack(body),
        required: false,
        link,
        disabled: None,
    })
}

fn section(_: &AtApp, view: &mut ViewCx<'_, GoogleUi>) -> Option<Node> {
    let data = &view.data;
    let active = data.accounts.iter().find(|a| a.active && a.signed_in);
    let (idle_line, idle_status) = if data.configured {
        ("Not signed in to Google AI Ultra", "Not signed in")
    } else {
        ("Coming soon — pending Google OAuth approval", "Coming soon")
    };
    let (line, state) =
        data.sign_in
            .models_summary(LABEL, active, idle_line, idle_status);

    let add = data.configured.then(|| {
        oauth_small_button(
            if active.is_some() {
                "Add Google account"
            } else {
                "Sign in with Google"
            },
            Kind::Plain,
            Do::Act {
                act: Act::SignIn {
                    force_consent: false,
                },
            },
        )
    });
    let rows = data
        .accounts
        .iter()
        .map(|account| account.row(|account| Act::Switch { account }));
    let footer = if active.is_some() {
        vec![
            oauth_small_button(
                "Manage connections",
                Kind::Plain,
                Do::Open {
                    url: heiko_ai::google::CONNECTIONS_URL.into(),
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

    Some(oauth_models_card(state, LABEL, line, add, rows, footer))
}
