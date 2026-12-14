//! Issues board, list, filters, counts, and contributed view switcher adapter.

use std::collections::{BTreeMap, BTreeSet};

use heiko_agent::event::StopReason;
use heiko_ui_client::issues_board::{
    Action,
    Binding,
    Column,
    ContributedView,
    Filter,
    IssueItem,
    Mode,
    View,
};
use heiko_ui_kit_rune::assets::State;
use heiko_ui_plugin::points::{self, AtProject, IssueHead, ProposedMove};
use heiko_ui_state::{
    attention::Attention,
    launch::LaunchState,
    route::{IssuesView, PROJECT_PARAM, Route},
    view::{RunStatus as ViewRunStatus, RunView},
    workspace::headless::run_attention,
};

use super::{canonical_digest as digest, display_capped as display};
use crate::{RuneShellState, format::run_state, plugins::contributions_by};

pub(super) const MOVES_SLOT: &str = "native/issues-proposed-moves";

fn label_or(primary: &str, fallback: &str, limit: usize) -> String {
    if primary.is_empty() {
        fallback.to_owned()
    } else {
        display(primary, limit)
    }
}

fn run_view_status_mark(run: &RunView) -> &'static str {
    match run_attention(run) {
        Attention::Working { .. } => "working",
        Attention::Asks { .. }
        | Attention::WouldConflict { .. }
        | Attention::ConflictsOnMain { .. }
        | Attention::Queued(_) => "asks",
        Attention::ReadyToLand { .. } => "ready_to_land",
        Attention::Failed => "failed",
        Attention::Landed => "done",
        Attention::Interrupted | Attention::Dropped => "stopped",
        Attention::Idle => match &run.status {
            ViewRunStatus::Planning | ViewRunStatus::Running => "working",
            ViewRunStatus::Finished(StopReason::Stop) => "done",
            ViewRunStatus::Finished(StopReason::Error(_)) => "failed",
            ViewRunStatus::Interrupted
            | ViewRunStatus::Finished(
                StopReason::Cancelled | StopReason::Limit(_),
            ) => "stopped",
        },
    }
}

fn state_mark(state: State) -> &'static str {
    match state {
        State::Working => "working",
        State::Asks => "asks",
        State::Failing => "failed",
        State::ReadyToLand => "ready_to_land",
        State::Met => "done",
        State::Idle | State::Limit | State::Cap => "stopped",
        State::Held => "held",
        State::Flagged => "flagged",
        State::Goal => "goal",
    }
}

