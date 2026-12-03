//! heiko-google's UI half (ADR 0045): onboarding sign-in step for Google AI
//! Ultra and the Models screen's Google accounts section.

use heiko_ui_plugin::{
    Declaration,
    Manifest,
    UiPlugin,
    ViewCx,
    points::{self, AtApp, AtSetup, LinkState, SetupAt, SetupLink, SetupView},
    provider::PROVIDER,
    tree::{ButtonSize, Kind, MarkState, Node, Tone},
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

/// How signing in stands.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SignIn {
    #[default]
    None,
    Waiting {
        url: String,
    },
    Connected {
        account: String,
    },
    Failed {
        error: String,
    },
}

/// A saved Google sign-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub label: String,
    pub signed_in: bool,
    pub active: bool,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "click", rename_all = "snake_case")]
enum Do {
    Act { act: Act },
    Open { url: String },
    Continue,
}

/// The name of its setup step.
pub const STEP: &str = "sign-in";

const CLICK: &str = "click";
const PASTE: &str = "paste";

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
        let handle = &view.handle;
        match action {
            PASTE => {
                let url = args.get("text").and_then(Value::as_str);
                if let Some(url) = url.map(str::trim).filter(|u| !u.is_empty())
                {
                    handle.act(Act::Callback {
                        url: url.to_owned(),
                    });
                }
            }
            CLICK => match serde_json::from_value::<Do>(args.clone()) {
                Ok(Do::Act { act }) => handle.act(act),
                Ok(Do::Open { url }) => handle.open_url(url),
                Ok(Do::Continue) => handle.setup_done(),
                Err(_) => {}
            },
            _ => {}
        }
    }
}

fn button(label: &str, kind: Kind, what: Do) -> Node {
    Node::Button {
        label: label.into(),
        action: CLICK.into(),
        args: serde_json::to_value(what).unwrap_or_default(),
        kind,
        icon: None,
        size: ButtonSize::default(),
        wide: false,
        detail: None,
    }
}

fn primary(label: &str, what: Do) -> Node {
    Node::Button {
        label: label.into(),
        action: CLICK.into(),
        args: serde_json::to_value(what).unwrap_or_default(),
        kind: Kind::Primary,
        icon: None,
        size: ButtonSize::Large,
        wide: true,
        detail: None,
    }
}

fn step(_: &AtSetup, view: &mut ViewCx<'_, GoogleUi>) -> Option<SetupView> {
    let data = &view.data;
    // Hide the Google onboarding step until OAuth client credentials are
    // configured (or an account/sign-in state already exists) so fresh
    // installs do not show an unusable env-var prompt.
    if !data.configured
        && data.accounts.is_empty()
        && matches!(data.sign_in, SignIn::None)
    {
        return None;
    }
    let (heading, detail, link, body) = match &data.sign_in {
        SignIn::None => {
            let mut nodes = Vec::new();
            if data.configured {
                nodes.push(primary(
                    "Sign in with Google",
                    Do::Act {
                        act: Act::SignIn {
                            force_consent: false,
                        },
                    },
                ));
            } else {
                nodes.push(Node::Toned {
                    text: format!(
                        "Set {} and {} to enable Google AI Ultra sign-in.",
                        heiko_ai::google::CLIENT_ID_ENV,
                        heiko_ai::google::CLIENT_SECRET_ENV
                    ),
                    tone: Tone::Neutral,
                    mono: false,
                });
            }
            (
                "Connect Google AI Ultra",
                "Sign in with your Google AI Ultra account to run Gemini \
                 models on your plan.",
                Some(SetupLink {
                    state: LinkState::Idle,
                    above: None,
                    below: Some("not connected".into()),
                }),
                nodes,
            )
        }
        SignIn::Waiting { url } => (
            "Finish signing in in your browser",
            "Approve Google AI Ultra access in the browser. If the redirect \
             page does not load, copy its full URL and paste it below.",
            Some(SetupLink {
                state: LinkState::Waiting,
                above: Some("waiting".into()),
                below: Some("in browser".into()),
            }),
            vec![
                Node::Input {
                    id: "google-paste".into(),
                    placeholder: Some(
                        "Paste http://127.0.0.1:8787/oauth2callback?code=…"
                            .into(),
                    ),
                    multiline: false,
                    submit: Some(PASTE.into()),
                    keep: false,
                    secret: true,
                    focus: None,
                },
                Node::row([
                    button(
                        "Open browser again",
                        Kind::Secondary,
                        Do::Open { url: url.clone() },
                    ),
                    button(
                        "Cancel",
                        Kind::Secondary,
                        Do::Act { act: Act::Cancel },
                    ),
                ]),
            ],
        ),
        SignIn::Connected { account } => (
            "Google AI Ultra connected",
            "Runs can now use Gemini models on your Google AI Ultra plan.",
            Some(SetupLink {
                state: LinkState::Connected,
                above: Some("connected".into()),
                below: Some(account.clone()),
            }),
            vec![primary("Continue", Do::Continue)],
        ),
        SignIn::Failed { error } => (
            "Google sign-in did not finish",
            "Try signing in again, or check that your Google account is \
             enabled for Google AI Ultra.",
            Some(SetupLink {
                state: LinkState::Failed,
                above: Some("failed".into()),
                below: Some("try again".into()),
            }),
            vec![
                Node::Toned {
                    text: error.clone(),
                    tone: Tone::Bad,
                    mono: false,
                },
                primary(
                    "Try again",
                    Do::Act {
                        act: Act::SignIn {
                            force_consent: true,
                        },
                    },
                ),
            ],
        ),
    };

    Some(SetupView {
        step: STEP,
        at: SetupAt::Model,
        title: "Google".into(),
        heading: heading.into(),
        detail: detail.into(),
        body: Node::stack(body),
        required: false,
        link,
    })
}

