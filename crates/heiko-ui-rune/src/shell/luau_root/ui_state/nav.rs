//! Direct-bridge `window.state` capture for Nav, Lists & Discovery screens:
//! `active_work`, `history`, `sidebar`, `phone_drawer`, `phone_navigation`,
//! `inbox_list`, `inbox_preview`, `plugin_chats`, and `plugin_directory`.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use heiko_ui_plugin::{
    ENTRY,
    Group,
    SCOPE,
    points::{self, AtApp, AtProject, InboxItem as PluginItem},
};
use heiko_ui_state::{
    active::{ActiveRun, Lane},
    attention::Attention,
    client_navigation::NavigationSnapshot,
    plugins::registry,
    project_workspace::WorkspaceSidebarIndicator,
    route::{Route, Tab as WorkspaceTab},
    workspace::headless::{HeadlessWorkspace, run_attention},
};
use serde_json::{Map, Value, json};

use crate::{
    PluginEntry,
    RuneShellState,
    bridge::{luau_title_policy, plugin_roles},
    format::{format_tokens, run_state, status_display_label},
    plugins::{contributions_by, link_to_route},
    shell::luau_root::{
        canonical_digest as digest,
        display_capped as display,
        phone_layout,
        plugin_helpers::catalog_plugin_data_raw,
    },
    state::{
        InboxItem,
        ResolvedInboxItem,
        RunStatus,
        RunSummary,
        ShellRoute,
        inbox_plugin_resolution_id,
    },
};

const ACTIVE_WORK_MAX_ROWS: usize = 64;
const PLUGIN_CHATS_MAX_SCOPES: usize = 32;
const PLUGIN_CHATS_MAX_CHATS: usize = 32;
const MANAGER: &str = "heiko-luau-plugins";
const MANAGER_PAGE: &str = "luau-plugins";
const PACKAGE_ID_PARAM: &str = "package_id";
const SIDEBAR_KEY: &str = "desktop-sidebar";
const PHONE_DRAWER_KEY: &str = "phone-sidebar";

/// Populates Nav, Lists & Discovery domain keys into `window.state`.
pub(super) fn populate(
    map: &mut Map<String, Value>,
    state: &RuneShellState,
    navigation: &NavigationSnapshot,
) {
    let compact = phone_layout(state);
    let project = navigation.project.as_deref();

    let (active_work, history, plugin_chats, plugin_directory) = state
        .with_workspace(|ws| {
            (
                capture_active_work(state, ws),
                capture_history(state, ws),
                capture_plugin_chats(ws),
                capture_plugin_directory(state, ws),
            )
        });

    if let Some(v) = active_work {
        map.insert("active_work".into(), strip_nulls(v));
    }
    if let Some(v) = history {
        map.insert("history".into(), strip_nulls(v));
    }
    let sidebar_val = strip_nulls(capture_sidebar(state, project, compact));
    if compact {
        map.insert("phone_drawer".into(), sidebar_val);
        map.insert(
            "phone_navigation".into(),
            strip_nulls(capture_phone_navigation(state)),
        );
    } else {
        map.insert("sidebar".into(), sidebar_val);
    }
    if let Some(phone_list) = capture_phone_list(state, navigation, project) {
        map.insert("phone_list".into(), strip_nulls(phone_list));
    }
    if let Some(v) = capture_inbox_list(state, compact) {
        map.insert("inbox_list".into(), strip_nulls(v));
    }
    if let Some(v) = capture_inbox_preview(state, compact) {
        map.insert("inbox_preview".into(), strip_nulls(v));
    }
    if let Some(v) = plugin_chats {
        map.insert("plugin_chats".into(), strip_nulls(v));
    }
    if let Some(v) = plugin_directory {
        map.insert("plugin_directory".into(), strip_nulls(v));
    }
}

fn strip_nulls(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (k, strip_nulls(v)))
                .collect(),
        ),
        Value::Array(items) => {
            Value::Array(items.into_iter().map(strip_nulls).collect())
        }
        other => other,
    }
}

/// Applies live `history_selected` state from `Live` onto `props["state"]["history"]`.
pub(crate) fn apply_history_selection(
    ui_state: &mut serde_json::Map<String, Value>,
    selected_project: Option<&str>,
    selected_run: &str,
) {
    let Some(history) = ui_state.get_mut("history") else {
        return;
    };
    let active_project = history.get("project").and_then(Value::as_str);
    if active_project != selected_project {
        return;
    }
    let Some(rows) = history.get_mut("rows").and_then(Value::as_array_mut)
    else {
        return;
    };
    let mut found = None;
    for (idx, row) in rows.iter_mut().enumerate() {
        let is_selected =
            row.get("id").and_then(Value::as_str) == Some(selected_run);
        row["selected"] = Value::Bool(is_selected);
        if is_selected {
            found = Some(idx);
        }
    }
    if let Some(idx) = found {
        history["selected_run"] = Value::String(selected_run.to_owned());
        history["anchor_index"] = json!(idx);
    }
}

