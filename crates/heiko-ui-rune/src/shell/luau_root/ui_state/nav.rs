//! Direct-bridge `window.state` capture for Nav, Lists & Discovery screens:
//! `active_work`, `history`, `sidebar`, `phone_drawer`, `phone_navigation`,
//! `inbox_list`, `inbox_preview`, `plugin_chats`, and `plugin_directory`.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    ENTRY,
    Group,
    ProjectId,
    SCOPE,
    points::{self, AtApp, AtProject, InboxItem as PluginItem},
};
use heiko_ui_state::{
    attention::Attention,
    client_navigation::NavigationSnapshot,
    plugins::registry,
    project_workspace::WorkspaceSidebarIndicator,
    route::{Route, Tab as WorkspaceTab},
    view::{Origin, RunView},
    workspace::headless::{HeadlessWorkspace, run_attention},
};
use serde_json::{Map, Value, json};

use crate::{
    RuneShellState,
    format::{
        format_tokens,
        project_run_status,
        run_state,
        status_display_label,
    },
    plugins::{
        CatalogPlugin,
        catalog_plugins,
        contributions_by,
        link_to_route,
        luau_title_policy,
        plugin_roles,
    },
    shell::luau_root::{
        canonical_digest as digest,
        display_capped as display,
        phone_layout,
        plugin_helpers::catalog_plugin_data_raw,
    },
    state::{
        ResolvedInboxItem,
        RunStatus,
        ShellRoute,
        WaitingInboxRun,
        inbox_plugin_resolution_id,
    },
};

const ACTIVE_WORK_MAX_ROWS: usize = 64;
const PLUGIN_CHATS_MAX_SCOPES: usize = 32;
const PLUGIN_CHATS_MAX_CHATS: usize = 32;
pub(in crate::shell::luau_root) const MANAGER: &str = "heiko-luau-plugins";
pub(in crate::shell::luau_root) const MANAGER_PAGE: &str = "luau-plugins";
const PACKAGE_ID_PARAM: &str = "package_id";
const SIDEBAR_KEY: &str = "desktop-sidebar";
const PHONE_DRAWER_KEY: &str = "phone-sidebar";

pub(in crate::shell::luau_root) type PluginBuildMeta<'a> =
    (Option<&'a str>, Option<bool>, Option<bool>);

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
    let mut put = |k: &str, v: Option<Value>| {
        if let Some(v) = v {
            map.insert(k.into(), strip_nulls(v));
        }
    };
    put("active_work", active_work);
    put("history", history);
    let sidebar = capture_sidebar(state, project, compact);
    if compact {
        put("phone_drawer", Some(sidebar));
        put("phone_navigation", Some(capture_phone_navigation(state)));
    } else {
        put("sidebar", Some(sidebar));
    }
    put("phone_list", capture_phone_list(state, navigation, project));
    put("inbox_list", capture_inbox_list(state, compact));
    put("inbox_preview", capture_inbox_preview(state, compact));
    put("plugin_chats", plugin_chats);
    put("plugin_directory", plugin_directory);
}

