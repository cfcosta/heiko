//! The screens the workspace can show, and how they read in the title
//! bar and on the phone's tab bar.

use heiko_agent::tool::RunId;
pub use heiko_ui_client::route::{InboxSelection, IssuesView, Tab};
use heiko_ui_client::{
    ContractError,
    ContributionId,
    PackageId,
    route as client,
};

use crate::{pairing::PairStep, setup::SetupStep};

/// The parameter a plugin's page of a workspace carries: the workspace's
/// id.
pub const OWNER_PARAM: &str = "owner";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// The active owner's waiting or resolved items.
    Inbox {
        /// The Done tab, not Waiting.
        done: bool,
        /// The row that is selected, by its item's id. None is the
        /// first on a desktop, and the list alone on a phone, where an
        /// item opens to its answer.
        item: Option<InboxSelection>,
    },
    Run(RunId),
    /// A new run's composer.
    NewRun,
    /// Conversations in the selected workspace, including closed sessions.
    Conversations,
    More,
    Plugins,
    /// First sign-in and optional repository import.
    Setup(SetupStep),
    /// A phone pairing with the heiko on a computer, or failing to reach
    /// it.
    Pair(PairStep),
    /// A run's Review & ship screen (ADR 0082): from review through its
    /// pull request set to merge.
    PullRequest(RunId),
    /// Model settings: defaults, what the picker shows, what to ask about.
    Models,
    /// The accounts of the Models screen on a page of their own, as a
    /// phone shows them: its Models screen has the height for the
    /// models alone. A wider window draws the Models screen for it.
    Accounts,
    /// Registered personal checkouts.
    Repositories,
    /// Active work (ADR 0080): every open run of every workspace, by what
    /// needs the person, what works and what is idle.
    Active,
    /// The current tracker, as a board or list.
    Issues {
        view: IssuesView,
        /// The column a phone shows, by id: it shows one at a time.
        /// None is the one the board opens on.
        column: Option<String>,
        /// The active filters, by id, combined together.
        filters: std::collections::BTreeSet<String>,
    },
    /// An issue of the open workspace, by id: one with runs shows its
    /// newest run's tab, as [`Route::Run`] of that run does; one with
    /// none shows the new run's composer under its head.
    Issue {
        issue: String,
    },
    /// A plugin's page (ADR 0017).
    Plugin {
        plugin: String,
        page: String,
        params: std::collections::BTreeMap<String, String>,
    },
}

impl Route {
    /// The open workspace's inbox, on what waits.
    pub fn inbox() -> Self {
        Self::Inbox {
            done: false,
            item: None,
        }
    }

    /// The open workspace's board.
    pub fn board() -> Self {
        Self::Issues {
            view: IssuesView::Board,
            column: None,
            filters: std::collections::BTreeSet::new(),
        }
    }

    /// The issue with the id `issue`.
    pub fn issue(issue: impl Into<String>) -> Self {
        Self::Issue {
            issue: issue.into(),
        }
    }

    /// A run screen by string run id.
    pub fn run_id(id: impl Into<String>) -> Self {
        Self::Run(RunId(id.into().into()))
    }

    /// A pull request (Review & ship) screen by string run id.
    pub fn pull_request(id: impl Into<String>) -> Self {
        Self::PullRequest(RunId(id.into().into()))
    }

    /// A plugin page route with empty params.
    pub fn plugin_page(
        plugin: impl Into<String>,
        page: impl Into<String>,
    ) -> Self {
        Self::Plugin {
            plugin: plugin.into(),
            page: page.into(),
            params: std::collections::BTreeMap::new(),
        }
    }