fn capture_active_work(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
) -> Option<Value> {
    if !matches!(workspace.route(), Route::Active) {
        return None;
    }
    let work = workspace.active_work();
    let mut lanes = Vec::new();
    let mut remaining = ACTIVE_WORK_MAX_ROWS;

    for lane in Lane::ALL {
        if remaining == 0 {
            break;
        }
        let key = match lane {
            Lane::NeedsYou => "needs_you",
            Lane::Working => "working",
            Lane::Idle => "idle",
        };
        let lane_rows: Vec<&ActiveRun> = work.lane(lane).collect();
        if lane_rows.is_empty() {
            continue;
        }
        let count = lane_rows.len();
        let mut rows = Vec::with_capacity(count.min(remaining));
        for item in lane_rows.into_iter().take(remaining) {
            let cancelling = item.live
                && state.cancelling_runs.contains(item.run.0.as_ref());
            let run_st = state
                .runs
                .iter()
                .find(|run| run.id == item.run.0.as_ref())
                .map_or(heiko_ui_kit_rune::assets::State::Idle, run_state);
            let tone = match run_st {
                heiko_ui_kit_rune::assets::State::Working => "info",
                heiko_ui_kit_rune::assets::State::Asks
                | heiko_ui_kit_rune::assets::State::Flagged
                | heiko_ui_kit_rune::assets::State::Held
                | heiko_ui_kit_rune::assets::State::Limit
                | heiko_ui_kit_rune::assets::State::Cap => "warn",
                heiko_ui_kit_rune::assets::State::Failing => "bad",
                heiko_ui_kit_rune::assets::State::ReadyToLand
                | heiko_ui_kit_rune::assets::State::Met
                | heiko_ui_kit_rune::assets::State::Goal => "good",
                heiko_ui_kit_rune::assets::State::Idle => "neutral",
            };
            let unread_label = (item.unread > 0).then(|| {
                heiko_ui_data::format::counted(item.unread, "new reply")
            });
            let project = display(&item.project_name, 120);
            let context = match &item.issue {
                Some(issue) if !issue.is_empty() => {
                    format!("{project} · {}", display(issue, 80))
                }
                _ => project,
            };
            let revision = digest(&(
                item.run.0.as_ref(),
                item.project.0.as_str(),
                key,
                item.live,
                cancelling,
            ));
            rows.push(json!({
                "run": item.run.0.as_ref(),
                "revision": revision,
                "project": item.project.0,
                "title": display(&item.title, 200),
                "context": context,
                "tone": tone,
                "unread_label": unread_label,
                "live": item.live,
                "cancelling": cancelling,
            }));
        }
        remaining = remaining.saturating_sub(rows.len());
        lanes.push(json!({
            "key": key,
            "title": lane.title(),
            "count": count,
            "accent": lane == Lane::NeedsYou,
            "rows": rows,
        }));
    }

    let revision = digest(&lanes);
    Some(json!({
        "revision": revision,
        "title": "Active work",
        "empty_message": "No run is open in any project.",
        "lanes": lanes,
    }))
}

fn capture_history(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
) -> Option<Value> {
    if workspace.route() != &Route::History {
        return None;
    }
    let active = workspace.active_project_id();
    let active_str = active.as_ref().map(|id| id.as_str());
    let scoped: Vec<&RunSummary> = state
        .runs
        .iter()
        .filter(|run| {
            active_str.is_none_or(|project| run.project_id == project)
        })
        .collect();
    let count = scoped.len();
    let identity: Vec<(&str, &str)> = scoped
        .iter()
        .map(|run| (run.id.as_str(), run.project_id.as_str()))
        .collect();
    let revision = digest((active_str, identity));
    let rows: Vec<Value> = scoped
        .iter()
        .map(|run| {
            let status = status_display_label(run.status).to_owned();
            let subtitle =
                format!("{} · {} · {}", run.repository, run.branch, run.model);
            let meta = format!("{} · {status}", format_tokens(run.tokens_used));
            json!({
                "id": run.id,
                "project": display(&run.project_id, 120),
                "title": display(&run.title, 120),
                "subtitle": display(&subtitle, 160),
                "meta": display(&meta, 80),
                "status": status,
                "selected": false,
            })
        })
        .collect();
    Some(json!({
        "revision": revision,
        "project": active.map(|id| id.0),
        "count": count,
        "start": 0,
        "anchor_index": Value::Null,
        "selected_run": Value::Null,
        "rows": rows,
    }))
}

