//! The screens the workspace can show, and how they read in the title
//! bar and on the phone's tab bar.

use heiko_agent::tool::RunId;

use crate::{pairing::PairStep, setup::SetupStep};

/// The parameter a plugin's page of a project carries: the project's
/// id.
pub const PROJECT_PARAM: &str = "project";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// Home. On a desktop, a new run's composer beside what happened
    /// since the person last looked; on a phone, the list of runs.
    Home,
    Run(RunId),
    /// A new run's composer: Home's on a desktop, a screen of its own
    /// on a phone.
    NewRun,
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
    /// A pull request from a run: the draft, then the opened one.
    PullRequest(RunId),
    /// Model settings: defaults, what the picker shows, what to ask about.
    Models,
    /// The open project's repositories: each one's branch, the runs
    /// working in it, and what is not pushed.
    Repositories,
    /// The open project's issues (ADR 0075): the board, the list, or
    /// one of the views the plugin that keeps them has of them.
    Issues {
        view: IssuesView,
        /// The column a phone shows, by id: it shows one at a time.
        /// None is the one the board opens on.
        column: Option<String>,
        /// The filter pressed, by id.
        filter: Option<String>,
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
    /// The open project's board.
    pub fn board() -> Self {
        Self::Issues {
            view: IssuesView::Board,
            column: None,
            filter: None,
        }
    }

    /// The issue with the id `issue`.
    pub fn issue(issue: impl Into<String>) -> Self {
        Self::Issue {
            issue: issue.into(),
        }
    }
}

/// The phone's bottom tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    /// Runs, grouped by repository, with each one's memory and rules.
    Runs,
    /// The open project's board, while a plugin keeps its issues.
    Issues,
    History,
    Plugins,
    Models,
}

impl Tab {
    pub const ALL: [Self; 5] = [
        Self::Runs,
        Self::Issues,
        Self::History,
        Self::Plugins,
        Self::Models,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Runs => "Runs",
            Self::Issues => "Issues",
            Self::History => "History",
            Self::Plugins => "Plugins",
            Self::Models => "Models",
        }
    }

    pub fn route(self) -> Route {
        match self {
            Self::Runs => Route::Home,
            Self::Issues => Route::board(),
            Self::History => Route::History,
            Self::Plugins => Route::Plugins,
            Self::Models => Route::Models,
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
            Self::History => Tab::History,
            Self::Plugins => Tab::Plugins,
            Self::Models => Tab::Models,
            Self::Issues { .. } | Self::Issue { .. } => Tab::Issues,
            _ => Tab::Runs,
        }
    }

    /// The screen's name in the title bar.
    pub fn title(&self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Run(_) => "Run",
            Self::NewRun => "New run",
            Self::Compare { .. } => "Compare forks",
            Self::History => "History",
            Self::Plugins => "Plugins",
            Self::Plan(_) => "Run plan",
            Self::Setup(step) => step.title(),
            Self::Pair(step) => step.title(),
            Self::PullRequest(_) => "Pull request",
            Self::Models => "Models",
            Self::Repositories => "Repositories",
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

    /// Top-level screens get the phone's tab bar.
    pub fn is_top_level(&self) -> bool {
        matches!(
            self,
            Self::Home
                | Self::History
                | Self::Plugins
                | Self::Models
                | Self::Issues { .. }
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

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
            (Route::Home, None, None, Tab::Runs, true, false),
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
            (Route::History, None, None, Tab::History, true, false),
            (Route::Plugins, None, None, Tab::Plugins, true, false),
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
            (Route::Models, None, None, Tab::Models, true, false),
            (
                Route::Repositories,
                None,
                None,
                Tab::Runs,
                false,
                false,
            ),
            (Route::board(), None, None, Tab::Issues, true, false),
            (
                Route::Issues {
                    view: IssuesView::Page(1),
                    column: Some("blocked".into()),
                    filter: Some("bugs".into()),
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
