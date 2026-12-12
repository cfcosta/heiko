//! The screens the workspace can show, and how they read in the title
//! bar and on the phone's tab bar.

use heiko_agent::tool::RunId;
use heiko_ui_client::{
    ContractError,
    ContributionId,
    PackageId,
    route as client,
};

use crate::{pairing::PairStep, setup::SetupStep};

/// The parameter a plugin's page of a project carries: the project's
/// id.
pub const PROJECT_PARAM: &str = "project";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// The open project's inbox (ADR 0075): what waits on the person,
    /// or what they answered. Where the app opens.
    Inbox {
        /// The Done tab, not Waiting.
        done: bool,
        /// The row that is selected, by its item's id. None is the
        /// first on a desktop, and the list alone on a phone, where an
        /// item opens to its answer.
        item: Option<String>,
    },
    Run(RunId),
    /// A new run's composer.
    NewRun,
    /// The open project's runs, as a phone lists them.
    Runs,
    /// The rest of a phone's places: History, Plugins, Models and what
    /// plugins list everywhere.
    More,
    Compare {
        main: RunId,
        fork: RunId,
    },
    History,
    Plugins,
    /// What each plugin's `start` decided for a run.
    Plan(RunId),
    /// Onboarding: a model, plugins' steps, repositories, the first run.
    Setup(SetupStep),
    /// A phone pairing with the heiko on a computer, or failing to reach
    /// it.
    Pair(PairStep),
    /// A run's Review & ship screen (ADR 0082): from review through its
    /// pull request set to merge.
    PullRequest(RunId),
    /// Model settings: defaults, what the picker shows, what to ask about.
    Models,
    /// The open project's repositories: each one's branch, the runs
    /// working in it, and what is not pushed.
    Repositories,
    /// Active work (ADR 0080): every open run of every project, by what
    /// needs the person, what works and what is idle.
    Active,
    /// The open project's always-on workspace (ADR 0078): active and
    /// in-review runs integrated together, local edits, and conflicts.
    Workspace,
    /// The open project's issues (ADR 0075): the board, the list, or
    /// one of the views the plugin that keeps them has of them.
    Issues {
        view: IssuesView,
        /// The column a phone shows, by id: it shows one at a time.
        /// None is the one the board opens on.
        column: Option<String>,
        /// The active filters, by id, combined together.
        filters: std::collections::BTreeSet<String>,
    },
    /// An issue of the open project, by id: one with runs shows its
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

/// How the issues screen shows the project's issues.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IssuesView {
    /// Columns of cards.
    #[default]
    Board,
    /// One row each, grouped by column.
    List,
    /// One of the plugin's own views, by its place among the book's
    /// (`IssueBook::views`): its page, under the same bar.
    Page(usize),
}

impl Route {
    /// The open project's inbox, on what waits.
    pub fn inbox() -> Self {
        Self::Inbox {
            done: false,
            item: None,
        }
    }

    /// The open project's board.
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
}

/// The phone's places, in the bar at its bottom (ADR 0075).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    /// The open project's inbox.
    Inbox,
    /// The open project's board, while a plugin keeps its issues.
    Issues,
    /// The open project's runs.
    Runs,
    /// History, Plugins, Models and the rest.
    More,
}

impl Tab {
    pub const ALL: [Self; 4] =
        [Self::Inbox, Self::Issues, Self::Runs, Self::More];

    pub fn label(self) -> &'static str {
        match self {
            Self::Inbox => "Inbox",
            Self::Issues => "Issues",
            Self::Runs => "Runs",
            Self::More => "More",
        }
    }

    pub fn route(self) -> Route {
        match self {
            Self::Inbox => Route::inbox(),
            Self::Issues => Route::board(),
            Self::Runs => Route::Runs,
            Self::More => Route::More,
        }
    }
}

impl Route {
    /// The run a screen is about, if any.
    pub fn run(&self) -> Option<&RunId> {
        match self {
            Self::Run(run) | Self::Plan(run) | Self::PullRequest(run) => {
                Some(run)
            }
            Self::Compare { main, .. } => Some(main),
            _ => None,
        }
    }