fn capture_sidebar(
    state: &RuneShellState,
    project: Option<&str>,
    compact: bool,
) -> Value {
    let mut rows = Vec::new();
    let mut footer_rows = Vec::new();
    let mut ids = HashSet::new();
    let mut identity: Vec<(String, Option<String>)> = Vec::new();

    let push_row = |rows: &mut Vec<Value>,
                    ids: &mut HashSet<String>,
                    identity: &mut Vec<(String, Option<String>)>,
                    id: String,
                    row: Value,
                    mount: Option<String>| {
        if ids.insert(id.clone()) {
            identity.push((id, mount));
            rows.push(row);
        }
    };

    let heading = |id: &str, label: &str| {
        json!({
            "id": id,
            "label": label,
            "detail": Value::Null,
            "selected": false,
            "kind": { "kind": "heading" },
        })
    };

    let link =
        |id: &str, label: &str, detail: Option<String>, selected: bool| {
            json!({
                "id": id,
                "label": label,
                "detail": detail,
                "selected": selected,
                "kind": { "kind": "link" },
            })
        };

    if compact && !state.projects.is_empty() {
        push_row(
            &mut rows,
            &mut ids,
            &mut identity,
            "heading-projects".into(),
            heading("heading-projects", "Projects"),
            None,
        );
        for entry in &state.projects {
            let id = address_id("nav-project", &entry.id);
            push_row(
                &mut rows,
                &mut ids,
                &mut identity,
                id.clone(),
                link(
                    &id,
                    &entry.name,
                    None,
                    project == Some(entry.id.as_str()),
                ),
                None,
            );
        }
    }

    let (route, work) = state.with_workspace(|ws| {
        let work = ws.active_work();
        (
            ws.route().clone(),
            if work.needs_you() > 0 {
                work.needs_you()
            } else {
                work.len()
            },
        )
    });

    push_row(
        &mut rows,
        &mut ids,
        &mut identity,
        "nav-new-run".into(),
        link(
            "nav-new-run",
            "New run",
            Some("Ctrl+N".into()),
            state.route == ShellRoute::NewRun,
        ),
        None,
    );
    push_row(
        &mut rows,
        &mut ids,
        &mut identity,
        "btn-search".into(),
        link(
            "btn-search",
            "Search",
            Some("Ctrl+K".into()),
            state.overlay.is_search(),
        ),
        None,
    );
    push_row(
        &mut rows,
        &mut ids,
        &mut identity,
        "nav-inbox".into(),
        link(
            "nav-inbox",
            "Inbox",
            count_opt(state.attention_count()),
            state.route == ShellRoute::Inbox,
        ),
        None,
    );
    push_row(
        &mut rows,
        &mut ids,
        &mut identity,
        "nav-active".into(),
        link(
            "nav-active",
            "Active work",
            count_opt(work),
            state.route == ShellRoute::Active,
        ),
        None,
    );
    push_row(
        &mut rows,
        &mut ids,
        &mut identity,
        "heading-runs".into(),
        heading("heading-runs", "Runs"),
        None,
    );

    if let Some(project) = project {
        let runs: Vec<&RunSummary> = state
            .runs
            .iter()
            .filter(|run| run.project_id == project)
            .collect();
        let present: HashSet<&str> =
            runs.iter().map(|run| run.id.as_str()).collect();
        let mut children: BTreeMap<&str, Vec<&RunSummary>> = BTreeMap::new();
        let mut roots = Vec::new();
        for run in runs {
            if let Some(parent) = run.parent_id.as_deref()
                && parent != run.id
                && present.contains(parent)
            {
                children.entry(parent).or_default().push(run);
            } else {
                roots.push(run);
            }
        }
        let make_run =
            |run: &RunSummary, child: bool, collapsed: Option<bool>| {
                let id = address_id("nav-run", &run.id);
                let row = json!({
                    "id": id,
                    "label": run.title,
                    "detail": Value::Null,
                    "selected": state.route == ShellRoute::Run(run.id.clone()),
                    "kind": {
                        "kind": "run",
                        "status": run.status.label(),
                        "child": child,
                        "collapsed": collapsed,
                    },
                });
                (id, row)
            };
        for run in roots {
            let grouped = children.get(run.id.as_str());
            let collapsed =
                grouped.map(|_| state.collapsed_run_trees.contains(&run.id));
            let (id, row) = make_run(run, false, collapsed);
            push_row(&mut rows, &mut ids, &mut identity, id, row, None);
            if let Some(group) = grouped.filter(|_| collapsed == Some(false)) {
                for child in group {
                    let (cid, crow) = make_run(child, true, None);
                    push_row(
                        &mut rows,
                        &mut ids,
                        &mut identity,
                        cid,
                        crow,
                        None,
                    );
                }
            }
        }

        push_row(
            &mut rows,
            &mut ids,
            &mut identity,
            "heading-project".into(),
            heading("heading-project", "Project"),
            None,
        );
        let workspace_status =
            state.active_workspace_sidebar_indicator().map(|value| {
                match value {
                    WorkspaceSidebarIndicator::Conflict => "Conflict",
                    WorkspaceSidebarIndicator::Dirty => "Modified",
                }
                .to_owned()
            });
        push_row(
            &mut rows,
            &mut ids,
            &mut identity,
            "nav-workspace".into(),
            link(
                "nav-workspace",
                "Workspace",
                workspace_status,
                state.route == ShellRoute::Workspace,
            ),
            None,
        );
        push_row(
            &mut rows,
            &mut ids,
            &mut identity,
            "nav-repositories".into(),
            link(
                "nav-repositories",
                "Repositories",
                count_opt(state.repositories.len()),
                state.route == ShellRoute::Repositories,
            ),
            None,
        );
        push_row(
            &mut rows,
            &mut ids,
            &mut identity,
            "nav-issues".into(),
            link(
                "nav-issues",
                "Issues",
                None,
                matches!(route, Route::Issues { .. } | Route::Issue { .. }),
            ),
            None,
        );
        for (plugin, entry) in contributions_by(
            state,
            points::SIDEBAR_PROJECT,
            &AtProject {
                project: project.into(),
            },
        ) {
            if !entry.label.eq_ignore_ascii_case("Issues") {
                let target = link_to_route(state, plugin, entry.to);
                let id = address_id(
                    "nav-plugin",
                    (plugin, heiko_ui_client::route::Route::from(&target)),
                );
                push_row(
                    &mut rows,
                    &mut ids,
                    &mut identity,
                    id.clone(),
                    link(&id, &entry.label, entry.detail, route == target),
                    None,
                );
            }
        }
    }

    push_row(
        &mut footer_rows,
        &mut ids,
        &mut identity,
        "nav-plugins".into(),
        link(
            "nav-plugins",
            "Plugins",
            None,
            state.route == ShellRoute::Plugins,
        ),
        None,
    );
    push_row(
        &mut footer_rows,
        &mut ids,
        &mut identity,
        "nav-history".into(),
        link(
            "nav-history",
            "History",
            None,
            state.route == ShellRoute::History,
        ),
        None,
    );
    let phones_selected = if !compact
        && registry().get("heiko-phones").is_some()
    {
        matches!(&route, Route::Plugin { plugin, .. } if plugin == "heiko-phones")
    } else {
        state.route == ShellRoute::Pairing
    };
    push_row(
        &mut footer_rows,
        &mut ids,
        &mut identity,
        "nav-pairing".into(),
        link("nav-pairing", "Phones", None, phones_selected),
        None,
    );
    push_row(
        &mut footer_rows,
        &mut ids,
        &mut identity,
        "nav-models".into(),
        link(
            "nav-models",
            "Models and accounts",
            None,
            state.route == ShellRoute::Models,
        ),
        None,
    );
    for (plugin, entry) in contributions_by(state, points::EVERYWHERE, &AtApp) {
        if !entry.label.eq_ignore_ascii_case("Phones") {
            let target = link_to_route(state, plugin, entry.to);
            let id = address_id(
                "nav-app",
                (plugin, heiko_ui_client::route::Route::from(&target)),
            );
            push_row(
                &mut footer_rows,
                &mut ids,
                &mut identity,
                id.clone(),
                link(&id, &entry.label, entry.detail, route == target),
                None,
            );
        }
    }

    let source = if compact {
        PHONE_DRAWER_KEY
    } else {
        SIDEBAR_KEY
    };
    let revision = digest((source, project, identity));
    let count = rows.len();
    json!({
        "revision": revision,
        "count": count,
        "start": 0,
        "anchor_index": Value::Null,
        "rows": rows,
        "footer_rows": footer_rows,
    })
}

