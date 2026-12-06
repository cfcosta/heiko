//! heiko-openrouter's UI half (ADR 0045): onboarding sign-in step for
//! OpenRouter and the Models screen's OpenRouter accounts section.

use heiko_ui_plugin::{
    Declaration,
    Manifest,
    UiPlugin,
    ViewCx,
    points::{self, AtApp, AtSetup, LinkState, SetupAt, SetupLink, SetupView},
    provider::PROVIDER,
    tree::{ButtonSize, Kind, Node, State, Tone},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::NAME;

/// What heiko-openrouter knows across repositories, from its host half.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Data {
    pub sign_in: SignIn,
    pub accounts: Vec<Account>,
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

/// A saved OpenRouter sign-in.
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
    SignIn,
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
    sized(label, kind, ButtonSize::default(), what)
}

fn small(label: &str, kind: Kind, what: Do) -> Node {
    sized(label, kind, ButtonSize::Small, what)
}

fn sized(label: &str, kind: Kind, size: ButtonSize, what: Do) -> Node {
    Node::Button {
        label: label.into(),
        action: CLICK.into(),
        args: serde_json::to_value(what).unwrap_or_default(),
        kind,
        icon: None,
        size,
        wide: false,
    }
}

fn status(state: State, label: &str) -> Node {
    Node::Status {
        state,
        count: None,
        label: Some(label.into()),
    }
}

fn problem(error: &str) -> Node {
    Node::row([status(State::Stopped, "Failed"), Node::text(error)])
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
    }
}

fn step(_: &AtSetup, view: &mut ViewCx<'_, OpenRouterUi>) -> Option<SetupView> {
    let data = &view.data;
    let (heading, detail, link, body) = match &data.sign_in {
        SignIn::None => (
            "Connect OpenRouter",
            "Sign in with OpenRouter in your browser to run Claude, Gemini, \
             GPT, DeepSeek, and more through one account.",
            Some(SetupLink {
                state: LinkState::Idle,
                above: None,
                below: Some("not connected".into()),
            }),
            vec![primary(
                "Sign in with OpenRouter",
                Do::Act { act: Act::SignIn },
            )],
        ),
        SignIn::Waiting { url } => (
            "Finish signing in in your browser",
            "Approve access on OpenRouter. If the redirect page does not load, \
             copy its full URL and paste it below.",
            Some(SetupLink {
                state: LinkState::Waiting,
                above: Some("waiting".into()),
                below: Some("in browser".into()),
            }),
            vec![
                Node::Input {
                    id: "openrouter-paste".into(),
                    placeholder: Some(
                        "Paste http://127.0.0.1:8788/oauth2callback?code=…"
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
                        Kind::Plain,
                        Do::Open { url: url.clone() },
                    ),
                    button("Cancel", Kind::Ghost, Do::Act { act: Act::Cancel }),
                ]),
            ],
        ),
        SignIn::Connected { account } => (
            "OpenRouter connected",
            "Runs can now use Claude, Gemini, GPT, and other models through \
             OpenRouter.",
            Some(SetupLink {
                state: LinkState::Connected,
                above: Some("connected".into()),
                below: Some(account.clone()),
            }),
            vec![primary("Continue", Do::Continue)],
        ),
        SignIn::Failed { error } => (
            "OpenRouter sign-in did not finish",
            "Try signing in again, or check your OpenRouter account credits \
             and keys.",
            Some(SetupLink {
                state: LinkState::Failed,
                above: Some("failed".into()),
                below: Some("try again".into()),
            }),
            vec![
                problem(error),
                primary("Try again", Do::Act { act: Act::SignIn }),
            ],
        ),
    };

    Some(SetupView {
        step: STEP,
        at: SetupAt::Model,
        title: "OpenRouter".into(),
        tab: Some("OpenRouter".into()),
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
    let (line, state) = match (&data.sign_in, active) {
        (_, Some(account)) => (
            format!("Runs use OpenRouter ({})", account.label),
            status(State::Met, "Connected"),
        ),
        (SignIn::Connected { account }, None) => (
            format!("Runs use OpenRouter ({account})"),
            status(State::Met, "Connected"),
        ),
        (SignIn::Waiting { .. }, _) => (
            "Waiting for OpenRouter sign-in in your browser…".into(),
            status(State::Working, "Signing in"),
        ),
        (SignIn::Failed { error }, _) => (
            format!("OpenRouter sign-in failed: {error}"),
            status(State::Stopped, "Failed"),
        ),
        (SignIn::None, None) => (
            "Not signed in to OpenRouter".into(),
            status(State::Idle, "Not signed in"),
        ),
    };

    let add = small(
        if active.is_some() {
            "Add OpenRouter account"
        } else {
            "Sign in with OpenRouter"
        },
        Kind::Plain,
        Do::Act { act: Act::SignIn },
    );

    let mut children = vec![
        Node::row([
            state,
            Node::Rich {
                text: "**OpenRouter**".into(),
            },
            Node::Spacer,
            add,
        ]),
        Node::Toned {
            text: line,
            tone: Tone::Neutral,
            mono: false,
        },
    ];

    for account in &data.accounts {
        children.push(Node::Rule);
        let mut row = vec![
            if account.active && account.signed_in {
                status(State::Met, "Active")
            } else if account.signed_in {
                status(State::Done, "Signed in")
            } else {
                status(State::Idle, "Signed out")
            },
            Node::text(account.label.clone()),
            Node::Spacer,
        ];
        if account.signed_in && !account.active {
            row.push(small(
                "Switch",
                Kind::Ghost,
                Do::Act {
                    act: Act::Switch {
                        account: account.id.clone(),
                    },
                },
            ));
        }
        children.push(Node::row(row));
    }

    if active.is_some() {
        children.push(Node::Rule);
        children.push(Node::row([
            small(
                "Manage keys",
                Kind::Plain,
                Do::Open {
                    url: heiko_ai::openrouter::KEYS_URL.into(),
                },
            ),
            small(
                "Add credits",
                Kind::Plain,
                Do::Open {
                    url: heiko_ai::openrouter::CREDITS_URL.into(),
                },
            ),
            small("Sign out", Kind::Ghost, Do::Act { act: Act::SignOut }),
        ]));
    }

    Some(Node::Card { children })
}