    /// Parses a route slug such as `"inbox"`, `"issues"`, `"new_run"`, `"run:run-1"`, `"conversations"`.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if let Some(id) = trimmed.strip_prefix("run:") {
            let id = id.trim();
            return (!id.is_empty()).then(|| Self::run_id(id));
        }
        if let Some(id) = trimmed.strip_prefix("issue:") {
            let id = id.trim();
            return (!id.is_empty()).then(|| Self::issue(id));
        }
        if let Some(id) = trimmed
            .strip_prefix("pull_request:")
            .or_else(|| trimmed.strip_prefix("pr:"))
        {
            let id = id.trim();
            return (!id.is_empty()).then(|| Self::pull_request(id));
        }
        if let Some(rest) = trimmed.strip_prefix("plugin:") {
            let (plugin, page) = rest.split_once('/').unwrap_or((rest, ""));
            let plugin = plugin.trim();
            return (!plugin.is_empty())
                .then(|| Self::plugin_page(plugin, page.trim()));
        }
        match trimmed {
            "inbox" => Some(Self::inbox()),
            "issues" => Some(Self::board()),
            "conversations" => Some(Self::Conversations),
            "more" => Some(Self::More),
            "new_run" | "new-run" | "new" => Some(Self::NewRun),
            "models" => Some(Self::Models),
            "plugins" => Some(Self::Plugins),
            "repositories" | "repos" => Some(Self::Repositories),
            "active" => Some(Self::Active),
            "setup" => Some(Self::Setup(SetupStep::Welcome)),
            "pairing" => Some(Self::Pair(PairStep::Welcome)),
            _ => None,
        }
    }

    /// Canonical slug string for CLI flags, serialization, and testing.
    pub fn slug(&self) -> String {
        match self {
            Self::Inbox { .. } => "inbox".to_owned(),
            Self::Issues { .. } => "issues".to_owned(),
            Self::Issue { issue } => format!("issue:{issue}"),
            Self::Conversations => "conversations".to_owned(),
            Self::More => "more".to_owned(),
            Self::NewRun => "new_run".to_owned(),
            Self::Run(id) => format!("run:{}", id.0),
            Self::PullRequest(id) => format!("pull_request:{}", id.0),
            Self::Plugin { plugin, page, .. } => {
                if page.is_empty() {
                    format!("plugin:{plugin}")
                } else {
                    format!("plugin:{plugin}/{page}")
                }
            }
            // The accounts' own page is the Models screen's: it has no
            // slug of its own, and a wider window draws Models for it.
            Self::Models | Self::Accounts => "models".to_owned(),
            Self::Plugins => "plugins".to_owned(),
            Self::Repositories => "repositories".to_owned(),
            Self::Active => "active".to_owned(),
            Self::Setup(_) => "setup".to_owned(),
            Self::Pair(_) => "pairing".to_owned(),
        }
    }
}

impl From<Tab> for Route {
    fn from(tab: Tab) -> Self {
        match tab {
            Tab::Inbox => Self::inbox(),
            Tab::Issues => Self::board(),
            Tab::Chats => Self::Conversations,
            Tab::More => Self::More,
        }
    }
}

impl Route {
    /// The run a screen is about, if any.
    pub fn run(&self) -> Option<&RunId> {
        match self {
            Self::Run(run) | Self::PullRequest(run) => Some(run),
            _ => None,
        }
    }

    /// The workspace a screen is about, by id, if it names one: a
    /// plugin's page of a workspace.
    pub fn owner(&self) -> Option<&str> {
        match self {
            Self::NewRun => Some("personal"),
            Self::Plugin { params, .. } => {
                params.get(OWNER_PARAM).map(String::as_str)
            }
            _ => None,
        }
    }

    /// The tab a screen belongs under.
    pub fn tab(&self) -> Tab {
        match self {
            Self::Inbox { .. } => Tab::Inbox,
            Self::Issues { .. } | Self::Issue { .. } => Tab::Issues,
            Self::Run(_)
            | Self::NewRun
            | Self::PullRequest(_)
            | Self::Conversations => Tab::Chats,
            Self::Plugins
            | Self::Models
            | Self::Accounts
            | Self::More
            | Self::Active
            | Self::Plugin { .. }
            | Self::Repositories
            | Self::Setup(_)
            | Self::Pair(_) => Tab::More,
        }
    }