fn capture_phone_navigation(state: &RuneShellState) -> Value {
    let (tab, back, project_name, unsent, active, route) = state
        .with_workspace(|workspace| {
            (
                workspace.route().tab(),
                workspace.can_go_back(),
                workspace.active_project_id().and_then(|project| {
                    workspace
                        .synced
                        .catalog
                        .projects
                        .iter()
                        .find(|entry| entry.id == project)
                        .map(|entry| entry.name.clone())
                }),
                workspace.pairing.unsent.len(),
                workspace.active_project_id(),
                heiko_ui_client::route::Route::from(workspace.route()),
            )
        });
    let tab_str = match tab {
        WorkspaceTab::Inbox => "inbox",
        WorkspaceTab::Issues => "issues",
        WorkspaceTab::Runs => "runs",
        WorkspaceTab::More => "more",
    };
    let run = state.active_run_id();
    let cancellation = state.can_cancel_active_run().then(|| {
        if state.is_cancelling_active_run() {
            "pending"
        } else {
            "available"
        }
    });
    let title = crate::shell::active_route_title(state);
    let attention = state.attention_count();
    let details = run.is_some();
    let revision = digest((
        route,
        active,
        run,
        &title,
        tab_str,
        &project_name,
        back,
        attention,
        unsent,
        details,
        cancellation,
    ));
    json!({
        "revision": revision,
        "title": title,
        "tab": tab_str,
        "project": project_name,
        "back": back,
        "drawer_open": false,
        "attention": attention,
        "unsent": unsent,
        "details": details,
        "cancellation": cancellation,
    })
}