#[derive(PartialEq)]
pub(super) struct IssuesBoard {
    pub(super) view: View,
    project: String,
    route_view: IssuesView,
    route_column: Option<String>,
    route_filters: BTreeSet<String>,
    view_routes: BTreeMap<String, Route>,
    issue_titles: BTreeMap<String, String>,
    moves: Option<(&'static str, Vec<ProposedMove>)>,
}

impl IssuesBoard {
    pub(super) fn capture(state: &RuneShellState) -> Option<Self> {
        let (route_view, route_column, route_filters, project, ws_runs) = state
            .with_workspace(|workspace| {
                let Route::Issues {
                    view,
                    column,
                    filters,
                } = workspace.route()
                else {
                    return None;
                };
                let ws_runs: BTreeMap<String, (String, &'static str)> =
                    workspace
                        .synced
                        .runs
                        .iter()
                        .map(|run| {
                            let id = run.id.0.to_string();
                            let title = label_or(&run.title, &id, 180);
                            let status = run_view_status_mark(run);
                            (id, (title, status))
                        })
                        .collect();
                Some((
                    *view,
                    column.clone(),
                    filters.clone(),
                    workspace
                        .active_project_id()
                        .map(|id| id.0)
                        .unwrap_or_default(),
                    ws_runs,
                ))
            })?;

        let mode = match route_view {
            IssuesView::List => Mode::List,
            IssuesView::Board | IssuesView::Page(_) => Mode::Board,
        };

        let book_entry = if project.is_empty() {
            None
        } else {
            let at = AtProject::new(project.clone());
            contributions_by(state, points::ISSUES, &at)
                .into_iter()
                .next()
        };

        let Some((book_plugin, book)) = book_entry else {
            let controls_revision = digest((
                "empty",
                &project,
                mode,
                &route_column,
                &route_filters,
            ));
            return Some(Self {
                view: View {
                    revision: controls_revision.clone(),
                    controls_revision,
                    project: project.clone(),
                    mode,
                    has_book: false,
                    has_moves: false,
                    can_create_issue: false,
                    total_count: 0,
                    filtered_count: 0,
                    selected_column: None,
                    columns: Vec::new(),
                    filters: Vec::new(),
                    views: Vec::new(),
                    issues: Vec::new(),
                },
                project,
                route_view,
                route_column,
                route_filters,
                view_routes: BTreeMap::new(),
                issue_titles: BTreeMap::new(),
                moves: None,
            });
        };

        let known_filters: BTreeSet<&str> =
            book.filters.iter().map(|f| f.id.as_str()).collect();
        let effective_filters: Vec<&str> = route_filters
            .iter()
            .map(String::as_str)
            .filter(|id| known_filters.contains(id))
            .collect();

        let known_columns: BTreeSet<&str> =
            book.columns.iter().map(|c| c.id.as_str()).collect();
        let other_column_id = if known_columns.contains("other") {
            "__other__"
        } else {
            "other"
        };

        let mut seen_issues = BTreeSet::new();
        let visible_issues: Vec<&IssueHead> = book
            .issues
            .iter()
            .filter(|issue| {
                if !seen_issues.insert(issue.id.as_str()) {
                    return false;
                }
                if let Some(required) = &issue.shown_by
                    && !route_filters.contains(required)
                {
                    return false;
                }
                effective_filters.iter().all(|active| {
                    issue.tags.iter().any(|tag| tag == active)
                        || issue.shown_by.as_deref() == Some(*active)
                })
            })
            .collect();

        let mut col_counts: BTreeMap<&str, usize> = BTreeMap::new();
        let mut ungrouped_count = 0usize;
        for issue in &visible_issues {
            if known_columns.contains(issue.column.as_str()) {
                *col_counts.entry(issue.column.as_str()).or_default() += 1;
            } else {
                ungrouped_count += 1;
            }
        }

        let mut col_titles: BTreeMap<&str, String> = BTreeMap::new();
        let mut raw_columns: Vec<(String, String, usize)> =
            Vec::with_capacity(book.columns.len() + 1);
        for column in &book.columns {
            let title = label_or(&column.title, &column.id, 80);
            col_titles.insert(column.id.as_str(), title.clone());
            let count =
                col_counts.get(column.id.as_str()).copied().unwrap_or(0);
            raw_columns.push((column.id.clone(), title, count));
        }
        if !book.columns.is_empty() && ungrouped_count > 0 {
            col_titles.insert(other_column_id, "Other".to_owned());
            raw_columns.push((
                other_column_id.to_owned(),
                "Other".to_owned(),
                ungrouped_count,
            ));
        }

        // Preserve valid selection by ID across column reorderings; fall back
        // explicitly to the first column in book order when absent or removed.
        let selected_column = route_column
            .as_ref()
            .filter(|id| raw_columns.iter().any(|(col_id, _, _)| col_id == *id))
            .cloned()
            .or_else(|| {
                raw_columns.first().map(|(col_id, _, _)| col_id.clone())
            });

        let columns: Vec<Column> = raw_columns
            .into_iter()
            .map(|(id, title, count)| {
                let selected = selected_column.as_deref() == Some(id.as_str());
                Column {
                    id,
                    title,
                    count,
                    selected,
                }
            })
            .collect();

        let filters: Vec<Filter> = book
            .filters
            .iter()
            .map(|filter| Filter {
                id: filter.id.clone(),
                label: label_or(&filter.label, &filter.id, 80),
                active: route_filters.contains(&filter.id),
            })
            .collect();

        let mut view_routes = BTreeMap::new();
        let mut views = Vec::with_capacity(book.views.len());
        for (index, entry) in book.views.iter().enumerate() {
            let target_plugin = entry
                .link
                .plugin
                .clone()
                .unwrap_or_else(|| book_plugin.to_owned());
            let mut params = entry.link.params.clone();
            if !project.is_empty() {
                params
                    .entry(PROJECT_PARAM.to_owned())
                    .or_insert_with(|| project.clone());
            }
            let base_id = digest((
                &target_plugin,
                &entry.link.page,
                &params,
                &entry.label,
            ));
            let id = if view_routes.contains_key(&base_id) {
                digest((&base_id, index))
            } else {
                base_id
            };
            view_routes.insert(
                id.clone(),
                Route::Plugin {
                    plugin: target_plugin,
                    page: entry.link.page.clone(),
                    params,
                },
            );
            views.push(ContributedView {
                id,
                label: label_or(&entry.label, &entry.link.page, 80),
                selected: matches!(
                    route_view,
                    IssuesView::Page(selected_index) if selected_index == index
                ),
            });
        }

        let can_create_issue = book.save.is_some() && !project.is_empty();

        let col_ids: Vec<&str> =
            columns.iter().map(|c| c.id.as_str()).collect();
        let filter_ids: Vec<&str> =
            filters.iter().map(|f| f.id.as_str()).collect();
        let view_ids: Vec<&str> = views.iter().map(|v| v.id.as_str()).collect();
        let controls_revision = digest((
            &project,
            mode,
            &selected_column,
            &route_filters,
            &col_ids,
            &filter_ids,
            &view_ids,
            can_create_issue,
        ));

        let pending_issue_launches: BTreeSet<String> =
            state.with_workspace(|ws| {
                visible_issues
                    .iter()
                    .filter(|issue| {
                        matches!(
                            ws.issue_launch(&issue.id)
                                .map(|launch| &launch.state),
                            Some(LaunchState::Pending)
                        )
                    })
                    .map(|issue| issue.id.clone())
                    .collect()
            });

        let mut issue_titles = BTreeMap::new();
        let issues: Vec<IssueItem> = visible_issues
            .iter()
            .map(|issue| {
                let column = if known_columns.contains(issue.column.as_str()) {
                    issue.column.clone()
                } else if !book.columns.is_empty() {
                    other_column_id.to_owned()
                } else {
                    issue.column.clone()
                };
                let column_title = col_titles
                    .get(column.as_str())
                    .cloned()
                    .unwrap_or_else(|| issue.column.clone());
                let title = label_or(&issue.title, &issue.id, 180);
                issue_titles.insert(
                    issue.id.clone(),
                    if issue.title.is_empty() {
                        issue.id.clone()
                    } else {
                        issue.title.clone()
                    },
                );

                let (run_title, run_status) = if let Some(last_run) =
                    issue.runs.last()
                {
                    let rid = last_run.0.as_ref();
                    if let Some((r_title, r_status)) = ws_runs.get(rid) {
                        (Some(r_title.clone()), Some((*r_status).to_owned()))
                    } else if let Some(summary) =
                        state.runs.iter().find(|r| r.id == rid)
                    {
                        (
                            Some(label_or(&summary.title, &summary.id, 180)),
                            Some(state_mark(run_state(summary)).to_owned()),
                        )
                    } else {
                        (Some(display(rid, 180)), None)
                    }
                } else {
                    (None, None)
                };

                let blocked_by = issue
                    .waits_on
                    .first()
                    .map(|dep| display(&dep.id, 64))
                    .filter(|id| !id.is_empty());

                let can_start_run = !project.is_empty()
                    && !pending_issue_launches.contains(&issue.id)
                    && issue.runs.is_empty()
                    && issue.waits_on.is_empty()
                    && column == "ready";

                IssueItem {
                    id: issue.id.clone(),
                    revision: digest((
                        &controls_revision,
                        &issue.id,
                        &column,
                        can_start_run,
                    )),
                    title,
                    column,
                    column_title,
                    priority: display(&issue.priority, 32),
                    runs: issue.runs.len(),
                    run_title,
                    run_status,
                    blocked_by,
                    can_start_run,
                }
            })
            .collect();

        let issue_sig: Vec<_> = issues
            .iter()
            .map(|item| {
                (
                    item.id.as_str(),
                    item.column.as_str(),
                    item.can_start_run,
                    item.run_title.as_deref(),
                    item.run_status.as_deref(),
                    item.blocked_by.as_deref(),
                )
            })
            .collect();
        let revision = digest((&controls_revision, &issue_sig));
        let has_moves = !book.moves.is_empty();
        let moves = has_moves.then_some((book_plugin, book.moves));

        Some(Self {
            view: View {
                revision,
                controls_revision,
                project: project.clone(),
                mode,
                has_book: true,
                has_moves,
                can_create_issue,
                total_count: book.issues.len(),
                filtered_count: issues.len(),
                selected_column,
                columns,
                filters,
                views,
                issues,
            },
            project,
            route_view,
            route_column,
            route_filters,
            view_routes,
            issue_titles,
            moves,
        })
    }

    pub(super) fn draw_moves(
        &self,
        theme: &heiko_ui_kit_rune::theme::Theme,
    ) -> Option<rune::El> {
        let (plugin, moves) = self.moves.as_ref()?;
        Some(crate::issue_controls::proposed_moves_view(
            plugin,
            &self.project,
            moves,
            theme,
        ))
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        match &binding.action {
            Action::Mode { mode } => {
                let view = match mode {
                    Mode::Board => IssuesView::Board,
                    Mode::List => IssuesView::List,
                };
                state.navigate_workspace(Route::Issues {
                    view,
                    column: self.route_column,
                    filters: self.route_filters,
                });
            }
            Action::Column { column } => {
                state.navigate_workspace(Route::Issues {
                    view: self.route_view,
                    column: Some(column.clone()),
                    filters: self.route_filters,
                });
            }
            Action::Filter { filter } => {
                let mut filters = self.route_filters;
                if !filters.remove(filter) {
                    filters.insert(filter.clone());
                }
                state.navigate_workspace(Route::Issues {
                    view: self.route_view,
                    column: self.route_column,
                    filters,
                });
            }
            Action::OpenView { view } => {
                if let Some(route) = self.view_routes.get(view).cloned() {
                    state.navigate_workspace(route);
                }
            }
            Action::OpenIssue { issue } => {
                state.navigate_workspace(Route::issue(issue.clone()));
            }
            Action::StartRun { id } => {
                let Some(title) = self.issue_titles.get(id).cloned() else {
                    return;
                };
                let mut model = state.with_workspace(|ws| {
                    let agent = if ws.synced.catalog.agent.is_empty() {
                        "coder"
                    } else {
                        ws.synced.catalog.agent.as_str()
                    };
                    let mut choice =
                        ws.synced.catalog.models.default_for(agent);
                    if choice.model.is_empty()
                        && let Some(first) =
                            ws.synced.catalog.models.options.first()
                    {
                        choice.model = first.id.clone();
                    }
                    choice
                });
                model.effort = state.selected_effort;
                model.speed = state.selected_speed;
                let now = heiko_ui_state::class_a::now_nanos();
                let start_issue_id = id.clone();
                state.update_workspace(|ws| {
                    ((), ws.launch_issue(start_issue_id, title, model, now))
                });
            }
            Action::NewIssue => {
                state.navigate_workspace(Route::NewRun);
            }
        }
    }
}