    /// The screen's name in the title bar.
    pub fn title(&self) -> &'static str {
        match self {
            Self::Inbox { .. } => "Inbox",
            Self::Run(_) => "Run",
            Self::NewRun => "New run",
            Self::Conversations => "Conversations",
            Self::More => "More",
            Self::Plugins => "Plugins",
            Self::Setup(step) => step.title(),
            Self::Pair(step) => step.title(),
            Self::PullRequest(_) => "Review & ship",
            Self::Models => "Models",
            Self::Accounts => "Accounts",
            Self::Repositories => "Repositories",
            Self::Active => "Active work",
            Self::Issues { .. } => "Issues",
            Self::Issue { .. } => "Issue",
            // The page names itself; see `Workspace::route_title`.
            Self::Plugin { .. } => "",
        }
    }

    /// Screens that take the whole window, without the sidebar or the
    /// phone's bars: a task to finish before going back to the runs.
    /// Setup and pairing do everywhere; a run's pull request does on a
    /// `phone` only, as a desktop draws it beside the sidebar.
    pub fn is_focused(&self, phone: bool) -> bool {
        match self {
            Self::Setup(_) | Self::Pair(_) => true,
            Self::PullRequest(_) => phone,
            _ => false,
        }
    }

    /// Top-level screens get the phone's bar of places: the inbox's
    /// list, the board, conversations and More. An item of the inbox opened
    /// on a phone is under its list.
    pub fn is_top_level(&self) -> bool {
        matches!(
            self,
            Self::Inbox { item: None, .. }
                | Self::Conversations
                | Self::More
                | Self::Issues { .. }
        )
    }
}

impl From<&Route> for client::Route {
    fn from(route: &Route) -> Self {
        match route {
            Route::Inbox { done, item } => Self::Inbox {
                done: *done,
                item: item.clone(),
            },
            Route::Run(run) => Self::Run {
                run: run.0.to_string(),
            },
            Route::NewRun => Self::NewRun,
            Route::Conversations => Self::Conversations,
            Route::More => Self::More,
            Route::Plugins => Self::Plugins,
            Route::Setup(step) => Self::Setup {
                step: match step {
                    SetupStep::Welcome => client::SetupStep::Welcome,
                    SetupStep::Repos => client::SetupStep::Repos,
                    SetupStep::Cloning => client::SetupStep::Cloning,
                    SetupStep::Plugin(crate::setup::SetupPage {
                        plugin,
                        step,
                        ..
                    }) => client::SetupStep::Plugin {
                        package: PackageId::new(*plugin),
                        step: (*step).to_owned(),
                    },
                },
            },
            Route::Pair(step) => Self::Pair {
                step: match step {
                    PairStep::Welcome => client::PairStep::Welcome,
                    PairStep::Scan => client::PairStep::Scan,
                    PairStep::Address => client::PairStep::Address,
                    PairStep::Paired => client::PairStep::Paired,
                    PairStep::Unreachable => client::PairStep::Unreachable,
                },
            },
            Route::PullRequest(run) => Self::PullRequest {
                run: run.0.to_string(),
            },
            Route::Models => Self::Models,
            Route::Accounts => Self::Accounts,
            Route::Repositories => Self::Repositories,
            Route::Active => Self::Active,
            Route::Issues {
                view,
                column,
                filters,
            } => Self::Issues {
                view: *view,
                column: column.clone(),
                filters: filters.clone(),
            },
            Route::Issue { issue } => Self::Issue {
                issue: issue.clone(),
            },
            Route::Plugin {
                plugin,
                page,
                params,
            } => Self::Plugin {
                address: client::PageAddress {
                    package: PackageId::new(plugin.clone()),
                    page: ContributionId::new(page.clone()),
                    params: params.clone(),
                },
            },
        }
    }
}