fn capture_inbox_list(state: &RuneShellState, compact: bool) -> Option<Value> {
    let (done, item, project, loaded, run_meta) =
        state.with_workspace(|workspace| {
            let Route::Inbox { done, item } = workspace.route() else {
                return None;
            };
            let run_meta: BTreeMap<
                String,
                (Option<String>, Option<&'static str>),
            > = workspace
                .synced
                .runs
                .iter()
                .map(|run| {
                    let started = run.started.trim();
                    let timestamp =
                        (!started.is_empty()).then(|| display(started, 32));
                    let mark = match run_attention(run) {
                        Attention::Asks { .. } => Some("ask"),
                        Attention::ReadyToLand { .. }
                        | Attention::Queued(_)
                        | Attention::Landed => Some("landed"),
                        Attention::WouldConflict { .. }
                        | Attention::ConflictsOnMain { .. }
                        | Attention::Failed => Some("failed"),
                        Attention::Working { .. } => Some("running"),
                        Attention::Interrupted
                        | Attention::Dropped
                        | Attention::Idle => None,
                    };
                    (run.id.0.to_string(), (timestamp, mark))
                })
                .collect();
            Some((
                *done,
                item.clone(),
                workspace.active_project_id(),
                workspace.inbox_history_available(),
                run_meta,
            ))
        })?;
    let project = project.map(|id| id.0).unwrap_or_default();
    let mut seen_plugin_ids = BTreeSet::new();
    let mut ambiguous = BTreeSet::new();
    let plugins = state.plugin_inbox_items();
    for (owner, item) in &plugins {
        if !seen_plugin_ids.insert((*owner, item.id.as_str())) {
            ambiguous.insert((*owner, item.id.as_str()));
        }
    }
    let resolved = state.done_inbox_entries_with(&plugins);
    let wait = state.waiting_inbox_items();
    let plugins: Vec<_> = plugins
        .iter()
        .filter(|(owner, item)| {
            *owner != "heiko-direnv"
                && !ambiguous.contains(&(*owner, item.id.as_str()))
        })
        .collect();

    let selected = if compact && item.is_none() {
        None
    } else if done {
        match item.as_ref() {
            Some(id) => resolved.iter().find(|entry| &entry.id == id),
            None => resolved.first(),
        }
        .map(|entry| entry.id.as_str())
    } else {
        match item.as_ref() {
            Some(id) => wait
                .iter()
                .find(|entry| &entry.id == id || &entry.run_id == id)
                .copied(),
            None => wait.first().copied(),
        }
        .map(|entry| entry.id.as_str())
    };
    let controls_revision = digest((&project, done, compact));
    let run_ids: Vec<String> = if done {
        resolved
            .iter()
            .map(|entry| digest((&project, done, &entry.id, &entry.run_id)))
            .collect()
    } else {
        wait.iter()
            .map(|entry| digest((&project, done, &entry.id, &entry.run_id)))
            .collect()
    };
    let revision = digest((&controls_revision, &run_ids));
    let count = run_ids.len();
    let rows: Vec<Value> = (0..count)
        .map(|index| {
            let key = &run_ids[index];
            let (item_id, run, title, caption, mark, timestamp) = if done {
                let entry = &resolved[index];
                let caption = if entry.resolution.is_empty() {
                    &entry.summary
                } else {
                    &entry.resolution
                };
                let timestamp = entry.run_id.as_deref().and_then(|id| {
                    run_meta.get(id).and_then(|(ts, _)| ts.clone())
                });
                (
                    &entry.id,
                    entry.run_id.as_ref(),
                    &entry.title,
                    caption,
                    Some("done".to_owned()),
                    timestamp,
                )
            } else {
                let entry = wait[index];
                let meta = run_meta.get(entry.run_id.as_str());
                let mark = meta
                    .and_then(|(_, mark)| *mark)
                    .unwrap_or_else(|| run_status_mark(entry.status))
                    .to_owned();
                let timestamp = meta.and_then(|(ts, _)| ts.clone());
                (
                    &entry.id,
                    Some(&entry.run_id),
                    &entry.title,
                    &entry.summary,
                    Some(mark),
                    timestamp,
                )
            };
            json!({
                "id": key,
                "revision": digest((&controls_revision, key)),
                "title": display(title, 156),
                "caption": display(caption, 190),
                "selected": selected == Some(item_id.as_str()),
                "selectable": !compact || run.is_some(),
                "mark": mark,
                "timestamp": timestamp,
            })
        })
        .collect();

    let has_plugin_rows = !done && !plugins.is_empty();
    Some(json!({
        "revision": revision,
        "controls_revision": controls_revision,
        "waiting": wait.len() + plugins.len(),
        "done": resolved.len(),
        "showing_done": done,
        "loaded": loaded,
        "preview": selected.is_some(),
        "has_plugin_rows": has_plugin_rows,
        "count": count,
        "start": 0,
        "anchor_index": Value::Null,
        "rows": rows,
    }))
}

enum InboxPreviewTarget {
    Waiting(InboxItem),
    Done(ResolvedInboxItem),
    Plugin {
        owner: &'static str,
        item: Box<PluginItem>,
    },
}

fn capture_inbox_preview(
    state: &RuneShellState,
    compact: bool,
) -> Option<Value> {
    let (route, project) = state.with_workspace(|workspace| {
        (workspace.route().clone(), workspace.active_project_id())
    });
    let Route::Inbox { done, item } = &route else {
        return None;
    };
    if compact && item.is_none() {
        return None;
    }
    let project = project.map(|id| id.0);
    let target =
        if *done {
            InboxPreviewTarget::Done(state.done_preview_item()?)
        } else if let Some(selected) =
            item.as_ref().filter(|id| id.starts_with("inbox-plugin/"))
        {
            let (owner, item) = state.plugin_inbox_items().into_iter().find(
                |(owner, item)| {
                    inbox_plugin_resolution_id(owner, &item.id) == *selected
                },
            )?;
            InboxPreviewTarget::Plugin {
                owner,
                item: Box::new(item),
            }
        } else {
            InboxPreviewTarget::Waiting(state.inbox_preview_item()?.clone())
        };

    let (id, run, title, caption) = match &target {
        InboxPreviewTarget::Waiting(item) => {
            (&item.id, Some(item.run_id.as_str()), &item.title, "")
        }
        InboxPreviewTarget::Done(item) => {
            (&item.id, item.run_id.as_deref(), &item.title, "")
        }
        InboxPreviewTarget::Plugin { item, .. } => (
            &item.id,
            item.run.as_ref().map(|id| id.0.as_ref()),
            &item.title,
            item.prompt.as_str(),
        ),
    };
    let (open_run, reply) = state.with_workspace(|workspace| {
        let target_run = run.and_then(|id| {
            workspace.synced.runs.iter().find(|entry| {
                entry.id.0.as_ref() == id
                    && workspace.run_in_active_project(entry)
            })
        });
        let reply = matches!(target, InboxPreviewTarget::Waiting(_))
            && target_run.is_some_and(|run| {
                run.ending.is_none()
                    && workspace.composer_target_run().as_ref() == Some(&run.id)
            });
        (target_run.map(|run| run.id.0.to_string()), reply)
    });
    let answers: Vec<Value> = match &target {
        InboxPreviewTarget::Plugin { owner, item } => item
            .actions
            .iter()
            .enumerate()
            .map(|(index, action)| {
                json!({
                    "id": digest((owner, &item.id, index, action)),
                    "label": display(&action.label, 124),
                    "primary": action.primary,
                })
            })
            .collect(),
        _ => Vec::new(),
    };
    let revision =
        digest((*done, item.as_deref(), &project, id, run, &answers, compact));
    let can_send = reply
        && (!state.composer_text().trim().is_empty()
            || !state.composer_images.is_empty());
    Some(json!({
        "revision": revision,
        "title": display(title, 156),
        "caption": display(caption, 190),
        "can_open_run": open_run.is_some(),
        "has_reply": reply,
        "can_send": can_send,
        "answers": answers,
    }))
}

fn capture_plugin_chats(workspace: &HeadlessWorkspace) -> Option<Value> {
    let Route::Plugin {
        plugin,
        page,
        params,
    } = workspace.route()
    else {
        return None;
    };
    if plugin != MANAGER || page != MANAGER_PAGE || params.contains_key("page")
    {
        return None;
    }

    let catalog = &workspace.synced.catalog;
    let managed = catalog_plugin_data_raw(workspace, MANAGER);
    let raw_entries = managed
        .and_then(|data| data.get("plugins"))
        .and_then(Value::as_array);

    let requested_entry = params
        .get(ENTRY)
        .map(|entry| entry.trim())
        .filter(|entry| !entry.is_empty());
    let requested_id = params.get(PACKAGE_ID_PARAM).map(String::as_str);

    if let Some(entry_name) = requested_entry
        && let Some(entries) = raw_entries
        && let Some(found) = entries.iter().find(|entry| {
            entry.get("name").and_then(Value::as_str) == Some(entry_name)
                && requested_id
                    .is_none_or(|wanted| plugin_entry_id(entry) == wanted)
        })
        && found
            .get("app")
            .and_then(|app| app.get("page"))
            .is_some_and(|page| !page.is_null())
    {
        return None;
    }

    let own_project = managed
        .and_then(|data| data.get("own_project"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned);

    let can_write_plugin = managed.is_some()
        && catalog.plugins.iter().any(|info| info.name == MANAGER);

    let workspace_available = own_project.as_deref().is_some_and(|own_id| {
        let project_ok = catalog
            .projects
            .iter()
            .find(|project| project.id.as_str() == own_id)
            .is_some_and(|project| !project.hidden);
        let has_repo = catalog
            .repos
            .iter()
            .any(|repo| repo.project.as_str() == own_id);
        let repo_ok = !has_repo
            || catalog
                .repos
                .iter()
                .any(|repo| repo.project.as_str() == own_id && !repo.hidden);
        project_ok && repo_ok
    });

    let notice = if !can_write_plugin {
        Some("Plugin writing is unavailable.")
    } else if !workspace_available {
        Some("The plugins repository is not listed yet.")
    } else {
        None
    };

    let entry = requested_entry.map(|name| display(name, 128));
    let selected_scope = if entry.is_some() {
        params
            .get(SCOPE)
            .map(|scope| scope.trim().to_owned())
            .unwrap_or_default()
    } else {
        String::new()
    };

    let mut scopes = Vec::new();
    if entry.is_some() {
        scopes.push(json!({
            "id": "",
            "label": "Everywhere",
            "selected": selected_scope.is_empty(),
        }));
        for project in catalog
            .listed_projects()
            .filter(|project| {
                Some(project.id.as_str()) != own_project.as_deref()
            })
            .take(PLUGIN_CHATS_MAX_SCOPES.saturating_sub(1))
        {
            let label = if project.name.trim().is_empty() {
                display(project.id.as_str(), 120)
            } else {
                display(&project.name, 120)
            };
            scopes.push(json!({
                "id": project.id.0,
                "label": label,
                "selected": selected_scope == project.id.as_str(),
            }));
        }
    }

    let chats: Vec<Value> = if entry.is_none()
        && workspace_available
        && let Some(own_id) = own_project.as_deref()
    {
        workspace
            .synced
            .runs
            .iter()
            .filter(|run| {
                run.project.as_str() == own_id && !run.title.trim().is_empty()
            })
            .take(PLUGIN_CHATS_MAX_CHATS)
            .map(|run| {
                let live = run.status.is_live();
                let revision =
                    digest((run.id.0.as_ref(), own_id, &run.title, live));
                json!({
                    "run_id": run.id.0.as_ref(),
                    "revision": revision,
                    "title": display(&run.title, 160),
                    "live": live,
                })
            })
            .collect()
    } else {
        Vec::new()
    };

    let revision = digest((
        &entry,
        &selected_scope,
        &scopes,
        &chats,
        can_write_plugin,
        workspace_available,
        notice,
    ));

    Some(json!({
        "revision": revision,
        "entry": entry,
        "selected_scope": selected_scope,
        "scopes": scopes,
        "chats": chats,
        "can_write_plugin": can_write_plugin,
        "workspace_available": workspace_available,
        "notice": notice,
    }))
}

fn capture_plugin_directory(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
) -> Option<Value> {
    if !matches!(workspace.route(), Route::Plugins) {
        return None;
    }
    let catalog = &workspace.synced.catalog;
    let managed = catalog_plugin_data_raw(workspace, MANAGER);
    let builds = managed
        .and_then(|data| data.get("plugins")?.as_array())
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            Some((
                entry.get("name")?.as_str()?,
                (
                    entry.get("version").and_then(Value::as_str),
                    entry.get("approval_digest").and_then(Value::as_str),
                    entry.get("built_in").and_then(Value::as_bool),
                    entry.get("overrides_built_in").and_then(Value::as_bool),
                ),
            ))
        })
        .collect::<BTreeMap<_, _>>();

    let catalog_groups: BTreeMap<&str, Group> = catalog
        .built_in()
        .map(|plugin| (plugin.name.as_str(), plugin.group))
        .collect();

    let mut rows = directory_role_rows(workspace);
    let mut seen_packages = BTreeSet::new();
    let mut built_in_count = 0usize;
    let mut user_count = 0usize;
    let mut selected_assigned = false;

    let mut push_package =
        |plugin: &PluginEntry,
         group_label: Option<&str>,
         rows: &mut Vec<(String, Value)>| {
            let id = digest(("package", plugin.is_luau, &plugin.name));
            if !seen_packages.insert(id.clone()) {
                return;
            }
            let route = directory_plugin_route(plugin);
            let address =
                route.as_ref().map(heiko_ui_client::route::Route::from);
            let build = plugin
                .is_luau
                .then(|| builds.get(plugin.name.as_str()))
                .flatten();
            let revision = digest((
                &id,
                plugin.enabled,
                &plugin.status_note,
                &address,
                build,
            ));
            let selected = !selected_assigned;
            selected_assigned = true;
            if plugin.is_luau {
                user_count += 1;
            } else {
                built_in_count += 1;
            }
            rows.push((
            id.clone(),
            json!({
                "id": id,
                "item": {
                    "kind": "package",
                    "name": plugin.name.chars().take(128).collect::<String>(),
                    "description": plugin.summary.chars().take(150).collect::<String>(),
                    "status": plugin
                        .status_note
                        .as_ref()
                        .map(|note| note.chars().take(100).collect::<String>()),
                    "enabled": plugin.enabled,
                    "can_open": route.is_some(),
                    "can_toggle": plugin.is_luau,
                    "selected": selected,
                    "group": group_label,
                    "revision": revision,
                },
            }),
        ));
        };

    let rust_plugins: Vec<&PluginEntry> = state
        .plugins
        .iter()
        .filter(|plugin| !plugin.is_luau)
        .collect();
    let luau_plugins: Vec<&PluginEntry> = state
        .plugins
        .iter()
        .filter(|plugin| plugin.is_luau)
        .collect();
    let has_catalog_groups = rust_plugins
        .iter()
        .any(|plugin| catalog_groups.contains_key(plugin.name.as_str()));
    let show_groups = !rust_plugins.is_empty() && !luau_plugins.is_empty();

    if has_catalog_groups {
        for group in Group::ALL
            .into_iter()
            .filter(|group| *group != Group::Yours)
        {
            let members: Vec<&PluginEntry> = rust_plugins
                .iter()
                .copied()
                .filter(|plugin| {
                    catalog_groups.get(plugin.name.as_str()) == Some(&group)
                })
                .collect();
            if members.is_empty() {
                continue;
            }
            let label = group.label();
            rows.push(directory_heading_row(label));
            for plugin in members {
                push_package(plugin, Some(label), &mut rows);
            }
        }
        let ungrouped: Vec<&PluginEntry> = rust_plugins
            .iter()
            .copied()
            .filter(|plugin| !catalog_groups.contains_key(plugin.name.as_str()))
            .collect();
        if !ungrouped.is_empty() {
            rows.push(directory_heading_row("Built-in"));
            for plugin in ungrouped {
                push_package(plugin, Some("Built-in"), &mut rows);
            }
        }
    } else if !rust_plugins.is_empty() {
        if show_groups {
            rows.push(directory_heading_row("Built-in"));
        }
        for plugin in rust_plugins {
            push_package(plugin, Some("Built-in"), &mut rows);
        }
    }

    if !luau_plugins.is_empty() {
        if show_groups || has_catalog_groups {
            rows.push(directory_heading_row("Luau plugins"));
        }
        for plugin in luau_plugins {
            push_package(plugin, Some("Luau plugins"), &mut rows);
        }
    }

    if seen_packages.is_empty() {
        rows.push((
            "no-plugins".into(),
            json!({
                "id": "no-plugins",
                "item": { "kind": "message", "text": "No plugins" },
            }),
        ));
    }

    let mut dedup = BTreeSet::new();
    rows.retain(|(id, _)| dedup.insert(id.clone()));
    let row_ids: Vec<&String> = rows.iter().map(|(id, _)| id).collect();
    let revision = digest(&row_ids);
    let count = rows.len();
    let row_values: Vec<Value> = rows.into_iter().map(|(_, v)| v).collect();
    let can_write = managed.is_some()
        || catalog.plugins.iter().any(|plugin| plugin.name == MANAGER);

    Some(json!({
        "revision": revision,
        "count": count,
        "start": 0,
        "anchor_index": Value::Null,
        "rows": row_values,
        "can_write": can_write,
        "built_in_count": built_in_count,
        "user_count": user_count,
        "compact": state.is_compact(),
    }))
}

