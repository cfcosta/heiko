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
    client_surface::{non_empty_str, str_field},
    points::{self, AtApp, AtProject, InboxItem as PluginItem},
};
use heiko_ui_state::{
    attention::Attention,
    client_navigation::NavigationSnapshot,
    plugins::registry,
    project_workspace::WorkspaceSidebarIndicator,
    route::{Route, Tab as WorkspaceTab},
    run_display::RunDisplay,
    view::{Origin, RunView},
    workspace::headless::{HeadlessWorkspace, run_attention},
};
use serde_json::{Map, Value, json};

use crate::{
    RuneShellState,
    format::format_tokens,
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
                capture_history(ws),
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

/// Recursively removes `Value::Null` entries from JSON objects in place so
/// optional fields arrive in Luau as `nil` rather than `mlua::null` userdata.
pub(super) fn strip_nulls_in_place(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|_, v| !v.is_null());
            for v in map.values_mut() {
                strip_nulls_in_place(v);
            }
        }
        Value::Array(items) => {
            for v in items.iter_mut() {
                strip_nulls_in_place(v);
            }
        }
        _ => {}
    }
}

pub(super) fn strip_nulls(mut value: Value) -> Value {
    strip_nulls_in_place(&mut value);
    value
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
    display: RunDisplay,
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
                    display: RunDisplay::of(run),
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
                let cancelling = item.live
                    && state.cancelling_runs.contains(item.run.0.as_ref());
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
                    "status": item.display.word(),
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

fn capture_history(workspace: &HeadlessWorkspace) -> Option<Value> {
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
    let rows: Vec<Value> = scoped
        .iter()
        .map(|(run, project_id)| {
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
                    (
                        if project_id.is_empty() {
                            "workspace"
                        } else {
                            project_id.as_str()
                        },
                        "main",
                    )
                });
            let tokens_used = run.context.used.max(run.usage.tokens);
            let subtitle = format!("{repository} · {branch} · {}", run.model);
            json!({
                "id": run.id.0.as_ref(),
                "project": display(project_id, 120),
                "title": display(&run.title, 120),
                "subtitle": display(&subtitle, 160),
                "tokens": format_tokens(tokens_used),
                "status": RunDisplay::of(run).word(),
                "selected": false,
            })
        })
        .collect();
    let identity: Vec<(&str, &str)> = scoped
        .iter()
        .map(|(run, project_id)| (run.id.0.as_ref(), project_id.as_str()))
        .collect();
    Some(json!({
        "revision": digest((active_str, identity)),
        "project": active.map(|id| id.0),
        "count": scoped.len(),
        "start": 0,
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

#[derive(Default)]
struct SidebarBuilder {
    rows: Vec<Value>,
    footer_rows: Vec<Value>,
    ids: HashSet<String>,
    identity: Vec<String>,
}

impl SidebarBuilder {
    fn push(&mut self, footer: bool, id: String, row: Value) {
        if self.ids.insert(id.clone()) {
            self.identity.push(id);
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
            json!({
                "id": id,
                "label": label,
                "detail": detail,
                "selected": selected,
                "kind": { "kind": "link" },
            }),
        );
    }

    fn run(
        &mut self,
        state: &RuneShellState,
        run: &RunView,
        label: &str,
        child: bool,
        collapsed: Option<bool>,
    ) {
        let run_id = run.id.0.as_ref();
        let id = address_id("nav-run", run_id);
        let row = json!({
            "id": id,
            "label": label,
            "selected": matches!(&state.route, ShellRoute::Run(active) if active == run_id),
            "kind": {
                "kind": "run",
                "status": RunDisplay::of(run).word(),
                "child": child,
                "collapsed": collapsed,
            },
        });
        self.push(false, id, row);
    }

    fn into_page(self, source: &str, project: Option<&str>) -> Value {
        let count = self.rows.len();
        json!({
            "revision": digest((source, project, self.identity)),
            "count": count,
            "start": 0,
            "rows": self.rows,
            "footer_rows": self.footer_rows,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn plugin_links(
        &mut self,
        state: &RuneShellState,
        footer: bool,
        prefix: &str,
        skip_label: Option<&str>,
        max_label: Option<usize>,
        route: &Route,
        entries: Vec<(&'static str, heiko_ui_plugin::view::NavEntry)>,
    ) {
        for (plugin, entry) in entries {
            if skip_label.is_some_and(|s| entry.label.eq_ignore_ascii_case(s)) {
                continue;
            }
            let target = link_to_route(state, plugin, entry.to);
            let id = address_id(
                prefix,
                (plugin, heiko_ui_client::route::Route::from(&target)),
            );
            let label = match max_label {
                Some(limit) => display(&entry.label, limit),
                None => entry.label,
            };
            self.link(footer, &id, &label, entry.detail, *route == target);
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
            for run in roots {
                let run_id = run.id.0.as_ref();
                let grouped = children.get(run_id);
                let collapsed =
                    grouped.map(|_| state.collapsed_run_trees.contains(run_id));
                sb.run(state, run, &run.title, false, collapsed);
                if let Some(group) =
                    grouped.filter(|_| collapsed == Some(false))
                {
                    for child in group {
                        sb.run(state, child, &child.title, true, None);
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
            Some("Issues"),
            None,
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
        Some("Phones"),
        None,
        &route,
        contributions_by(state, points::EVERYWHERE, &AtApp),
    );

    sb.into_page(
        if compact {
            PHONE_DRAWER_KEY
        } else {
            SIDEBAR_KEY
        },
        project,
    )
}

fn format_plugin_slug(raw: &str) -> String {
    let trimmed = raw.strip_prefix("heiko-").unwrap_or(raw);
    let mut chars = trimmed.chars();
    match chars.next() {
        Some(first) => {
            let mut out = first.to_uppercase().to_string();
            out.push_str(chars.as_str());
            out.replace(['-', '_'], " ")
        }
        None => raw.to_owned(),
    }
}

fn phone_plugin_title(
    state: &RuneShellState,
    active_project: Option<&str>,
    plugin: &str,
    page: &str,
    params: &BTreeMap<String, String>,
    ws_route: &Route,
) -> String {
    let mut nav_entries = Vec::new();
    if let Some(proj) = active_project {
        nav_entries.extend(contributions_by(
            state,
            points::SIDEBAR_PROJECT,
            &AtProject {
                project: proj.into(),
            },
        ));
    }
    nav_entries.extend(contributions_by(state, points::EVERYWHERE, &AtApp));

    let mut fallback_label: Option<String> = None;
    let route_entry = params.get(ENTRY);
    for (contrib_plugin, entry) in nav_entries {
        let target = link_to_route(state, contrib_plugin, entry.to);
        if &target == ws_route {
            return entry.label;
        }
        if fallback_label.is_none()
            && let Route::Plugin {
                plugin: target_plugin,
                page: target_page,
                params: target_params,
            } = &target
            && target_plugin == plugin
            && target_page == page
            && target_params.get(ENTRY) == route_entry
        {
            fallback_label = Some(entry.label);
        }
    }
    if let Some(label) = fallback_label {
        return label;
    }
    if plugin == MANAGER
        && let Some(entry) = route_entry
        && !entry.is_empty()
    {
        return format_plugin_slug(entry);
    }
    if plugin == "heiko-mcp" && page == "servers" {
        return "MCP servers".to_owned();
    }
    crate::shell::active_route_title(state)
}

fn phone_tab_for_route(route: &Route) -> &'static str {
    match route {
        Route::Plugin { plugin, .. } if plugin == "heiko-issues" => "issues",
        Route::Plugin { .. } | Route::Repositories => "more",
        _ => match route.tab() {
            WorkspaceTab::Inbox => "inbox",
            WorkspaceTab::Issues => "issues",
            WorkspaceTab::Runs => "runs",
            WorkspaceTab::More => "more",
        },
    }
}

fn capture_phone_navigation(state: &RuneShellState) -> Value {
    let (ws_route, back, project_name, unsent, active, route) = state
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
                ws.route().clone(),
                ws.can_go_back(),
                name,
                ws.pairing.unsent.len(),
                active,
                heiko_ui_client::route::Route::from(ws.route()),
            )
        });
    let tab_str = phone_tab_for_route(&ws_route);
    let run = state.active_run_id();
    let cancellation = state.can_cancel_active_run().then(|| {
        if state.is_cancelling_active_run() {
            "pending"
        } else {
            "available"
        }
    });
    let title = match &ws_route {
        Route::Plugin {
            plugin,
            page,
            params,
        } => phone_plugin_title(
            state,
            active.as_ref().map(|p| p.as_str()),
            plugin,
            page,
            params,
            &ws_route,
        ),
        _ => crate::shell::active_route_title(state),
    };
    let has_run_banners = run.as_deref().is_some_and(|run_id| {
        state
            .with_workspace(|ws| {
                ws.synced
                    .runs
                    .iter()
                    .find(|r| r.id.0.as_ref() == run_id)
                    .map(|r| r.info())
            })
            .is_some_and(|info| {
                !crate::plugins::drawn_point(
                    state,
                    points::RUN_BANNER,
                    &points::AtRun { run: info },
                    360.0,
                )
                .is_empty()
            })
    });
    let attention = state.attention_count();
    let details = run.is_some();
    json!({
        "revision": digest((
            route, active, run, &title, tab_str, &project_name, back,
            attention, unsent, details, cancellation, has_run_banners,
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
        "has_run_banners": has_run_banners,
    })
}

fn capture_inbox_list(state: &RuneShellState, compact: bool) -> Option<Value> {
    let (done, item, project, loaded, started) =
        state.with_workspace(|workspace| {
            let Route::Inbox { done, item } = workspace.route() else {
                return None;
            };
            let started: BTreeMap<String, String> = workspace
                .synced
                .runs
                .iter()
                .filter_map(|run| {
                    let started = run.started.trim();
                    (!started.is_empty())
                        .then(|| (run.id.0.to_string(), display(started, 32)))
                })
                .collect();
            Some((
                *done,
                item.clone(),
                workspace.active_project_id(),
                workspace.inbox_history_available(),
                started,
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
    let mut run_ids = Vec::new();
    let mut rows = Vec::new();
    // A waiting row is a run, and says its state; a resolved one is
    // drawn done, whatever it was.
    let mut push_inbox_row =
        |item_id: &str,
         run: Option<&String>,
         title: &str,
         caption: &str,
         status: Option<&str>| {
            let key = digest((&project, done, item_id, run));
            rows.push(json!({
                "id": key,
                "revision": digest((&controls_revision, &key)),
                "title": display(title, 156),
                "caption": display(caption, 190),
                "selected": selected == Some(item_id),
                "selectable": !compact || run.is_some(),
                "status": status,
                "timestamp": run.and_then(|id| started.get(id.as_str())),
            }));
            run_ids.push(key);
        };
    if done {
        for entry in &resolved {
            let caption = if entry.resolution.is_empty() {
                &entry.summary
            } else {
                &entry.resolution
            };
            push_inbox_row(
                &entry.id,
                entry.run_id.as_ref(),
                &entry.title,
                caption,
                None,
            );
        }
    } else {
        for entry in &wait {
            push_inbox_row(
                &entry.id,
                Some(&entry.run_id),
                &entry.title,
                &entry.summary,
                Some(entry.display.word()),
            );
        }
    }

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
            str_field(e, "name") == Some(entry_name)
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
        .and_then(|d| non_empty_str(d, "own_project"))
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
                str_field(entry, "name")?,
                (
                    str_field(entry, "version"),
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

#[derive(Default)]
struct DirectoryRows {
    seen: BTreeSet<String>,
    ids: Vec<String>,
    values: Vec<Value>,
}

impl DirectoryRows {
    fn contains(&self, id: &str) -> bool {
        self.seen.contains(id)
    }

    fn push(&mut self, id: String, item: Value) {
        if self.seen.insert(id.clone()) {
            self.values.push(json!({ "id": id, "item": item }));
            self.ids.push(id);
        }
    }

    fn heading(&mut self, label: &str) {
        self.push(
            digest(("heading", label)),
            json!({ "kind": "heading", "label": label }),
        );
    }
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

    let mut rows = DirectoryRows::default();
    push_directory_role_rows(workspace, &mut rows);
    let (mut built_in_count, mut user_count) = (0usize, 0usize);
    let mut selected_assigned = false;

    let mut push_package =
        |plugin: &CatalogPlugin,
         group_label: Option<&str>,
         rows: &mut DirectoryRows| {
            let id = digest(("package", plugin.is_luau, &plugin.name));
            if rows.contains(&id) {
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
            rows.push(
                id,
                json!({
                    "kind": "package",
                    "name": display(&plugin.name, 128),
                    "description": display(&plugin.summary, 150),
                    "status": plugin
                        .status_note
                        .as_deref()
                        .map(|n| display(n, 100)),
                    "enabled": plugin.enabled,
                    "can_open": route.is_some(),
                    "can_toggle": plugin.is_luau,
                    "selected": selected,
                    "group": group_label,
                    "revision": revision,
                }),
            );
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
                rows.heading(label);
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
    if built_in_count + user_count == 0 {
        rows.push(
            "no-plugins".into(),
            json!({ "kind": "message", "text": "No plugins" }),
        );
    }

    let can_write =
        managed.is_some() || catalog.plugins.iter().any(|p| p.name == MANAGER);

    Some(json!({
        "revision": digest(&rows.ids),
        "count": rows.values.len(),
        "start": 0,
        "rows": rows.values,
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

fn push_directory_role_rows(
    workspace: &HeadlessWorkspace,
    rows: &mut DirectoryRows,
) {
    let roles = plugin_roles(workspace);
    let title_policy = luau_title_policy(workspace)
        .filter(|p| !p.candidates.is_empty() || p.preferred.is_some());
    if !roles.is_empty() || title_policy.is_some() {
        rows.heading("Roles");
    }
    for role in roles {
        rows.push(
            digest(("role-slot", &role.slot)),
            json!({ "kind": "heading", "label": role.slot }),
        );
        for candidate in role.candidates {
            rows.push(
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
        rows.heading("Luau title policy");
        if policy.effective.is_none() {
            rows.push(
                "title-policy-unavailable".into(),
                json!({
                    "kind": "message",
                    "text": "Preferred title policy is unavailable.",
                }),
            );
        }
        for package in policy.candidates {
            rows.push(
                digest(("title-policy", &package)),
                json!({
                    "kind": "title_choice",
                    "package": package,
                    "preferred": policy.effective.as_ref() == Some(&package),
                }),
            );
        }
        if policy.preferred.is_some() {
            rows.push(
                "title-policy-reset".into(),
                json!({ "kind": "title_reset" }),
            );
        }
    }
}

fn plugin_entry_id(entry: &Value) -> String {
    digest((
        str_field(entry, "name").unwrap_or_default(),
        str_field(entry, "version").unwrap_or_default(),
    ))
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
    let mut sb = SidebarBuilder::default();
    if kind == "runs" {
        state.with_workspace(|ws| {
            for run in ws
                .synced
                .runs
                .iter()
                .filter(|r| project == Some(ws.project_of(r).0.as_str()))
            {
                let title = display(&run.title, 120);
                sb.run(state, run, &title, false, None);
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
            sb.link(false, id, label, None, route == target);
        }
        if let Some(proj) = project {
            sb.plugin_links(
                state,
                false,
                "nav-plugin",
                Some("Issues"),
                Some(80),
                &route,
                contributions_by(
                    state,
                    points::SIDEBAR_PROJECT,
                    &AtProject {
                        project: proj.into(),
                    },
                ),
            );
        }
        sb.plugin_links(
            state,
            false,
            "nav-plugin",
            None,
            Some(80),
            &route,
            contributions_by(state, points::EVERYWHERE, &AtApp),
        );
    }
    Some(json!({
        "kind": kind,
        "page": sb.into_page(key, project),
    }))
}

#[cfg(test)]
mod tests {
    use heiko_ui_state::{
        catalog::{Catalog, Project},
        view::RunStatus,
    };

    use super::*;

    fn phone_state() -> RuneShellState {
        let mut state = RuneShellState::default();
        state.window_size = (390.0, 844.0);
        state.phone_preview = true;
        let mut catalog = Catalog::default();
        catalog.projects.push(Project {
            id: ProjectId::from("work"),
            name: "heiko-agent".into(),
            ..Project::default()
        });
        state.apply_host_update(
            &heiko_ui_state::update::HostUpdate::Catalog(Box::new(catalog)),
            0,
        );
        state.select_workspace_project(&ProjectId::from("work"));
        state
    }

    #[test]
    fn phone_plugin_page_titles_and_tabs_are_accurate() {
        let mut state = phone_state();

        state.navigate_workspace(Route::Plugin {
            plugin: MANAGER.to_owned(),
            page: MANAGER_PAGE.to_owned(),
            params: BTreeMap::from([(
                ENTRY.to_owned(),
                "heiko-memory".to_owned(),
            )]),
        });
        let nav = capture_phone_navigation(&state);
        assert_eq!(nav["title"], "Memory");
        assert_eq!(nav["tab"], "more");

        state.navigate_workspace(Route::Plugin {
            plugin: MANAGER.to_owned(),
            page: MANAGER_PAGE.to_owned(),
            params: BTreeMap::from([(
                ENTRY.to_owned(),
                "heiko-suggestions".to_owned(),
            )]),
        });
        let nav = capture_phone_navigation(&state);
        assert_eq!(nav["title"], "Suggestions");
        assert_eq!(nav["tab"], "more");

        state.navigate_workspace(Route::Plugin {
            plugin: "heiko-mcp".to_owned(),
            page: "servers".to_owned(),
            params: BTreeMap::from([("project".to_owned(), "work".to_owned())]),
        });
        let nav = capture_phone_navigation(&state);
        assert_eq!(nav["title"], "MCP servers");
        assert_eq!(nav["tab"], "more");

        state.navigate_workspace(Route::Plugin {
            plugin: "heiko-issues".to_owned(),
            page: "graph".to_owned(),
            params: BTreeMap::from([("project".to_owned(), "work".to_owned())]),
        });
        let nav = capture_phone_navigation(&state);
        assert_eq!(nav["tab"], "issues");

        state.navigate_workspace(Route::Repositories);
        let nav = capture_phone_navigation(&state);
        assert_eq!(nav["tab"], "more");

        let mut run = RunView::new(
            RunId("retry-after".into()),
            "retry-after",
            "coder",
            "m",
        )
        .in_project("work", "heiko-agent");
        run.status = RunStatus::Running;
        state.apply_host_update(
            &heiko_ui_state::update::HostUpdate::History(vec![run]),
            0,
        );
        state.navigate_workspace(Route::Run(RunId("retry-after".into())));
        let nav = capture_phone_navigation(&state);
        assert_eq!(nav["title"], "retry-after");
        assert_eq!(nav["tab"], "runs");
        assert_eq!(nav["has_run_banners"], false);
    }

    #[test]
    fn phone_more_list_excludes_issues_duplicate() {
        let mut state = phone_state();
        state.navigate_workspace(Route::More);
        let nav = state
            .with_workspace(|ws| {
                ws.client_navigation(
                    std::num::NonZeroUsize::new(50).unwrap(),
                    None,
                )
            })
            .expect("navigation snapshot");
        let list = capture_phone_list(&state, &nav, Some("work"))
            .expect("phone more list");
        let rows = list["page"]["rows"].as_array().expect("rows array");
        assert!(
            !rows.iter().any(|row| {
                row["label"]
                    .as_str()
                    .is_some_and(|l| l.eq_ignore_ascii_case("Issues"))
            }),
            "phone More list must not duplicate the Issues bottom tab"
        );
    }
}