fn section(_: &AtApp, view: &mut ViewCx<'_, GoogleUi>) -> Option<Node> {
    let data = &view.data;
    let active = data.accounts.iter().find(|a| a.active && a.signed_in);
    let (line, state) = match (&data.sign_in, active) {
        (SignIn::Connected { account }, _) => (
            format!("Runs use Google AI Ultra ({account})"),
            MarkState::Met,
        ),
        (_, Some(account)) => (
            format!("Runs use Google AI Ultra ({})", account.label),
            MarkState::Met,
        ),
        (SignIn::Waiting { .. }, _) => (
            "Waiting for Google sign-in in your browser…".into(),
            MarkState::Working,
        ),
        (SignIn::Failed { error }, _) => (
            format!("Google sign-in failed: {error}"),
            MarkState::Failing,
        ),
        (SignIn::None, None) => (
            if data.configured {
                "Not signed in to Google AI Ultra".into()
            } else {
                format!(
                    "Set {} and {} to sign in with Google AI Ultra",
                    heiko_ai::google::CLIENT_ID_ENV,
                    heiko_ai::google::CLIENT_SECRET_ENV
                )
            },
            MarkState::Idle,
        ),
    };

    let add = data.configured.then(|| {
        button(
            if active.is_some() {
                "Add Google account"
            } else {
                "Sign in with Google"
            },
            Kind::Secondary,
            Do::Act {
                act: Act::SignIn {
                    force_consent: false,
                },
            },
        )
    });
    let mut header_row = vec![
        Node::Mark { state, count: None },
        Node::Rich {
            text: "**Google AI Ultra**".into(),
        },
        Node::Spacer,
    ];
    if let Some(add_btn) = add {
        header_row.push(add_btn);
    }
    let mut children = vec![
        Node::row(header_row),
        Node::Toned {
            text: line,
            tone: Tone::Neutral,
            mono: false,
        },
    ];

    for account in &data.accounts {
        children.push(Node::Rule);
        let pick = if account.active && account.signed_in {
            Node::Toned {
                text: "active".into(),
                tone: Tone::Good,
                mono: true,
            }
        } else if account.signed_in {
            button(
                "switch",
                Kind::Secondary,
                Do::Act {
                    act: Act::Switch {
                        account: account.id.clone(),
                    },
                },
            )
        } else {
            Node::Toned {
                text: "signed out".into(),
                tone: Tone::Neutral,
                mono: true,
            }
        };
        children.push(Node::row([
            Node::text(account.label.clone()),
            Node::Spacer,
            pick,
        ]));
    }

    if active.is_some() {
        children.push(Node::Rule);
        children.push(Node::row([
            button(
                "Manage connections",
                Kind::Secondary,
                Do::Open {
                    url: heiko_ai::google::CONNECTIONS_URL.into(),
                },
            ),
            button("Sign out", Kind::Danger, Do::Act { act: Act::SignOut }),
        ]));
    }

    Some(Node::Card { children })
}