fn directory_plugin_route(plugin: &PluginEntry) -> Option<Route> {
    if plugin.is_luau {
        Some(Route::Plugin {
            plugin: MANAGER.to_owned(),
            page: MANAGER_PAGE.to_owned(),
            params: BTreeMap::from([(ENTRY.to_owned(), plugin.name.clone())]),
        })
    } else {
        registry()
            .get(&plugin.name)
            .and_then(|entry| entry.pages().first().map(|page| page.name))
            .map(|page| Route::Plugin {
                plugin: plugin.name.clone(),
                page: page.to_owned(),
                params: Default::default(),
            })
    }
}

fn directory_role_rows(workspace: &HeadlessWorkspace) -> Vec<(String, Value)> {
    let roles = plugin_roles(workspace);
    let title_policy = luau_title_policy(workspace).filter(|policy| {
        !policy.candidates.is_empty() || policy.preferred.is_some()
    });
    let mut rows = Vec::new();
    if !roles.is_empty() || title_policy.is_some() {
        rows.push(directory_heading_row("Roles"));
    }
    for role in roles {
        let id = digest(("role-slot", &role.slot));
        rows.push((
            id.clone(),
            json!({
                "id": id,
                "item": { "kind": "heading", "label": role.slot },
            }),
        ));
        for candidate in role.candidates {
            let cid = digest(("role", &role.slot, &candidate));
            rows.push((
                cid.clone(),
                json!({
                    "id": cid,
                    "item": {
                        "kind": "role_choice",
                        "slot": role.slot,
                        "candidate": candidate,
                        "preferred": role.preferred == candidate,
                    },
                }),
            ));
        }
    }
    if let Some(policy) = title_policy {
        rows.push(directory_heading_row("Luau title policy"));
        if policy.effective.is_none() {
            rows.push((
                "title-policy-unavailable".into(),
                json!({
                    "id": "title-policy-unavailable",
                    "item": {
                        "kind": "message",
                        "text": "Preferred title policy is unavailable.",
                    },
                }),
            ));
        }
        for package in policy.candidates {
            let pid = digest(("title-policy", &package));
            rows.push((
                pid.clone(),
                json!({
                    "id": pid,
                    "item": {
                        "kind": "title_choice",
                        "package": package,
                        "preferred": policy.effective.as_ref() == Some(&package),
                    },
                }),
            ));
        }
        if policy.preferred.is_some() {
            rows.push((
                "title-policy-reset".into(),
                json!({
                    "id": "title-policy-reset",
                    "item": { "kind": "title_reset" },
                }),
            ));
        }
    }
    rows
}