impl Route {
    /// Resolves a client address against the setup steps known to this window.
    pub fn from_client(
        route: client::Route,
        setup: &[SetupStep],
    ) -> Result<Self, ContractError> {
        fn id(value: &str, path: &str) -> Result<(), ContractError> {
            if value.trim().is_empty() || value.chars().any(char::is_control) {
                return Err(ContractError {
                    path: path.to_owned(),
                    message: "invalid route identifier".to_owned(),
                });
            }
            Ok(())
        }
        let run_id = |value: String, path: &str| {
            id(&value, path)?;
            Ok::<_, ContractError>(RunId(value.into()))
        };
        Ok(match route {
            client::Route::Inbox { done, item } => {
                match &item {
                    Some(InboxSelection::Run { id: run }) => {
                        id(run, "item.id")?
                    }
                    Some(InboxSelection::Notice { provider, id: item }) => {
                        id(provider, "item.provider")?;
                        id(item, "item.id")?;
                    }
                    None => {}
                }
                Self::Inbox { done, item }
            }
            client::Route::Run { run } => Self::Run(run_id(run, "run")?),
            client::Route::NewRun => Self::NewRun,
            client::Route::Conversations => Self::Conversations,
            client::Route::More => Self::More,
            client::Route::Plugins => Self::Plugins,
            client::Route::Setup { step } => Self::Setup(match step {
                client::SetupStep::Welcome => SetupStep::Welcome,
                client::SetupStep::Repos => SetupStep::Repos,
                client::SetupStep::Cloning => SetupStep::Cloning,
                client::SetupStep::Plugin { package, step } => {
                    id(package.as_str(), "step.package")?;
                    id(&step, "step.step")?;
                    setup.iter().copied().find(|entry| {
                        matches!(entry, SetupStep::Plugin(crate::setup::SetupPage { plugin, step: name,.. }) if *plugin == package.as_str() && *name == step)
                    }).ok_or_else(|| ContractError {
                        path: "step.step".to_owned(),
                        message: "unknown plugin setup step".to_owned(),
                    })?
                }
            }),
            client::Route::Pair { step } => Self::Pair(match step {
                client::PairStep::Welcome => PairStep::Welcome,
                client::PairStep::Scan => PairStep::Scan,
                client::PairStep::Address => PairStep::Address,
                client::PairStep::Paired => PairStep::Paired,
                client::PairStep::Unreachable => PairStep::Unreachable,
            }),
            client::Route::PullRequest { run } => {
                Self::PullRequest(run_id(run, "run")?)
            }
            client::Route::Models => Self::Models,
            client::Route::Accounts => Self::Accounts,
            client::Route::Repositories => Self::Repositories,
            client::Route::Active => Self::Active,
            client::Route::Issues {
                view,
                column,
                filters,
            } => {
                if let Some(value) = &column {
                    id(value, "column")?;
                }
                for filter in &filters {
                    id(filter, "filters")?;
                }
                Self::Issues {
                    view,
                    column,
                    filters,
                }
            }
            client::Route::Issue { issue } => {
                id(&issue, "issue")?;
                Self::Issue { issue }
            }
            client::Route::Plugin { address } => {
                id(address.package.as_str(), "address.package")?;
                id(address.page.as_str(), "address.page")?;
                for name in address.params.keys() {
                    id(name, "address.params")?;
                }
                Self::Plugin {
                    plugin: address.package.as_str().to_owned(),
                    page: address.page.as_str().to_owned(),
                    params: address.params,
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use hegel::{TestCase, generators as gs};

    use super::*;

    const KNOWN: &[SetupStep] = &[
        SetupStep::Plugin(crate::setup::SetupPage {
            plugin: "forge",
            step: "sign-in",
            at: heiko_ui_plugin::points::SetupAt::Forge,
        }),
        SetupStep::Plugin(crate::setup::SetupPage {
            plugin: "other",
            step: "sign-in",
            at: heiko_ui_plugin::points::SetupAt::Forge,
        }),
    ];

    #[hegel::test(test_cases = 32)]
    fn client_route_roundtrip_preserves_every_workspace_variant(tc: TestCase) {
        let suffix = tc.draw(gs::integers::<u64>());
        let identifier = format!("réunion-中-{suffix}");
        let run = RunId(identifier.clone().into());
        let item = match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => None,
            1 => Some(InboxSelection::run(&identifier)),
            _ => Some(InboxSelection::notice("owner/inbox", &identifier)),
        };
        let column = tc.draw(gs::booleans()).then(|| "未完了".to_owned());
        let mut routes = vec![
            Route::Inbox {
                done: tc.draw(gs::booleans()),
                item,
            },
            Route::Run(run.clone()),
            Route::NewRun,
            Route::Conversations,
            Route::More,
            Route::Plugins,
            Route::PullRequest(run),
            Route::Models,
            Route::Accounts,
            Route::Repositories,
            Route::Active,
            Route::issue(identifier.clone()),
            Route::Plugin {
                plugin: "checklist".to_owned(),
                page: "tasks".to_owned(),
                params: BTreeMap::from([
                    ("owner".to_owned(), identifier),
                    ("flag".to_owned(), String::new()),
                ]),
            },
        ];
        routes.extend(
            [SetupStep::Welcome, SetupStep::Repos, SetupStep::Cloning]
                .into_iter()
                .chain(KNOWN.iter().copied())
                .map(Route::Setup),
        );
        routes.extend(
            [
                PairStep::Welcome,
                PairStep::Scan,
                PairStep::Address,
                PairStep::Paired,
                PairStep::Unreachable,
            ]
            .into_iter()
            .map(Route::Pair),
        );
        routes.extend([IssuesView::Board, IssuesView::List].into_iter().map(
            |view| Route::Issues {
                view,
                column: column.clone(),
                filters: BTreeSet::from(["mine".to_owned(), "open".to_owned()]),
            },
        ));
        for route in routes {
            let wire =
                serde_json::to_string(&client::Route::from(&route)).unwrap();
            let decoded = heiko_ui_client::decode_json(&wire).unwrap();
            assert_eq!(
                Route::from_client(decoded, KNOWN).unwrap(),
                route,
                "{wire}"
            );
        }
    }

    #[test]
    fn client_route_roundtrip_rejects_invalid_routes_and_unknown_setup_steps() {
        for wire in [
            r#"{"route":"unknown"}"#,
            r#"{"route":"inbox","done":false,"item":"inbox-a"}"#,
            r#"{"route":"run","run":12345}"#,
            r#"{"route":"pair","step":"unknown"}"#,
            r#"{"route":"issues","view":{"kind":"unknown"},"filters":[]}"#,
        ] {
            assert!(
                heiko_ui_client::decode_json::<client::Route>(wire).is_err()
            );
        }
        for (wire, path) in [
            (
                r#"{"route":"inbox","done":true,"item":{"kind":"run","id":"  "}}"#,
                "item.id",
            ),
            (
                r#"{"route":"inbox","done":true,"item":{"kind":"notice","provider":"","id":"a"}}"#,
                "item.provider",
            ),
            (
                r#"{"route":"inbox","done":false,"item":{"kind":"notice","provider":"p","id":""}}"#,
                "item.id",
            ),
            (
                r#"{"route":"setup","step":{"kind":"plugin","package":"forge","step":"unknown"}}"#,
                "step.step",
            ),
            (
                r#"{"route":"setup","step":{"kind":"plugin","package":"missing","step":"sign-in"}}"#,
                "step.step",
            ),
        ] {
            let route = heiko_ui_client::decode_json(wire).unwrap();
            assert_eq!(
                Route::from_client(route, KNOWN).unwrap_err().path,
                path
            );
        }
    }
}
