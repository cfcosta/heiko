//! Direct-bridge `window.state` projections for the Issues & Beads screens:
//! `issues_board`, `beads_page`, `issue_detail`, and `issue_triage`.

use std::collections::{BTreeMap, BTreeSet};

use heiko_agent::event::StopReason;
use heiko_ui_client::graph::GraphResult;
use heiko_ui_kit_rune::assets::State;
use heiko_ui_plugin::{
    ProjectId,
    points::{self, AtProject, IssueHead},
    tree::Node,
};
use heiko_ui_state::{
    attention::Attention,
    client_graph_replica::PageState,
    launch::LaunchState,
    route::{IssuesView, PROJECT_PARAM, Route},
    view::{RunStatus as ViewRunStatus, RunView},
    workspace::headless::run_attention,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::super::{
    canonical_digest as digest,
    display_capped as display,
    plugin_helpers::{local_ui_get, local_ui_str},
};
use crate::{RuneShellState, format::run_state, plugins::contributions_by};

const BEADS_UI_NAMESPACE: &str = "heiko-beads-page";
const TRIAGE_UI_NAMESPACE: &str = "heiko-issue-triage";
const LUAU_PLUGINS: &str = "heiko-luau-plugins";
const ISSUES_PLUGIN: &str = "heiko-issues";
const BEADS_IMPORT_INPUT_SLOT: &str = "native/beads-import-input";
const MAX_EXPORT_BYTES: usize = 512 * 1024;
const PRIORITIES: &[&str] = &["P0", "P1", "P2", "P3"];

/// Populates `window.state` with Issues & Beads projections for the active route.
pub(super) fn insert(state: &RuneShellState, map: &mut Map<String, Value>) {
    if let Some(board) = capture_issues_board(state) {
        map.insert("issues_board".into(), board);
    }
    if let Some(beads) = capture_beads_page(state) {
        map.insert("beads_page".into(), beads);
    }
    if let Some(detail) = capture_issue_detail(state) {
        map.insert("issue_detail".into(), detail);
    }
    if let Some(triage) = capture_issue_triage(state) {
        map.insert("issue_triage".into(), triage);
    }
}

fn label_or(primary: &str, fallback: &str, limit: usize) -> String {
    if primary.is_empty() {
        fallback.to_owned()
    } else {
        display(primary, limit)
    }
}

fn multiline_capped(text: &str, limit: usize) -> String {
    let mut cleaned: String = text
        .chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .take(limit)
        .collect();
    cleaned.truncate(cleaned.floor_char_boundary(limit));
    cleaned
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

fn capture_issues_board(state: &RuneShellState) -> Option<Value> {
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
            let ws_runs: BTreeMap<String, (String, &'static str)> = workspace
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
        IssuesView::List => "list",
        IssuesView::Board | IssuesView::Page(_) => "board",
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
        let controls_revision =
            digest(("empty", &project, mode, &route_column, &route_filters));
        return Some(json!({
            "revision": controls_revision,
            "controls_revision": controls_revision,
            "project": project,
            "mode": mode,
            "has_book": false,
            "has_moves": false,
            "can_create_issue": false,
            "total_count": 0,
            "filtered_count": 0,
            "selected_column": Value::Null,
            "columns": [],
            "filters": [],
            "views": [],
            "issues": [],
        }));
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
        let count = col_counts.get(column.id.as_str()).copied().unwrap_or(0);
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

    let selected_column = route_column
        .as_ref()
        .filter(|id| raw_columns.iter().any(|(col_id, _, _)| col_id == *id))
        .cloned()
        .or_else(|| raw_columns.first().map(|(col_id, _, _)| col_id.clone()));

    let columns: Vec<Value> = raw_columns
        .iter()
        .map(|(id, title, count)| {
            let selected = selected_column.as_deref() == Some(id.as_str());
            json!({
                "id": id,
                "title": title,
                "count": count,
                "selected": selected,
            })
        })
        .collect();

    let filters: Vec<Value> = book
        .filters
        .iter()
        .map(|filter| {
            json!({
                "id": filter.id,
                "label": label_or(&filter.label, &filter.id, 80),
                "active": route_filters.contains(&filter.id),
            })
        })
        .collect();

    let mut seen_view_ids = BTreeSet::new();
    let mut view_ids = Vec::with_capacity(book.views.len());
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
        let base_id =
            digest((&target_plugin, &entry.link.page, &params, &entry.label));
        let id = if seen_view_ids.contains(&base_id) {
            digest((&base_id, index))
        } else {
            base_id
        };
        seen_view_ids.insert(id.clone());
        view_ids.push(id.clone());
        views.push(json!({
            "id": id,
            "label": label_or(&entry.label, &entry.link.page, 80),
            "selected": matches!(
                route_view,
                IssuesView::Page(selected_index) if selected_index == index
            ),
        }));
    }

    let can_create_issue = book.save.is_some() && !project.is_empty();

    let col_ids: Vec<&str> =
        raw_columns.iter().map(|(id, _, _)| id.as_str()).collect();
    let filter_ids: Vec<&str> =
        book.filters.iter().map(|f| f.id.as_str()).collect();
    let view_id_refs: Vec<&str> = view_ids.iter().map(String::as_str).collect();
    let controls_revision = digest((
        &project,
        mode,
        &selected_column,
        &route_filters,
        &col_ids,
        &filter_ids,
        &view_id_refs,
        can_create_issue,
    ));

    let pending_issue_launches: BTreeSet<String> = state.with_workspace(|ws| {
        visible_issues
            .iter()
            .filter(|issue| {
                matches!(
                    ws.issue_launch(&issue.id).map(|launch| &launch.state),
                    Some(LaunchState::Pending)
                )
            })
            .map(|issue| issue.id.clone())
            .collect()
    });

    let mut issue_sig = Vec::with_capacity(visible_issues.len());
    let mut issues = Vec::with_capacity(visible_issues.len());
    for issue in &visible_issues {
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

        let (run_title, run_status) = if let Some(last_run) = issue.runs.last()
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

        let item_rev =
            digest((&controls_revision, &issue.id, &column, can_start_run));

        issue_sig.push((
            issue.id.clone(),
            column.clone(),
            can_start_run,
            run_title.clone(),
            run_status.clone(),
            blocked_by.clone(),
        ));
        issues.push(json!({
            "id": issue.id,
            "revision": item_rev,
            "title": title,
            "column": column,
            "column_title": column_title,
            "priority": display(&issue.priority, 32),
            "runs": issue.runs.len(),
            "run_title": run_title,
            "run_status": run_status,
            "blocked_by": blocked_by,
            "can_start_run": can_start_run,
        }));
    }

    let revision = digest((&controls_revision, &issue_sig));
    let has_moves = !book.moves.is_empty();

    Some(json!({
        "revision": revision,
        "controls_revision": controls_revision,
        "project": project,
        "mode": mode,
        "has_book": true,
        "has_moves": has_moves,
        "can_create_issue": can_create_issue,
        "total_count": book.issues.len(),
        "filtered_count": issues.len(),
        "selected_column": selected_column,
        "columns": columns,
        "filters": filters,
        "views": views,
        "issues": issues,
    }))
}

fn export_fetch_key(project: &str) -> String {
    format!("beads-export/{project}")
}

fn export_ui_key(project: &str) -> String {
    format!("export:{project}")
}

fn phase_ui_key(project: &str) -> String {
    format!("phase:{project}")
}

fn extract_code_text(node: &Node) -> Option<&str> {
    match node {
        Node::Code { text, .. } => Some(text.as_str()),
        Node::Stack { children } | Node::Row { children } => {
            children.iter().find_map(extract_code_text)
        }
        _ => None,
    }
}

fn read_host_export(
    state: &RuneShellState,
    project: &str,
    plugin_export: Option<String>,
) -> Option<String> {
    if let Some(jsonl) =
        local_ui_str(state, BEADS_UI_NAMESPACE, &export_ui_key(project))
    {
        return Some(jsonl.to_owned());
    }

    if let Ok(cache) = state.fetched_trees.lock()
        && let Some(Some(Ok(node))) =
            cache.get(&(LUAU_PLUGINS.to_owned(), export_fetch_key(project)))
        && let Some(text) = extract_code_text(node)
    {
        return Some(text.to_owned());
    }

    plugin_export
}

fn is_beads_plugin_route(
    plugin: &str,
    page: &str,
    params: &BTreeMap<String, String>,
) -> bool {
    let get = |key: &str| params.get(key).map(String::as_str);
    (plugin == LUAU_PLUGINS
        && page == "luau-plugins"
        && get("entry") == Some(ISSUES_PLUGIN)
        && get("page") == Some("board")
        && get("view") == Some("beads"))
        || (plugin == ISSUES_PLUGIN
            && page == "board"
            && get("view") == Some("beads"))
}

fn is_beads_issues_page(state: &RuneShellState, index: usize) -> bool {
    let Some(project) =
        state.with_workspace(|ws| ws.active_project_id().map(|id| id.0))
    else {
        return false;
    };
    let at = AtProject::new(project);
    let Some((_, book)) = contributions_by(state, points::ISSUES, &at)
        .into_iter()
        .next()
    else {
        return false;
    };
    let Some(entry) = book.views.get(index) else {
        return false;
    };
    let get = |key: &str| entry.link.params.get(key).map(String::as_str);
    get("view") == Some("beads")
        && (get("entry") == Some(ISSUES_PLUGIN)
            || entry.link.plugin.as_deref() == Some(ISSUES_PLUGIN))
}

fn bound_export_jsonl(
    raw: &str,
    max_bytes: usize,
) -> (String, usize, bool, usize) {
    let byte_len = raw.len();
    let issue_count =
        raw.lines().filter(|line| !line.trim().is_empty()).count();
    if byte_len <= max_bytes {
        return (raw.to_owned(), issue_count, false, byte_len);
    }
    let mut out = String::new();
    for line in raw.split_inclusive('\n') {
        if out.len() + line.len() > max_bytes {
            break;
        }
        out.push_str(line);
    }
    (out, issue_count, true, byte_len)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum BeadsImportPhase {
    Idle,
    Confirming {
        target_project: String,
        line_count: usize,
    },
    Submitting,
    Succeeded {
        summary: String,
    },
    Failed {
        message: String,
    },
}

fn capture_beads_page(state: &RuneShellState) -> Option<Value> {
    let route_project = state.with_workspace(|ws| match ws.route() {
        Route::Plugin {
            plugin,
            page,
            params,
        } if is_beads_plugin_route(plugin, page, params) => {
            let project = params
                .get(PROJECT_PARAM)
                .cloned()
                .or_else(|| ws.active_project_id().map(|id| id.0))
                .unwrap_or_default();
            Some(project)
        }
        Route::Issues {
            view: IssuesView::Page(index),
            ..
        } => Some(format!("__issues_page__:{index}")),
        _ => None,
    })?;

    let project =
        if let Some(rest) = route_project.strip_prefix("__issues_page__:") {
            let index: usize = rest.parse().ok()?;
            if !is_beads_issues_page(state, index) {
                return None;
            }
            state
                .with_workspace(|ws| ws.active_project_id().map(|id| id.0))
                .unwrap_or_default()
        } else {
            route_project
        };

    let remote_conn = state.remote_connection();
    let offline = remote_conn == Some(false);

    let (
        active_matches,
        project_label,
        plugin_export,
        graph_state,
        graph_record_count,
    ) = state.with_workspace(|ws| {
        let active_id = ws.active_project_id().map(|id| id.0);
        let active_matches =
            !project.is_empty() && active_id.as_deref() == Some(&project);
        let catalog_project = ws
            .synced
            .catalog
            .project(&ProjectId(project.clone()))
            .filter(|p| !p.hidden);
        let label = catalog_project
            .map(|p| {
                if p.name.is_empty() {
                    p.id.0.clone()
                } else {
                    display(&p.name, 80)
                }
            })
            .unwrap_or_else(|| display(&project, 80));
        let plugin_export = catalog_project.and_then(|p| {
            p.plugins
                .get(ISSUES_PLUGIN)
                .and_then(|v| v.json().get("beads_export"))
                .and_then(Value::as_str)
                .or_else(|| {
                    p.plugins
                        .get(LUAU_PLUGINS)
                        .and_then(|v| v.json().get(ISSUES_PLUGIN))
                        .and_then(|v| v.get("beads_export"))
                        .and_then(Value::as_str)
                })
                .map(str::to_owned)
        });
        let graph = ws.client_graph_page(&project, None, remote_conn);
        let record_count = match &graph.projection {
            Some(GraphResult::Complete { records, .. }) => Some(records.len()),
            _ => None,
        };
        (
            active_matches && catalog_project.is_some(),
            label,
            plugin_export,
            graph.state,
            record_count,
        )
    });

    let book_count = if active_matches {
        let at = AtProject::new(project.clone());
        contributions_by(state, points::ISSUES, &at)
            .into_iter()
            .next()
            .map(|(_, book)| book.issues.len())
    } else {
        None
    };

    let denied = !active_matches
        || (remote_conn.is_some()
            && (graph_state == PageState::Denied
                || (state.client_scope.is_some()
                    && book_count.is_none()
                    && graph_record_count.is_none())));

    let (can_export, can_import, export) = if denied {
        (
            false,
            false,
            json!({
                "kind": "unavailable",
                "reason": "Project access is unavailable.",
            }),
        )
    } else if offline {
        let export = match graph_record_count.or(book_count) {
            Some(count) => json!({
                "kind": "partial_graph_only",
                "count": count,
            }),
            None => json!({
                "kind": "unavailable",
                "reason": "Offline: connect to your computer to export or import Beads JSONL.",
            }),
        };
        (false, false, export)
    } else if let Some(raw) = read_host_export(state, &project, plugin_export) {
        let (jsonl, issue_count, truncated, byte_len) =
            bound_export_jsonl(&raw, MAX_EXPORT_BYTES);
        let (preview_jsonl, _, _, _) = bound_export_jsonl(&jsonl, 32 * 1024);
        (
            true,
            true,
            json!({
                "kind": "ready",
                "jsonl": preview_jsonl,
                "issue_count": issue_count,
                "truncated": truncated,
                "byte_len": byte_len,
            }),
        )
    } else if let Some(count) = graph_record_count {
        (
            true,
            true,
            json!({
                "kind": "partial_graph_only",
                "count": count,
            }),
        )
    } else {
        (
            true,
            true,
            json!({
                "kind": "unavailable",
                "reason": "No Beads export loaded yet. Refresh to read from your computer.",
            }),
        )
    };

    let import_phase: BeadsImportPhase = if denied || offline {
        BeadsImportPhase::Idle
    } else {
        local_ui_get(state, BEADS_UI_NAMESPACE, &phase_ui_key(&project))
            .unwrap_or(BeadsImportPhase::Idle)
    };

    let revision = digest((
        &project,
        offline,
        can_export,
        can_import,
        &export,
        &import_phase,
    ));

    Some(json!({
        "project": project,
        "project_label": project_label,
        "revision": revision,
        "offline": offline,
        "can_export": can_export,
        "can_import": can_import,
        "export": export,
        "import_phase": import_phase,
        "import_input_slot": BEADS_IMPORT_INPUT_SLOT,
    }))
}

fn capture_issue_detail(state: &RuneShellState) -> Option<Value> {
    let (issue_id, project, launch_state_raw) =
        state.with_workspace(|workspace| {
            let Route::Issue { issue } = workspace.route() else {
                return None;
            };
            Some((
                issue.clone(),
                workspace
                    .active_project_id()
                    .map(|id| id.0)
                    .unwrap_or_default(),
                workspace
                    .issue_launch(issue)
                    .map(|launch| launch.state.clone()),
            ))
        })?;

    let mut found_issue: Option<IssueHead> = None;
    let mut found_column = String::new();
    let mut has_matching_moves = false;
    let mut keeper: Option<(&'static str, Option<String>)> = None;

    if !project.is_empty() {
        let at = AtProject::new(project.clone());
        for (plugin, book) in contributions_by(state, points::ISSUES, &at) {
            if let Some(issue) = book.issue(&issue_id) {
                found_column = book
                    .columns
                    .iter()
                    .find(|c| c.id == issue.column)
                    .map(|c| {
                        if c.title.is_empty() {
                            c.id.clone()
                        } else {
                            c.title.clone()
                        }
                    })
                    .unwrap_or_else(|| issue.column.clone());
                has_matching_moves =
                    book.moves.iter().any(|p| p.issue == issue_id);
                found_issue = Some(issue.clone());
                keeper = Some((plugin, book.edit.clone()));
                break;
            }
        }
    }

    let found = found_issue.is_some();
    let found_title = found_issue
        .as_ref()
        .map(|i| i.title.clone())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| issue_id.clone());
    let title = display(&found_title, 240);
    let description = found_issue
        .as_ref()
        .map(|i| multiline_capped(&i.description, 16_384))
        .unwrap_or_default();
    let column = display(&found_column, 80);
    let priority = found_issue
        .as_ref()
        .map(|i| display(&i.priority, 32))
        .unwrap_or_default();
    let show_priority_pill = !priority.is_empty() && keeper.is_none();
    let tags: Vec<String> = found_issue
        .as_ref()
        .map(|i| i.tags.iter().map(|tag| display(tag, 64)).collect())
        .unwrap_or_default();

    let mut run_ids = Vec::new();
    let mut runs = Vec::new();
    if let Some(issue) = &found_issue {
        let mut raw_runs: Vec<(String, &'static str)> = Vec::new();
        for rid in &issue.runs {
            raw_runs.push((rid.0.to_string(), "working"));
        }
        if let Some(made_in) = &issue.made_in {
            let id_str = made_in.0.to_string();
            if !raw_runs.iter().any(|(r, _)| r == &id_str) {
                raw_runs.push((id_str, "created in"));
            }
        }
        for (rid, kind) in raw_runs {
            let run_title = state
                .runs
                .iter()
                .find(|r| r.id == rid)
                .map(|r| display(&r.title, 180))
                .unwrap_or_else(|| rid.clone());
            run_ids.push(rid.clone());
            runs.push(json!({
                "id": rid,
                "title": run_title,
                "kind": kind,
            }));
        }
    }

    let map_deps = |deps: &[heiko_ui_plugin::points::IssueRef]| -> (Vec<String>, Vec<Value>) {
        let mut ids = Vec::with_capacity(deps.len());
        let mut values = Vec::with_capacity(deps.len());
        for dep in deps {
            let dep_title = if dep.title.is_empty() {
                dep.id.clone()
            } else {
                display(&dep.title, 180)
            };
            ids.push(dep.id.clone());
            values.push(json!({
                "id": dep.id,
                "title": dep_title,
            }));
        }
        (ids, values)
    };
    let (waits_ids, waits_on) = found_issue
        .as_ref()
        .map(|issue| map_deps(&issue.waits_on))
        .unwrap_or_default();
    let (blocks_ids, blocks) = found_issue
        .as_ref()
        .map(|issue| map_deps(&issue.blocks))
        .unwrap_or_default();

    let prs: Vec<Value> = found_issue
        .as_ref()
        .map(|issue| {
            issue
                .prs
                .iter()
                .map(|pr| {
                    json!({
                        "repo": display(&pr.repo, 120),
                        "number": pr.number,
                        "state": display(&pr.state, 32),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let (launch_state, launch_error) = match launch_state_raw {
        Some(LaunchState::Pending) => ("pending", None),
        Some(LaunchState::Failed(error)) => {
            ("failed", Some(display(&error, 240)))
        }
        None => ("idle", None),
    };

    let can_launch = found && !project.is_empty() && launch_state != "pending";
    let can_edit = found
        && !project.is_empty()
        && keeper
            .as_ref()
            .is_some_and(|(_, edit_action)| edit_action.is_some());
    let has_triage = found && !project.is_empty() && keeper.is_some();
    let has_moves = has_matching_moves && !project.is_empty();

    let revision = digest((
        &project,
        &issue_id,
        found,
        &title,
        &column,
        launch_state,
        can_launch,
        can_edit,
        &waits_ids,
        &blocks_ids,
        &run_ids,
    ));

    Some(json!({
        "revision": revision,
        "project": project,
        "issue": issue_id,
        "found": found,
        "title": title,
        "description": description,
        "column": column,
        "priority": priority,
        "show_priority_pill": show_priority_pill,
        "tags": tags,
        "runs": runs,
        "waits_on": waits_on,
        "blocks": blocks,
        "prs": prs,
        "launch_state": launch_state,
        "launch_error": launch_error,
        "can_launch": can_launch,
        "can_edit": can_edit,
        "has_triage": has_triage,
        "has_moves": has_moves,
    }))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct StoredFeedback {
    request: Option<String>,
    feedback: Value,
}

fn feedback_key(project: &str, issue: &str) -> String {
    format!("feedback:{project}:{issue}")
}

fn capture_issue_triage(state: &RuneShellState) -> Option<Value> {
    let (issue_id, project) = state.with_workspace(|workspace| {
        let Route::Issue { issue } = workspace.route() else {
            return None;
        };
        let project = workspace.active_project_id()?.0;
        (!project.is_empty()).then(|| (issue.clone(), project))
    })?;

    let at = AtProject::new(project.clone());
    let mut found = None;
    for (plugin, book) in contributions_by(state, points::ISSUES, &at) {
        if let Some(issue) = book.issue(&issue_id) {
            found = Some((plugin, book.clone(), issue.clone()));
            break;
        }
    }
    let (_plugin, book, issue) = found?;

    let current_column = issue.column.clone();
    let priority = display(&issue.priority, 32);
    let edit_action = book.edit.clone().filter(|action| !action.is_empty());
    let can_edit_priority = edit_action.is_some();

    let mut moves = Vec::new();
    let mut has_reason_slot = false;
    for answer in &issue.triage {
        let to = answer
            .args
            .get("to")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if to.is_empty() || answer.action.is_empty() {
            continue;
        }
        let label = if answer.label.is_empty() {
            display(&to, 64)
        } else {
            display(&answer.label, 64)
        };
        let needs_reason = to == "blocked"
            || answer
                .args
                .get("needs_reason")
                .and_then(Value::as_bool)
                .unwrap_or(false);
        if needs_reason {
            has_reason_slot = true;
        }
        let move_rev = digest((
            &project,
            &issue_id,
            &current_column,
            &to,
            &label,
            needs_reason,
            &answer.action,
            &answer.args,
        ));
        moves.push(json!({
            "to": to,
            "label": label,
            "needs_reason": needs_reason,
            "revision": move_rev,
        }));
    }

    let mut proposals = Vec::new();
    for proposed in book.moves_of(&issue_id) {
        if proposed.id.is_empty() {
            continue;
        }
        let confirm_label = if proposed.confirm.label.is_empty() {
            "Confirm".to_owned()
        } else {
            display(&proposed.confirm.label, 80)
        };
        let refuse_label = if proposed.refuse.label.is_empty() {
            "Refuse".to_owned()
        } else {
            display(&proposed.refuse.label, 80)
        };
        let title = display(&proposed.title, 180);
        let line = display(&proposed.line, 320);
        let base_column = current_column.clone();
        let prop_rev = digest((
            &project,
            &issue_id,
            &proposed.id,
            &base_column,
            &proposed.to,
            &title,
            &line,
            &confirm_label,
            &refuse_label,
            &proposed.confirm.action,
            &proposed.confirm.args,
            &proposed.refuse.action,
            &proposed.refuse.args,
        ));
        proposals.push(json!({
            "id": proposed.id,
            "project": project,
            "issue": issue_id,
            "base_column": base_column,
            "to": proposed.to,
            "title": title,
            "line": line,
            "confirm_label": confirm_label,
            "refuse_label": refuse_label,
            "revision": prop_rev,
        }));
    }

    let feedback: Option<Value> = local_ui_get::<StoredFeedback>(
        state,
        TRIAGE_UI_NAMESPACE,
        &feedback_key(&project, &issue_id),
    )
    .map(|stored| stored.feedback);

    let revision = digest((
        &project,
        &issue_id,
        &current_column,
        &priority,
        can_edit_priority,
        &moves,
        &proposals,
        &feedback,
    ));

    Some(json!({
        "project": project,
        "issue": issue_id,
        "revision": revision,
        "current_column": current_column,
        "priority": priority,
        "can_edit_priority": can_edit_priority,
        "priorities": PRIORITIES,
        "moves": moves,
        "proposals": proposals,
        "has_reason_slot": has_reason_slot,
        "feedback": feedback,
    }))
}