fn directory_heading_row(label: &str) -> (String, Value) {
    let id = digest(("heading", label));
    (
        id.clone(),
        json!({
            "id": id,
            "item": { "kind": "heading", "label": label },
        }),
    )
}

fn plugin_entry_id(entry: &Value) -> String {
    let field = |k| entry.get(k).and_then(Value::as_str).unwrap_or_default();
    digest((field("name"), field("version"), field("approval_digest")))
}

fn count_opt(n: usize) -> Option<String> {
    (n > 0).then(|| n.to_string())
}

fn address_id(namespace: &str, value: impl serde::Serialize) -> String {
    format!("{namespace}-{}", digest(value))
}

fn run_status_mark(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Running => "running",
        RunStatus::Waiting => "ask",
        RunStatus::Failed => "failed",
        RunStatus::Done => "landed",
        RunStatus::Stopped => "stopped",
    }
}

fn capture_phone_list(
    state: &RuneShellState,
    navigation: &NavigationSnapshot,
    project: Option<&str>,
) -> Option<Value> {
    let (kind, key) = match navigation.route {
        heiko_ui_client::route::Route::Runs => ("runs", "phone-runs"),
        heiko_ui_client::route::Route::More => ("more", "phone-more"),
        _ => return None,
    };
    let mut rows = Vec::new();
    let mut ids = HashSet::new();
    let mut identity: Vec<String> = Vec::new();
    if kind == "runs" {
        for run in &state.runs {
            if project != Some(run.project_id.as_str()) {
                continue;
            }
            let id = address_id("run", &run.id);
            if !ids.insert(id.clone()) {
                continue;
            }
            identity.push(id.clone());
            let selected = state.route == ShellRoute::Run(run.id.clone());
            rows.push(json!({
                "id": id,
                "label": display(&run.title, 120),
                "detail": Value::Null,
                "selected": selected,
                "kind": {
                    "kind": "run",
                    "status": run_status_mark(run.status),
                    "child": false,
                    "collapsed": Value::Null,
                },
            }));
        }
    } else {
        let route = state.with_workspace(|ws| ws.route().clone());
        for (id, label, target) in [
            ("nav-active", "Active work", Route::Active),
            ("nav-workspace", "Workspace", Route::Workspace),
            ("nav-repositories", "Repositories", Route::Repositories),
            ("nav-plugins", "Plugins", Route::Plugins),
            ("nav-history", "History", Route::History),
            ("nav-models", "Models and accounts", Route::Models),
        ] {
            if !ids.insert(id.to_owned()) {
                continue;
            }
            identity.push(id.to_owned());
            rows.push(json!({
                "id": id,
                "label": label,
                "detail": Value::Null,
                "selected": route == target,
                "kind": { "kind": "link" },
            }));
        }
        if let Some(proj) = project {
            for (plugin, entry) in contributions_by(
                state,
                points::SIDEBAR_PROJECT,
                &AtProject {
                    project: proj.into(),
                },
            ) {
                let target = link_to_route(state, plugin, entry.to);
                let id = address_id(
                    "nav-plugin",
                    (plugin, heiko_ui_client::route::Route::from(&target)),
                );
                if !ids.insert(id.clone()) {
                    continue;
                }
                identity.push(id.clone());
                rows.push(json!({
                    "id": id,
                    "label": display(&entry.label, 80),
                    "detail": entry.detail,
                    "selected": route == target,
                    "kind": { "kind": "link" },
                }));
            }
        }
        for (plugin, entry) in
            contributions_by(state, points::EVERYWHERE, &AtApp)
        {
            let target = link_to_route(state, plugin, entry.to);
            let id = address_id(
                "nav-plugin",
                (plugin, heiko_ui_client::route::Route::from(&target)),
            );
            if !ids.insert(id.clone()) {
                continue;
            }
            identity.push(id.clone());
            rows.push(json!({
                "id": id,
                "label": display(&entry.label, 80),
                "detail": entry.detail,
                "selected": route == target,
                "kind": { "kind": "link" },
            }));
        }
    }
    let count = rows.len();
    let revision = digest((key, project, &identity));
    Some(json!({
        "kind": kind,
        "page": {
            "revision": revision,
            "count": count,
            "start": 0,
            "anchor_index": Value::Null,
            "rows": rows,
            "footer_rows": [],
        },
    }))
}