pub(super) fn strip_nulls(value: Value) -> Value {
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
    if history.get("project").and_then(Value::as_str) != selected_project {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveLane {
    NeedsYou,
    Working,
    Idle,
}

impl ActiveLane {
    const ALL: [Self; 3] = [Self::NeedsYou, Self::Working, Self::Idle];

    fn meta(self) -> (&'static str, &'static str) {
        match self {
            Self::NeedsYou => ("needs_you", "Needs you"),
            Self::Working => ("working", "Working"),
            Self::Idle => ("idle", "Idle"),
        }
    }

    fn of(run: &RunView, unread: usize) -> Self {
        let attention = run_attention(run);
        if attention.needs_you()
            || unread > 0
            || matches!(attention, Attention::Failed | Attention::Interrupted)
        {
            Self::NeedsYou
        } else if run.status.is_live() {
            Self::Working
        } else {
            Self::Idle
        }
    }
}

pub(in crate::shell::luau_root) struct ActiveRunRow {
    pub(in crate::shell::luau_root) run: RunId,
    pub(in crate::shell::luau_root) project: ProjectId,
    project_name: String,
    title: String,
    issue: Option<String>,
    lane: ActiveLane,
    unread: usize,
    pub(in crate::shell::luau_root) live: bool,
}

pub(in crate::shell::luau_root) fn active_work_runs(
    workspace: &HeadlessWorkspace,
) -> Vec<ActiveRunRow> {
    let synced = &workspace.synced;
    let catalog = &synced.catalog;
    let order: Vec<&ProjectId> =
        catalog.listed_projects().map(|p| &p.id).collect();
    let mut rows: Vec<(usize, usize, ActiveRunRow)> = synced
        .runs
        .iter()
        .enumerate()
        .filter(|(_, run)| {
            !synced.closed.contains(&run.id)
                && run.ending.is_none()
                && !matches!(run.origin, Origin::SubAgent { .. })
        })
        .filter_map(|(at, run)| {
            let project = workspace.project_of(run);
            let place = order.iter().position(|id| **id == project)?;
            let unread = workspace.unread(run);
            Some((
                place,
                at,
                ActiveRunRow {
                    run: run.id.clone(),
                    project_name: catalog.project_name(&project).to_owned(),
                    project,
                    title: run.title.clone(),
                    issue: run.issue.clone(),
                    lane: ActiveLane::of(run, unread),
                    unread,
                    live: run.status.is_live(),
                },
            ))
        })
        .collect();
    rows.sort_by_key(|(place, at, row)| {
        (
            ActiveLane::ALL.iter().position(|l| *l == row.lane),
            *place,
            *at,
        )
    });
    rows.into_iter().map(|(_, _, row)| row).collect()
}

fn capture_active_work(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
) -> Option<Value> {
    if !matches!(workspace.route(), Route::Active) {
        return None;
    }
    let work = active_work_runs(workspace);
    let mut lanes = Vec::new();
    let mut remaining = ACTIVE_WORK_MAX_ROWS;
    for lane in ActiveLane::ALL {
        if remaining == 0 {
            break;
        }
        let (key, title) = lane.meta();
        let lane_rows: Vec<&ActiveRunRow> =
            work.iter().filter(|row| row.lane == lane).collect();
        if lane_rows.is_empty() {
            continue;
        }
        let count = lane_rows.len();
        let rows: Vec<Value> = lane_rows
            .into_iter()
            .take(remaining)
            .map(|item| {
                use heiko_ui_kit_rune::assets::State as S;
                let cancelling = item.live
                    && state.cancelling_runs.contains(item.run.0.as_ref());
                let tone = match workspace
                    .synced
                    .runs
                    .iter()
                    .find(|run| run.id == item.run)
                    .map_or(S::Idle, |run| run_state(workspace, run))
                {
                    S::Working => "info",
                    S::Asks | S::Flagged | S::Held | S::Limit | S::Cap => {
                        "warn"
                    }
                    S::Failing => "bad",
                    S::ReadyToLand | S::Met | S::Goal => "good",
                    S::Idle => "neutral",
                };
                let project = display(&item.project_name, 120);
                let context = match &item.issue {
                    Some(issue) if !issue.is_empty() => {
                        format!("{project} · {}", display(issue, 80))
                    }
                    _ => project,
                };
                json!({
                    "run": item.run.0.as_ref(),
                    "revision": digest((
                        item.run.0.as_ref(),
                        item.project.0.as_str(),
                        key,
                        item.live,
                        cancelling,
                    )),
                    "project": item.project.0,
                    "title": display(&item.title, 200),
                    "context": context,
                    "tone": tone,
                    "unread_label": (item.unread > 0).then(|| {
                        heiko_ui_data::format::counted(item.unread, "new reply")
                    }),
                    "live": item.live,
                    "cancelling": cancelling,
                })
            })
            .collect();
        remaining = remaining.saturating_sub(rows.len());
        lanes.push(json!({
            "key": key,
            "title": title,
            "count": count,
            "accent": lane == ActiveLane::NeedsYou,
            "rows": rows,
        }));
    }
    Some(json!({
        "revision": digest(&lanes),
        "title": "Active work",
        "empty_message": "No run is open in any project.",
        "lanes": lanes,
    }))
}

fn capture_history(
    _state: &RuneShellState,
    workspace: &HeadlessWorkspace,
) -> Option<Value> {
    if workspace.route() != &Route::History {
        return None;
    }
    let catalog = &workspace.synced.catalog;
    let active = workspace.active_project_id();
    let active_str = active.as_ref().map(|id| id.as_str());
    let scoped: Vec<(&RunView, String)> = workspace
        .synced
        .runs
        .iter()
        .filter_map(|run| {
            let project_id = workspace.project_of(run).0;
            active_str
                .is_none_or(|p| project_id == p)
                .then_some((run, project_id))
        })
        .collect();
    let identity: Vec<(&str, &str)> = scoped
        .iter()
        .map(|(run, project_id)| (run.id.0.as_ref(), project_id.as_str()))
        .collect();
    let rows: Vec<Value> = scoped
        .iter()
        .map(|(run, project_id)| {
            let attention = run_attention(run);
            let status = status_display_label(project_run_status(
                &run.status,
                &attention,
            ))
            .to_owned();
            let (repository, branch) = run
                .repos
                .first()
                .and_then(|id| catalog.repo_by_id(id))
                .map(|repo| {
                    (
                        repo.name.as_str(),
                        repo.trunk.as_deref().unwrap_or("main"),
                    )
                })
                .unwrap_or_else(|| {
                    let repo_name = if project_id.is_empty() {
                        "workspace"
                    } else {
                        project_id.as_str()
                    };
                    (repo_name, "main")
                });
            let tokens_used = run.context.used.max(run.usage.tokens);
            let subtitle = format!("{repository} · {branch} · {}", run.model);
            let meta = format!("{} · {status}", format_tokens(tokens_used));
            json!({
                "id": run.id.0.as_ref(),
                "project": display(project_id, 120),
                "title": display(&run.title, 120),
                "subtitle": display(&subtitle, 160),
                "meta": display(&meta, 80),
                "status": status,
                "selected": false,
            })
        })
        .collect();
    Some(json!({
        "revision": digest((active_str, identity)),
        "project": active.map(|id| id.0),
        "count": scoped.len(),
        "start": 0,
        "anchor_index": Value::Null,
        "selected_run": Value::Null,
        "rows": rows,
    }))
}

pub(in crate::shell::luau_root) fn project_run_tree<'a>(
    workspace: &'a HeadlessWorkspace,
    project: &str,
) -> (Vec<&'a RunView>, BTreeMap<&'a str, Vec<&'a RunView>>) {
    let scoped: Vec<&RunView> = workspace
        .synced
        .runs
        .iter()
        .filter(|r| workspace.project_of(r).0 == project)
        .collect();
    let present: HashSet<&str> =
        scoped.iter().map(|r| r.id.0.as_ref()).collect();
    let mut children: BTreeMap<&str, Vec<&RunView>> = BTreeMap::new();
    let mut roots = Vec::new();
    for run in scoped {
        if let Some(parent) = run.origin.parent().map(|p| p.0.as_ref())
            && parent != run.id.0.as_ref()
            && present.contains(parent)
        {
            children.entry(parent).or_default().push(run);
        } else {
            roots.push(run);
        }
    }
    (roots, children)
}

fn nav_link_row(
    id: &str,
    label: &str,
    detail: Option<String>,
    selected: bool,
) -> Value {
    json!({
        "id": id,
        "label": label,
        "detail": detail,
        "selected": selected,
        "kind": { "kind": "link" },
    })
}

fn nav_run_row(
    id: &str,
    label: &str,
    selected: bool,
    status: &str,
    child: bool,
    collapsed: Option<bool>,
) -> Value {
    json!({
        "id": id,
        "label": label,
        "detail": Value::Null,
        "selected": selected,
        "kind": {
            "kind": "run",
            "status": status,
            "child": child,
            "collapsed": collapsed,
        },
    })
}

#[derive(Default)]
struct SidebarBuilder {
    rows: Vec<Value>,
    footer_rows: Vec<Value>,
    ids: HashSet<String>,
    identity: Vec<(String, Option<String>)>,
}

impl SidebarBuilder {
    fn push(&mut self, footer: bool, id: String, row: Value) {
        if self.ids.insert(id.clone()) {
            self.identity.push((id, None));
            if footer {
                self.footer_rows.push(row);
            } else {
                self.rows.push(row);
            }
        }
    }

    fn heading(&mut self, id: &str, label: &str) {
        self.push(
            false,
            id.to_owned(),
            json!({
                "id": id,
                "label": label,
                "detail": Value::Null,
                "selected": false,
                "kind": { "kind": "heading" },
            }),
        );
    }

    fn link(
        &mut self,
        footer: bool,
        id: &str,
        label: &str,
        detail: Option<String>,
        selected: bool,
    ) {
        self.push(
            footer,
            id.to_owned(),
            nav_link_row(id, label, detail, selected),
        );
    }

    fn plugin_links(
        &mut self,
        state: &RuneShellState,
        footer: bool,
        prefix: &str,
        skip_label: &str,
        route: &Route,
        entries: Vec<(&'static str, heiko_ui_plugin::view::NavEntry)>,
    ) {
        for (plugin, entry) in entries {
            if !entry.label.eq_ignore_ascii_case(skip_label) {
                let target = link_to_route(state, plugin, entry.to);
                let id = address_id(
                    prefix,
                    (plugin, heiko_ui_client::route::Route::from(&target)),
                );
                self.link(
                    footer,
                    &id,
                    &entry.label,
                    entry.detail,
                    *route == target,
                );
            }
        }
    }
}

fn capture_sidebar(
    state: &RuneShellState,
    project: Option<&str>,
    compact: bool,
) -> Value {
    let mut sb = SidebarBuilder::default();
    let (route, work, repo_count) = state.with_workspace(|ws| {
        if compact {
            let mut projects = ws.synced.catalog.listed_projects().peekable();
            if projects.peek().is_some() {
                sb.heading("heading-projects", "Projects");
                for entry in projects {
                    sb.link(
                        false,
                        &address_id("nav-project", &entry.id.0),
                        &entry.name,
                        None,
                        project == Some(entry.id.as_str()),
                    );
                }
            }
        }
        let work = active_work_runs(ws);
        let needs_you = work
            .iter()
            .filter(|row| row.lane == ActiveLane::NeedsYou)
            .count();
        (
            ws.route().clone(),
            if needs_you > 0 { needs_you } else { work.len() },
            ws.synced.catalog.listed().count(),
        )
    });
    for (id, label, detail, selected) in [
        (
            "nav-new-run",
            "New run",
            Some("Ctrl+N".into()),
            state.route == ShellRoute::NewRun,
        ),
        (
            "btn-search",
            "Search",
            Some("Ctrl+K".into()),
            state.overlay.is_search(),
        ),
        (
            "nav-inbox",
            "Inbox",
            count_opt(state.attention_count()),
            state.route == ShellRoute::Inbox,
        ),
        (
            "nav-active",
            "Active work",
            count_opt(work),
            state.route == ShellRoute::Active,
        ),
    ] {
        sb.link(false, id, label, detail, selected);
    }
    sb.heading("heading-runs", "Runs");

    if let Some(project) = project {
        state.with_workspace(|ws| {
            let (roots, children) = project_run_tree(ws, project);
            let push_run = |sb: &mut SidebarBuilder,
                            run: &RunView,
                            child: bool,
                            collapsed: Option<bool>| {
                let run_id = run.id.0.as_ref();
                let id = address_id("nav-run", run_id);
                let status =
                    project_run_status(&run.status, &run_attention(run));
                let row = nav_run_row(
                    &id,
                    &run.title,
                    matches!(&state.route, ShellRoute::Run(active) if active == run_id),
                    status.label(),
                    child,
                    collapsed,
                );
                sb.push(false, id, row);
            };
            for run in roots {
                let run_id = run.id.0.as_ref();
                let grouped = children.get(run_id);
                let collapsed = grouped
                    .map(|_| state.collapsed_run_trees.contains(run_id));
                push_run(&mut sb, run, false, collapsed);
                if let Some(group) = grouped.filter(|_| collapsed == Some(false))
                {
                    for child in group {
                        push_run(&mut sb, child, true, None);
                    }
                }
            }
        });
        sb.heading("heading-project", "Project");
        let workspace_status =
            state.active_workspace_sidebar_indicator().map(|v| {
                match v {
                    WorkspaceSidebarIndicator::Conflict => "Conflict",
                    WorkspaceSidebarIndicator::Dirty => "Modified",
                }
                .to_owned()
            });
        sb.link(
            false,
            "nav-workspace",
            "Workspace",
            workspace_status,
            state.route == ShellRoute::Workspace,
        );
        sb.link(
            false,
            "nav-repositories",
            "Repositories",
            count_opt(repo_count),
            state.route == ShellRoute::Repositories,
        );
        sb.link(
            false,
            "nav-issues",
            "Issues",
            None,
            matches!(route, Route::Issues { .. } | Route::Issue { .. }),
        );
        sb.plugin_links(
            state,
            false,
            "nav-plugin",
            "Issues",
            &route,
            contributions_by(
                state,
                points::SIDEBAR_PROJECT,
                &AtProject {
                    project: project.into(),
                },
            ),
        );
    }

    let phones_selected = if !compact
        && registry().get("heiko-phones").is_some()
    {
        matches!(&route, Route::Plugin { plugin, .. } if plugin == "heiko-phones")
    } else {
        state.route == ShellRoute::Pairing
    };
    for (id, label, selected) in [
        ("nav-plugins", "Plugins", state.route == ShellRoute::Plugins),
        ("nav-history", "History", state.route == ShellRoute::History),
        ("nav-pairing", "Phones", phones_selected),
        (
            "nav-models",
            "Models and accounts",
            state.route == ShellRoute::Models,
        ),
    ] {
        sb.link(true, id, label, None, selected);
    }
    sb.plugin_links(
        state,
        true,
        "nav-app",
        "Phones",
        &route,
        contributions_by(state, points::EVERYWHERE, &AtApp),
    );

    let source = if compact {
        PHONE_DRAWER_KEY
    } else {
        SIDEBAR_KEY
    };
    let count = sb.rows.len();
    json!({
        "revision": digest((source, project, sb.identity)),
        "count": count,
        "start": 0,
        "anchor_index": Value::Null,
        "rows": sb.rows,
        "footer_rows": sb.footer_rows,
    })
}

fn capture_phone_navigation(state: &RuneShellState) -> Value {
    let (tab, back, project_name, unsent, active, route) = state
        .with_workspace(|ws| {
            let active = ws.active_project_id();
            let name = active.as_ref().and_then(|project| {
                ws.synced
                    .catalog
                    .projects
                    .iter()
                    .find(|e| e.id == *project)
                    .map(|e| e.name.clone())
            });
            (
                ws.route().tab(),
                ws.can_go_back(),
                name,
                ws.pairing.unsent.len(),
                active,
                heiko_ui_client::route::Route::from(ws.route()),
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
    json!({
        "revision": digest((
            route, active, run, &title, tab_str, &project_name, back,
            attention, unsent, details, cancellation,
        )),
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
    let plugins = state.plugin_inbox_items();
    let (mut seen, mut ambiguous) = (BTreeSet::new(), BTreeSet::new());
    for (owner, entry) in &plugins {
        if !seen.insert((*owner, entry.id.as_str())) {
            ambiguous.insert((*owner, entry.id.as_str()));
        }
    }
    let resolved = state.done_inbox_entries_with(&plugins);
    let wait = state.waiting_inbox_runs();
    let visible_plugins = plugins
        .iter()
        .filter(|(owner, entry)| {
            *owner != "heiko-direnv"
                && !ambiguous.contains(&(*owner, entry.id.as_str()))
        })
        .count();

    let selected = if compact && item.is_none() {
        None
    } else if done {
        match item.as_ref() {
            Some(id) => resolved.iter().find(|e| &e.id == id),
            None => resolved.first(),
        }
        .map(|e| e.id.as_str())
    } else {
        match item.as_ref() {
            Some(id) => wait.iter().find(|e| &e.id == id || &e.run_id == id),
            None => wait.first(),
        }
        .map(|e| e.id.as_str())
    };
    let controls_revision = digest((&project, done, compact));
    let run_ids: Vec<String> = if done {
        resolved
            .iter()
            .map(|e| digest((&project, done, &e.id, &e.run_id)))
            .collect()
    } else {
        wait.iter()
            .map(|e| digest((&project, done, &e.id, &e.run_id)))
            .collect()
    };
    let rows: Vec<Value> = run_ids
        .iter()
        .enumerate()
        .map(|(index, key)| {
            let (item_id, run, title, caption, mark, timestamp) = if done {
                let entry = &resolved[index];
                let caption = if entry.resolution.is_empty() {
                    &entry.summary
                } else {
                    &entry.resolution
                };
                let timestamp = entry.run_id.as_deref().and_then(|id| {
                    run_meta.get(id).and_then(|(t, _)| t.clone())
                });
                (
                    &entry.id,
                    entry.run_id.as_ref(),
                    &entry.title,
                    caption,
                    "done",
                    timestamp,
                )
            } else {
                let entry = &wait[index];
                let meta = run_meta.get(entry.run_id.as_str());
                let mark = meta
                    .and_then(|(_, m)| *m)
                    .unwrap_or_else(|| run_status_mark(entry.status));
                (
                    &entry.id,
                    Some(&entry.run_id),
                    &entry.title,
                    &entry.summary,
                    mark,
                    meta.and_then(|(t, _)| t.clone()),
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

    Some(json!({
        "revision": digest((&controls_revision, &run_ids)),
        "controls_revision": controls_revision,
        "waiting": wait.len() + visible_plugins,
        "done": resolved.len(),
        "showing_done": done,
        "loaded": loaded,
        "preview": selected.is_some(),
        "has_plugin_rows": !done && visible_plugins > 0,
        "count": run_ids.len(),
        "start": 0,
        "anchor_index": Value::Null,
        "rows": rows,
    }))
}

pub(in crate::shell::luau_root) enum InboxPreviewTarget {
    Waiting(WaitingInboxRun),
    Done(ResolvedInboxItem),
    Plugin {
        owner: &'static str,
        item: Box<PluginItem>,
    },
}

impl InboxPreviewTarget {
    pub(in crate::shell::luau_root) fn run_id(&self) -> Option<&str> {
        match self {
            Self::Waiting(item) => Some(item.run_id.as_str()),
            Self::Done(item) => item.run_id.as_deref(),
            Self::Plugin { item, .. } => {
                item.run.as_ref().map(|id| id.0.as_ref())
            }
        }
    }
}

pub(in crate::shell::luau_root) fn resolve_inbox_preview(
    state: &RuneShellState,
    compact: bool,
) -> Option<(bool, Option<String>, Option<String>, InboxPreviewTarget)> {
    let (route, project) = state.with_workspace(|ws| {
        (ws.route().clone(), ws.active_project_id().map(|id| id.0))
    });
    let Route::Inbox { done, item } = route else {
        return None;
    };
    if compact && item.is_none() {
        return None;
    }
    let target = if done {
        InboxPreviewTarget::Done(state.done_preview_item()?)
    } else if let Some(selected) =
        item.as_ref().filter(|id| id.starts_with("inbox-plugin/"))
    {
        let (owner, plugin_item) = state
            .plugin_inbox_items()
            .into_iter()
            .find(|(o, i)| inbox_plugin_resolution_id(o, &i.id) == *selected)?;
        InboxPreviewTarget::Plugin {
            owner,
            item: Box::new(plugin_item),
        }
    } else {
        InboxPreviewTarget::Waiting(state.inbox_preview_run_entry()?)
    };
    Some((done, item, project, target))
}

pub(in crate::shell::luau_root) fn inbox_preview_run_state(
    state: &RuneShellState,
    target: &InboxPreviewTarget,
) -> (Option<String>, bool) {
    let run = target.run_id();
    state.with_workspace(|ws| {
        let target_run = run.and_then(|id| {
            ws.synced.runs.iter().find(|entry| {
                entry.id.0.as_ref() == id && ws.run_in_active_project(entry)
            })
        });
        let reply = matches!(target, InboxPreviewTarget::Waiting(_))
            && target_run.is_some_and(|r| {
                r.ending.is_none()
                    && ws.composer_target_run().as_ref() == Some(&r.id)
            });
        (target_run.map(|r| r.id.0.to_string()), reply)
    })
}

fn capture_inbox_preview(
    state: &RuneShellState,
    compact: bool,
) -> Option<Value> {
    let (done, item, project, target) = resolve_inbox_preview(state, compact)?;
    let (id, title, caption) = match &target {
        InboxPreviewTarget::Waiting(i) => (&i.id, &i.title, ""),
        InboxPreviewTarget::Done(i) => (&i.id, &i.title, ""),
        InboxPreviewTarget::Plugin { item, .. } => {
            (&item.id, &item.title, item.prompt.as_str())
        }
    };
    let run = target.run_id();
    let (open_run, reply) = inbox_preview_run_state(state, &target);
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
    let can_send = reply
        && (!state.composer_text().trim().is_empty()
            || !state.composer_images.is_empty());
    Some(json!({
        "revision": digest((done, item.as_deref(), &project, id, run, &answers, compact)),
        "title": display(title, 156),
        "caption": display(caption, 190),
        "can_open_run": open_run.is_some(),
        "has_reply": reply,
        "can_send": can_send,
        "answers": answers,
    }))
}

pub(in crate::shell::luau_root) struct PluginChatsLive {
    pub(in crate::shell::luau_root) own_project: Option<String>,
    pub(in crate::shell::luau_root) route_params: BTreeMap<String, String>,
    pub(in crate::shell::luau_root) raw_entry: Option<String>,
    pub(in crate::shell::luau_root) can_write_plugin: bool,
    pub(in crate::shell::luau_root) workspace_available: bool,
    pub(in crate::shell::luau_root) scopes: Vec<(String, String)>,
    pub(in crate::shell::luau_root) chats: Vec<(String, String, bool)>,
}

pub(in crate::shell::luau_root) fn resolve_plugin_chats(
    workspace: &HeadlessWorkspace,
) -> Option<PluginChatsLive> {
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
        .and_then(|d| d.get("plugins"))
        .and_then(Value::as_array);
    let requested_entry = params
        .get(ENTRY)
        .map(|e| e.trim())
        .filter(|e| !e.is_empty());
    let requested_id = params.get(PACKAGE_ID_PARAM).map(String::as_str);

    if let Some(entry_name) = requested_entry
        && let Some(entries) = raw_entries
        && let Some(found) = entries.iter().find(|e| {
            e.get("name").and_then(Value::as_str) == Some(entry_name)
                && requested_id.is_none_or(|w| plugin_entry_id(e) == w)
        })
        && found
            .get("app")
            .and_then(|app| app.get("page"))
            .is_some_and(|p| !p.is_null())
    {
        return None;
    }

    let own_project = managed
        .and_then(|d| d.get("own_project"))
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
            .find(|p| p.id.as_str() == own_id)
            .is_some_and(|p| !p.hidden);
        let has_repo =
            catalog.repos.iter().any(|r| r.project.as_str() == own_id);
        let repo_ok = !has_repo
            || catalog
                .repos
                .iter()
                .any(|r| r.project.as_str() == own_id && !r.hidden);
        project_ok && repo_ok
    });

    let raw_entry = requested_entry.map(str::to_owned);
    let mut scopes = Vec::new();
    if raw_entry.is_some() {
        scopes.push((String::new(), "Everywhere".to_owned()));
        for p in catalog
            .listed_projects()
            .filter(|p| Some(p.id.as_str()) != own_project.as_deref())
            .take(PLUGIN_CHATS_MAX_SCOPES.saturating_sub(1))
        {
            let label = if p.name.trim().is_empty() {
                display(p.id.as_str(), 120)
            } else {
                display(&p.name, 120)
            };
            scopes.push((p.id.0.clone(), label));
        }
    }
    let chats = if raw_entry.is_none()
        && workspace_available
        && let Some(own_id) = own_project.as_deref()
    {
        workspace
            .synced
            .runs
            .iter()
            .filter(|r| {
                r.project.as_str() == own_id && !r.title.trim().is_empty()
            })
            .take(PLUGIN_CHATS_MAX_CHATS)
            .map(|r| (r.id.0.to_string(), r.title.clone(), r.status.is_live()))
            .collect()
    } else {
        Vec::new()
    };

    Some(PluginChatsLive {
        own_project,
        route_params: params.clone(),
        raw_entry,
        can_write_plugin,
        workspace_available,
        scopes,
        chats,
    })
}

fn capture_plugin_chats(workspace: &HeadlessWorkspace) -> Option<Value> {
    let live = resolve_plugin_chats(workspace)?;
    let notice = if !live.can_write_plugin {
        Some("Plugin writing is unavailable.")
    } else if !live.workspace_available {
        Some("The plugins repository is not listed yet.")
    } else {
        None
    };
    let entry = live.raw_entry.as_deref().map(|name| display(name, 128));
    let selected_scope = if entry.is_some() {
        live.route_params
            .get(SCOPE)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default()
    } else {
        String::new()
    };
    let scopes: Vec<Value> = live
        .scopes
        .iter()
        .map(|(id, label)| {
            json!({
                "id": id,
                "label": label,
                "selected": selected_scope == *id,
            })
        })
        .collect();
    let own_id = live.own_project.as_deref().unwrap_or_default();
    let chats: Vec<Value> = live
        .chats
        .iter()
        .map(|(run_id, title, is_live)| {
            json!({
                "run_id": run_id,
                "revision": digest((run_id.as_str(), own_id, title, *is_live)),
                "title": display(title, 160),
                "live": *is_live,
            })
        })
        .collect();
    Some(json!({
        "revision": digest((
            &entry, &selected_scope, &scopes, &chats,
            live.can_write_plugin, live.workspace_available, notice,
        )),
        "entry": entry,
        "selected_scope": selected_scope,
        "scopes": scopes,
        "chats": chats,
        "can_write_plugin": live.can_write_plugin,
        "workspace_available": live.workspace_available,
        "notice": notice,
    }))
}

pub(in crate::shell::luau_root) fn managed_plugin_builds(
    managed: Option<&Value>,
) -> BTreeMap<&str, PluginBuildMeta<'_>> {
    managed
        .and_then(|data| data.get("plugins")?.as_array())
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            Some((
                entry.get("name")?.as_str()?,
                (
                    entry.get("version").and_then(Value::as_str),
                    entry.get("built_in").and_then(Value::as_bool),
                    entry.get("overrides_built_in").and_then(Value::as_bool),
                ),
            ))
        })
        .collect()
}

pub(in crate::shell::luau_root) fn directory_package_revision(
    id: &str,
    plugin: &CatalogPlugin,
    route: Option<&Route>,
    builds: &BTreeMap<&str, PluginBuildMeta<'_>>,
) -> String {
    let address = route.map(heiko_ui_client::route::Route::from);
    let build = plugin
        .is_luau
        .then(|| builds.get(plugin.name.as_str()))
        .flatten();
    digest((id, plugin.enabled, &plugin.status_note, &address, build))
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
    let builds = managed_plugin_builds(managed);
    let catalog_groups: BTreeMap<&str, Group> = catalog
        .built_in()
        .map(|p| (p.name.as_str(), p.group))
        .collect();

    let mut rows = directory_role_rows(workspace);
    let mut seen_packages = BTreeSet::new();
    let (mut built_in_count, mut user_count) = (0usize, 0usize);
    let mut selected_assigned = false;

    let mut push_package =
        |plugin: &CatalogPlugin,
         group_label: Option<&str>,
         rows: &mut Vec<(String, Value)>| {
            let id = digest(("package", plugin.is_luau, &plugin.name));
            if !seen_packages.insert(id.clone()) {
                return;
            }
            let route = directory_plugin_route(plugin);
            let revision = directory_package_revision(
                &id,
                plugin,
                route.as_ref(),
                &builds,
            );
            let selected = !std::mem::replace(&mut selected_assigned, true);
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
                        .map(|n| n.chars().take(100).collect::<String>()),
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

    let all_plugins = catalog_plugins(catalog);
    let (luau_plugins, rust_plugins): (Vec<_>, Vec<_>) =
        all_plugins.iter().partition(|p| p.is_luau);
    let has_catalog_groups = rust_plugins
        .iter()
        .any(|p| catalog_groups.contains_key(p.name.as_str()));
    let show_groups = !rust_plugins.is_empty() && !luau_plugins.is_empty();

    let mut push_group =
        |label: &str, heading: bool, members: &[&CatalogPlugin]| {
            if members.is_empty() {
                return;
            }
            if heading {
                rows.push(directory_heading_row(label));
            }
            for plugin in members {
                push_package(plugin, Some(label), &mut rows);
            }
        };

    if has_catalog_groups {
        for group in Group::ALL.into_iter().filter(|g| *g != Group::Yours) {
            let members: Vec<_> = rust_plugins
                .iter()
                .copied()
                .filter(|p| catalog_groups.get(p.name.as_str()) == Some(&group))
                .collect();
            push_group(group.label(), true, &members);
        }
        let ungrouped: Vec<_> = rust_plugins
            .iter()
            .copied()
            .filter(|p| !catalog_groups.contains_key(p.name.as_str()))
            .collect();
        push_group("Built-in", true, &ungrouped);
    } else {
        push_group("Built-in", show_groups, &rust_plugins);
    }
    push_group(
        "Luau plugins",
        show_groups || has_catalog_groups,
        &luau_plugins,
    );
    if seen_packages.is_empty() {
        rows.push((
            "no-plugins".into(),
            json!({ "id": "no-plugins", "item": { "kind": "message", "text": "No plugins" } }),
        ));
    }

    let mut dedup = BTreeSet::new();
    rows.retain(|(id, _)| dedup.insert(id.clone()));
    let row_ids: Vec<&String> = rows.iter().map(|(id, _)| id).collect();
    let revision = digest(&row_ids);
    let count = rows.len();
    let row_values: Vec<Value> = rows.into_iter().map(|(_, v)| v).collect();
    let can_write =
        managed.is_some() || catalog.plugins.iter().any(|p| p.name == MANAGER);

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

pub(in crate::shell::luau_root) fn directory_plugin_route(
    plugin: &CatalogPlugin,
) -> Option<Route> {
    if plugin.is_luau {
        Some(Route::Plugin {
            plugin: MANAGER.to_owned(),
            page: MANAGER_PAGE.to_owned(),
            params: BTreeMap::from([(ENTRY.to_owned(), plugin.name.clone())]),
        })
    } else {
        registry()
            .get(&plugin.name)
            .and_then(|e| e.pages().first().map(|p| p.name))
            .map(|page| Route::Plugin {
                plugin: plugin.name.clone(),
                page: page.to_owned(),
                params: Default::default(),
            })
    }
}

fn directory_role_rows(workspace: &HeadlessWorkspace) -> Vec<(String, Value)> {
    let roles = plugin_roles(workspace);
    let title_policy = luau_title_policy(workspace)
        .filter(|p| !p.candidates.is_empty() || p.preferred.is_some());
    let mut rows = Vec::new();
    let push_row =
        |rows: &mut Vec<(String, Value)>, id: String, item: Value| {
            rows.push((id.clone(), json!({ "id": id, "item": item })));
        };
    if !roles.is_empty() || title_policy.is_some() {
        rows.push(directory_heading_row("Roles"));
    }
    for role in roles {
        push_row(
            &mut rows,
            digest(("role-slot", &role.slot)),
            json!({ "kind": "heading", "label": role.slot }),
        );
        for candidate in role.candidates {
            push_row(
                &mut rows,
                digest(("role", &role.slot, &candidate)),
                json!({
                    "kind": "role_choice",
                    "slot": role.slot,
                    "candidate": candidate,
                    "preferred": role.preferred == candidate,
                }),
            );
        }
    }
    if let Some(policy) = title_policy {
        rows.push(directory_heading_row("Luau title policy"));
        if policy.effective.is_none() {
            push_row(
                &mut rows,
                "title-policy-unavailable".into(),
                json!({
                    "kind": "message",
                    "text": "Preferred title policy is unavailable.",
                }),
            );
        }
        for package in policy.candidates {
            push_row(
                &mut rows,
                digest(("title-policy", &package)),
                json!({
                    "kind": "title_choice",
                    "package": package,
                    "preferred": policy.effective.as_ref() == Some(&package),
                }),
            );
        }
        if policy.preferred.is_some() {
            push_row(
                &mut rows,
                "title-policy-reset".into(),
                json!({ "kind": "title_reset" }),
            );
        }
    }
    rows
}

fn directory_heading_row(label: &str) -> (String, Value) {
    let id = digest(("heading", label));
    (
        id.clone(),
        json!({ "id": id, "item": { "kind": "heading", "label": label } }),
    )
}

fn plugin_entry_id(entry: &Value) -> String {
    let field = |k| entry.get(k).and_then(Value::as_str).unwrap_or_default();
    digest((field("name"), field("version")))
}

fn count_opt(n: usize) -> Option<String> {
    (n > 0).then(|| n.to_string())
}

pub(in crate::shell::luau_root) fn address_id(
    namespace: &str,
    value: impl serde::Serialize,
) -> String {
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
    let mut identity = Vec::new();
    let mut push = |id: String, row: Value| {
        if ids.insert(id.clone()) {
            identity.push(id);
            rows.push(row);
        }
    };
    if kind == "runs" {
        state.with_workspace(|ws| {
            for run in ws
                .synced
                .runs
                .iter()
                .filter(|r| project == Some(ws.project_of(r).0.as_str()))
            {
                let run_id = run.id.0.as_ref();
                let id = address_id("nav-run", run_id);
                let status =
                    project_run_status(&run.status, &run_attention(run));
                let row = nav_run_row(
                    &id,
                    &display(&run.title, 120),
                    matches!(&state.route, ShellRoute::Run(active) if active == run_id),
                    run_status_mark(status),
                    false,
                    None,
                );
                push(id, row);
            }
        });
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
            push(
                id.to_owned(),
                nav_link_row(id, label, None, route == target),
            );
        }
        let mut push_entries =
            |entries: Vec<(&'static str, heiko_ui_plugin::view::NavEntry)>| {
                for (plugin, entry) in entries {
                    let target = link_to_route(state, plugin, entry.to);
                    let id = address_id(
                        "nav-plugin",
                        (plugin, heiko_ui_client::route::Route::from(&target)),
                    );
                    let row = nav_link_row(
                        &id,
                        &display(&entry.label, 80),
                        entry.detail,
                        route == target,
                    );
                    push(id, row);
                }
            };
        if let Some(proj) = project {
            push_entries(contributions_by(
                state,
                points::SIDEBAR_PROJECT,
                &AtProject {
                    project: proj.into(),
                },
            ));
        }
        push_entries(contributions_by(state, points::EVERYWHERE, &AtApp));
    }
    let count = rows.len();
    Some(json!({
        "kind": kind,
        "page": {
            "revision": digest((key, project, &identity)),
            "count": count,
            "start": 0,
            "anchor_index": Value::Null,
            "rows": rows,
            "footer_rows": [],
        },
    }))
}