    /// Exact address of the existing Issues Graph view.
    pub fn issues_graph(&self) -> Option<IssuesGraphAddress<'_>> {
        let Self::Plugin {
            plugin,
            page,
            params,
        } = self
        else {
            return None;
        };
        let get = |key| params.get(key).map(String::as_str);
        if plugin != "heiko-luau-plugins"
            || page != "luau-plugins"
            || get("entry") != Some("heiko-issues")
            || get("page") != Some("board")
            || get("view").is_some_and(|view| view != "graph")
            || params.keys().any(|key| {
                !matches!(
                    key.as_str(),
                    "entry" | "page" | "view" | "project" | "epic"
                )
            })
        {
            return None;
        }
        Some(IssuesGraphAddress {
            project: get("project")?,
            epic: get("epic").map(heiko_ui_client::RecordId::new),
        })
    }

    /// The project a screen is about, by id, if it names one: a
    /// plugin's page of a project.
    pub fn project(&self) -> Option<&str> {
        match self {
            Self::Plugin { params, .. } => {
                params.get(PROJECT_PARAM).map(String::as_str)
            }
            _ => None,
        }
    }

    /// The tab a screen belongs under.
    pub fn tab(&self) -> Tab {
        match self {
            Self::Inbox { .. } => Tab::Inbox,
            Self::History
            | Self::Plugins
            | Self::Models
            | Self::More
            | Self::Active
            | Self::Workspace => Tab::More,
            Self::Issues { .. } | Self::Issue { .. } => Tab::Issues,
            _ => Tab::Runs,
        }
    }

    /// The screen's name in the title bar.
    pub fn title(&self) -> &'static str {
        match self {
            Self::Inbox { .. } => "Inbox",
            Self::Run(_) => "Run",
            Self::NewRun => "New run",
            Self::Runs => "Runs",
            Self::More => "More",
            Self::Compare { .. } => "Compare forks",
            Self::History => "History",
            Self::Plugins => "Plugins",
            Self::Plan(_) => "Run plan",
            Self::Setup(step) => step.title(),
            Self::Pair(step) => step.title(),
            Self::PullRequest(_) => "Review & ship",
            Self::Models => "Models",
            Self::Repositories => "Repositories",
            Self::Workspace => "Workspace",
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
    /// list, the board, the runs and More. An item of the inbox opened
    /// on a phone is under its list.
    pub fn is_top_level(&self) -> bool {
        matches!(
            self,
            Self::Inbox { item: None, .. }
                | Self::Runs
                | Self::More
                | Self::Issues { .. }
        )
    }
}

