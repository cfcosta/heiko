//! heiko-chatgpt's UI half (ADR 0045): the first step of setup, which
//! connects heiko to the person's ChatGPT plan, and the Models screen's
//! accounts.

pub use heiko_ui_plugin::provider::OAUTH_STEP as STEP;
use heiko_ui_plugin::{
    Declaration,
    Manifest,
    UiPlugin,
    ViewCx,
    points::{self, AtApp, AtSetup, LinkState, SetupAt, SetupLink, SetupView},
    provider::{
        OAuthAccountRow,
        OAuthClick,
        PROVIDER,
        handle_oauth_action,
        oauth_button,
        oauth_models_card,
        oauth_paste_input,
        oauth_small_button,
    },
    tree::{ButtonSize, Kind, Node, State},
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

type Do = OAuthClick<Act>;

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

fn button(label: &str, kind: Kind, what: Do) -> Node {
    oauth_button(label, kind, ButtonSize::Medium, what)
}

fn act(label: &str, kind: Kind, act: Act) -> Node {
    button(label, kind, Do::Act { act })
}

/// The account signed in, after the icon of how its plan use stands.
fn account_line(state: State, label: &str, account: &str) -> Node {
    Node::row([Node::status(state, label), Node::text(account)])
}

fn sign_in(label: &str, kind: Kind, consent: bool) -> Node {
    act(
        label,
        kind,
        Act::SignIn {
            account: None,
            consent,
        },
    )
}

fn link(
    state: LinkState,
    above: Option<&str>,
    below: &str,
) -> Option<SetupLink> {
    Some(SetupLink {
        state,
        above: above.map(str::to_owned),
        below: Some(below.to_owned()),
    })
}

/// Setup's first step: connecting heiko to the person's plan.
fn step(_: &AtSetup, view: &mut ViewCx<'_, ChatGptUi>) -> Option<SetupView> {
    let (heading, detail, link, body) = match &view.data.sign_in {
        SignIn::None | SignIn::Failed { .. } => {
            let mut body = vec![
                Node::heading("In the browser"),
                Node::quiet("Needs ChatGPT Plus or Pro."),
            ];
            let steps = [
                "Sign in to ChatGPT",
                "Pick a workspace",
                "Keep the name “heiko”",
                "Allow plan use",
            ];
            body.extend(Node::ruled(steps.into_iter().enumerate().map(
                |(at, step)| {
                    Node::row([
                        Node::num((at + 1).to_string()),
                        Node::text(step),
                    ])
                },
            )));
            body.push(Node::Rule);
            if let SignIn::Failed { error } = &view.data.sign_in {
                body.push(Node::problem(error.clone()));
            }
            body.push(Node::row([oauth_button(
                "Continue with ChatGPT →",
                Kind::Primary,
                ButtonSize::Large,
                Do::Act {
                    act: Act::SignIn {
                        account: None,
                        consent: false,
                    },
                },
            )]));
            body.push(Node::quiet("heiko can't read your conversations"));
            (
                "Connect heiko to ChatGPT",
                "Runs use your ChatGPT plan through OpenAI's Responses API. One \
                 sign-in in the browser; nothing to paste, no key to keep.",
                link(LinkState::Idle, Some("plan usage"), "not connected"),
                body,
            )
        }
        SignIn::Waiting { url } => (
            "Finish in your browser",
            "A ChatGPT page just opened. Allow plan use there and this screen \
             moves on by itself.",
            link(
                LinkState::Waiting,
                Some("plan usage"),
                "waiting for the browser",
            ),
            vec![
                Node::row([
                    button(
                        "Open the page again",
                        Kind::Plain,
                        Do::Open { url: url.clone() },
                    ),
                    act("Cancel", Kind::Ghost, Act::Cancel),
                ]),
                Node::text(
                    "Signing in on another device? Paste the address the \
                     browser ended on.",
                ),
                oauth_paste_input(
                    "chatgpt-callback",
                    "http://localhost:1455/auth/callback?…",
                ),
                Node::quiet(
                    "listening on this machine · nothing is saved until the \
                     browser comes back",
                ),
            ],
        ),
        SignIn::Connected { account } => (
            "You're using your ChatGPT plan",
            "Eligible usage in heiko now counts toward your plan. Pick the model \
             runs start with on the Models screen; you can change it per run.",
            link(LinkState::Connected, None, "connected"),
            vec![
                account_line(State::Met, "Plan use allowed", account),
                Node::row([
                    button("Continue", Kind::Primary, Do::Continue),
                    button(
                        "Manage usage",
                        Kind::Plain,
                        Do::Open {
                            url: USAGE_SETTINGS_URL.into(),
                        },
                    ),
                ]),
            ],
        ),
        SignIn::PlanDisabled { account } => (
            "Allow heiko to use your plan",
            "You're signed in, but plan use wasn't allowed. heiko runs only on \
             your ChatGPT plan, so it can't start a run without it.",
            link(LinkState::Declined, None, "plan use off"),
            vec![
                account_line(State::Ask, "Plan use off", account),
                Node::row([
                    sign_in("Enable ChatGPT plan use", Kind::Primary, true),
                    sign_in("Use another account", Kind::Plain, false),
                ]),
                Node::quiet(
                    "Opens the same ChatGPT page, asking only for plan use · \
                     take it back any time in ChatGPT settings",
                ),
            ],
        ),
        SignIn::NotEligible { account, detail } => (
            "This account can't share its plan",
            "OpenAI says ChatGPT plan use isn't available for this account or \
             workspace. Usually because:",
            link(LinkState::Blocked, None, "not eligible"),
            vec![
                account_line(State::Stopped, "Not eligible", account),
                Node::List {
                    items: [
                        "The plan isn't Plus or Pro",
                        "A workspace admin turned app access off",
                        "Plan use isn't offered in your region yet",
                    ]
                    .into_iter()
                    .map(Node::text)
                    .collect(),
                },
                Node::row([
                    sign_in(
                        "Use another ChatGPT account",
                        Kind::Primary,
                        false,
                    ),
                    button(
                        "Learn more",
                        Kind::Plain,
                        Do::Open {
                            url: PLAN_HELP_URL.into(),
                        },
                    ),
                ]),
                Node::mono(detail.clone()),
            ],
        ),
    };
    Some(SetupView {
        step: STEP,
        at: SetupAt::Model,
        title: "Model".into(),
        tab: Some("ChatGPT".into()),
        heading: heading.into(),
        detail: detail.into(),
        body: Node::stack(body),
        required: true,
        link,
        disabled: None,
    })
}

/// The Models screen's section: the saved sign-ins, the active one
/// marked, and what can be done with each.
fn section(_: &AtApp, view: &mut ViewCx<'_, ChatGptUi>) -> Option<Node> {
    let data = &view.data;
    let active = data.accounts.iter().find(|account| account.active);
    let (line, state) = match (&data.sign_in, active.map(|a| a.state)) {
        (SignIn::Connected { .. }, _) | (_, Some(AccountState::Plan)) => (
            "Runs use your ChatGPT plan",
            Node::status(State::Met, "Connected"),
        ),
        (_, Some(AccountState::PlanDisabled)) => (
            "Plan use isn't enabled. Enable it to run tasks.",
            Node::status(State::Ask, "Plan use off"),
        ),
        (_, Some(AccountState::SignedOut)) => (
            "Sign in again to run tasks.",
            Node::status(State::Idle, "Signed out"),
        ),
        _ => (
            "Sign in to run on your ChatGPT plan.",
            Node::status(State::Idle, "Not signed in"),
        ),
    };
    let add = oauth_small_button(
        if data.accounts.is_empty() {
            "Continue with ChatGPT"
        } else {
            "Add account"
        },
        Kind::Plain,
        Do::Act {
            act: Act::SignIn {
                account: None,
                consent: false,
            },
        },
    );
    let rows = data.accounts.iter().map(|account| OAuthAccountRow {
        status: match account.state {
            AccountState::Plan => Node::status(State::Met, "Plan use enabled"),
            AccountState::PlanDisabled => {
                Node::status(State::Ask, "Plan use not enabled")
            }
            AccountState::SignedOut => Node::status(State::Idle, "Signed out"),
        },
        label: account.label.clone(),
        switch_act: (!account.active).then(|| Act::Switch {
            account: account.id.clone(),
        }),
    });
    let footer = match active {
        Some(active) => {
            let sign_in = |label: &str, consent: bool| {
                oauth_small_button(
                    label,
                    Kind::Primary,
                    Do::Act {
                        act: Act::SignIn {
                            account: None,
                            consent,
                        },
                    },
                )
            };
            let main = match active.state {
                AccountState::Plan => oauth_small_button(
                    "Manage usage",
                    Kind::Plain,
                    Do::Open {
                        url: USAGE_SETTINGS_URL.into(),
                    },
                ),
                AccountState::PlanDisabled => {
                    sign_in("Enable ChatGPT plan use", true)
                }
                AccountState::SignedOut => sign_in("Sign in again", false),
            };
            vec![
                main,
                oauth_small_button(
                    "Sign out",
                    Kind::Ghost,
                    Do::Act { act: Act::SignOut },
                ),
            ]
        }
        None => Vec::new(),
    };
    Some(oauth_models_card(
        state,
        "ChatGPT",
        line,
        Some(add),
        rows,
        footer,
    ))
}