pub struct IssuesGraphAddress<'a> {
    pub project: &'a str,
    pub epic: Option<heiko_ui_client::RecordId>,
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
            Route::Runs => Self::Runs,
            Route::More => Self::More,
            Route::Compare { main, fork } => Self::Compare {
                main: main.0.to_string(),
                fork: fork.0.to_string(),
            },
            Route::History => Self::History,
            Route::Plugins => Self::Plugins,
            Route::Plan(run) => Self::Plan {
                run: run.0.to_string(),
            },
            Route::Setup(step) => Self::Setup {
                step: match step {
                    SetupStep::Welcome => client::SetupStep::Welcome,
                    SetupStep::Repos => client::SetupStep::Repos,
                    SetupStep::Ready => client::SetupStep::Ready,
                    SetupStep::Plugin { plugin, step } => {
                        client::SetupStep::Plugin {
                            package: PackageId::new(*plugin),
                            step: (*step).to_owned(),
                        }
                    }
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
            Route::Repositories => Self::Repositories,
            Route::Active => Self::Active,
            Route::Workspace => Self::Workspace,
            Route::Issues {
                view,
                column,
                filters,
            } => Self::Issues {
                view: match view {
                    IssuesView::Board => client::IssuesView::Board,
                    IssuesView::List => client::IssuesView::List,
                    IssuesView::Page(index) => {
                        client::IssuesView::Page { index: *index }
                    }
                },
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
                if let Some(value) = &item {
                    id(value, "item")?;
                }
                Self::Inbox { done, item }
            }
            client::Route::Run { run } => Self::Run(run_id(run, "run")?),
            client::Route::NewRun => Self::NewRun,
            client::Route::Runs => Self::Runs,
            client::Route::More => Self::More,
            client::Route::Compare { main, fork } => Self::Compare {
                main: run_id(main, "main")?,
                fork: run_id(fork, "fork")?,
            },
            client::Route::History => Self::History,
            client::Route::Plugins => Self::Plugins,
            client::Route::Plan { run } => Self::Plan(run_id(run, "run")?),
            client::Route::Setup { step } => Self::Setup(match step {
                client::SetupStep::Welcome => SetupStep::Welcome,
                client::SetupStep::Repos => SetupStep::Repos,
                client::SetupStep::Ready => SetupStep::Ready,
                client::SetupStep::Plugin { package, step } => {
                    id(package.as_str(), "step.package")?;
                    id(&step, "step.step")?;
                    setup.iter().copied().find(|entry| {
                        matches!(entry, SetupStep::Plugin { plugin, step: name } if *plugin == package.as_str() && *name == step)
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
            client::Route::Repositories => Self::Repositories,
            client::Route::Active => Self::Active,
            client::Route::Workspace => Self::Workspace,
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
                    view: match view {
                        client::IssuesView::Board => IssuesView::Board,
                        client::IssuesView::List => IssuesView::List,
                        client::IssuesView::Page { index } => {
                            IssuesView::Page(index)
                        }
                    },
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
    use std::{
        collections::{BTreeMap, BTreeSet},
        sync::Arc,
    };

    use hegel::{TestCase, generators as gs};

    use super::*;

    const KNOWN: &[SetupStep] = &[
        SetupStep::Plugin {
            plugin: "forge",
            step: "sign-in",
        },
        SetupStep::Plugin {
            plugin: "other",
            step: "sign-in",
        },
    ];

    #[hegel::test(test_cases = 32)]
    fn client_route_roundtrip_preserves_every_workspace_variant(tc: TestCase) {
        let suffix = tc.draw(gs::integers::<u64>());
        let identifier = format!("réunion-中-{suffix}");
        let run = RunId(identifier.clone().into());
        let fork = RunId(format!("{identifier}-fork").into());
        let item = tc.draw(gs::booleans()).then(|| identifier.clone());
        let column = tc.draw(gs::booleans()).then(|| "未完了".to_owned());
        let mut routes = vec![
            Route::Inbox {
                done: tc.draw(gs::booleans()),
                item,
            },
            Route::Run(run.clone()),
            Route::NewRun,
            Route::Runs,
            Route::More,
            Route::Compare {
                main: run.clone(),
                fork,
            },
            Route::History,
            Route::Plugins,
            Route::Plan(run.clone()),
            Route::PullRequest(run),
            Route::Models,
            Route::Repositories,
            Route::Active,
            Route::Workspace,
            Route::issue(identifier.clone()),
            Route::Plugin {
                plugin: "checklist".to_owned(),
                page: "tasks".to_owned(),
                params: BTreeMap::from([
                    ("project".to_owned(), identifier),
                    ("flag".to_owned(), String::new()),
                ]),
            },
        ];
        routes.extend(
            [SetupStep::Welcome, SetupStep::Repos, SetupStep::Ready]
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
        routes.extend(
            [
                IssuesView::Board,
                IssuesView::List,
                IssuesView::Page(tc.draw(gs::integers::<u16>()) as usize),
            ]
            .into_iter()
            .map(|view| Route::Issues {
                view,
                column: column.clone(),
                filters: BTreeSet::from(["mine".to_owned(), "open".to_owned()]),
            }),
        );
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
                r#"{"route":"compare","main":"valid","fork":"\u0000"}"#,
                "fork",
            ),
            (r#"{"route":"inbox","done":true,"item":"  "}"#, "item"),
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

    /// Every screen knows its run, its project, its tab, and whether
    /// it is top-level or focused: the table lists each kind of screen.
    /// A pull request is focused on a phone alone. Each tab leads to a
    /// top-level screen under itself.
    #[test]
    fn every_screen_knows_its_run_project_and_tab() {
        // (screen, run, project, tab, top-level, focused on a phone)
        type Row<'a> =
            (Route, Option<&'a RunId>, Option<&'a str>, Tab, bool, bool);
        let (main, fork) = (RunId(Arc::from("main")), RunId(Arc::from("fork")));
        let plugin = |params: &[(&str, &str)]| Route::Plugin {
            plugin: "heiko-memory".into(),
            page: "notes".into(),
            params: params
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        };
        let table: Vec<Row> = vec![
            (Route::inbox(), None, None, Tab::Inbox, true, false),
            (
                Route::Inbox {
                    done: true,
                    item: Some("ask:run".into()),
                },
                None,
                None,
                Tab::Inbox,
                false,
                false,
            ),
            (Route::Runs, None, None, Tab::Runs, true, false),
            (Route::More, None, None, Tab::More, true, false),
            (
                Route::Run(main.clone()),
                Some(&main),
                None,
                Tab::Runs,
                false,
                false,
            ),
            (Route::NewRun, None, None, Tab::Runs, false, false),
            (
                Route::Compare {
                    main: main.clone(),
                    fork: fork.clone(),
                },
                Some(&main),
                None,
                Tab::Runs,
                false,
                false,
            ),
            (Route::History, None, None, Tab::More, false, false),
            (Route::Plugins, None, None, Tab::More, false, false),
            (
                Route::Plan(fork.clone()),
                Some(&fork),
                None,
                Tab::Runs,
                false,
                false,
            ),
            (
                Route::Setup(SetupStep::Welcome),
                None,
                None,
                Tab::Runs,
                false,
                true,
            ),
            (
                Route::Pair(PairStep::Welcome),
                None,
                None,
                Tab::Runs,
                false,
                true,
            ),
            (
                Route::PullRequest(fork.clone()),
                Some(&fork),
                None,
                Tab::Runs,
                false,
                true,
            ),
            (Route::Models, None, None, Tab::More, false, false),
            (Route::Repositories, None, None, Tab::Runs, false, false),
            (Route::Workspace, None, None, Tab::More, false, false),
            (Route::Active, None, None, Tab::More, false, false),
            (Route::board(), None, None, Tab::Issues, true, false),
            (
                Route::Issues {
                    view: IssuesView::Page(1),
                    column: Some("blocked".into()),
                    filters: std::collections::BTreeSet::from(["bugs".into()]),
                },
                None,
                None,
                Tab::Issues,
                true,
                false,
            ),
            (
                Route::issue("is-3f2a"),
                None,
                None,
                Tab::Issues,
                false,
                false,
            ),
            (
                plugin(&[("project", "docbert")]),
                None,
                Some("docbert"),
                Tab::Runs,
                false,
                false,
            ),
            (
                plugin(&[("run", "main")]),
                None,
                None,
                Tab::Runs,
                false,
                false,
            ),
        ];
        for (route, run, project, tab, top, focused) in &table {
            assert_eq!(
                (
                    route.run(),
                    route.project(),
                    route.tab(),
                    route.is_top_level(),
                    route.is_focused(true)
                ),
                (*run, *project, *tab, *top, *focused),
                "{route:?}"
            );
            // A desktop keeps the sidebar beside a pull request.
            assert_eq!(
                route.is_focused(false),
                *focused && !matches!(route, Route::PullRequest(_)),
                "{route:?}"
            );
        }
        for tab in Tab::ALL {
            assert!(tab.route().is_top_level(), "{tab:?}");
            assert_eq!(tab.route().tab(), tab);
        }
    }
}
