//! Direct-bridge dispatch handler for Nav, Lists & Discovery screens:
//! `active_work`, `history`, `sidebar`, `phone_navigation`, `inbox_list`,
//! `inbox_preview`, `plugin_chats`, and `plugin_directory`.

use std::collections::{BTreeMap, HashSet};

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    ENTRY,
    ProjectId,
    SCOPE,
    points::{self, AtApp, AtProject, InboxItem as PluginItem},
    title::TitlePolicyChoice,
};
use heiko_ui_state::{
    active::Lane,
    pairing::PairStep,
    plugins::registry,
    route::{IssuesView, Route, Tab as WorkspaceTab},
    workspace::headless::HeadlessWorkspace,
};
use rune::Tx;
use serde::Deserialize;
use serde_json::Value;

use crate::{
    PluginEntry,
    RuneShellState,
    ShellAction,
    ShellRoute,
    bridge::{
        choose_luau_title_policy,
        choose_plugin_role,
        luau_title_policy,
        plugin_roles,
    },
    plugins::{contributions_by, link_to_route},
    shell::{
        client_page::PageEntry,
        luau_root::{
            canonical_digest as digest,
            phone_layout,
            plugin_helpers::catalog_plugin_data_raw,
        },
    },
    state::{RunSummary, inbox_plugin_resolution_id},
};

const MANAGER: &str = "heiko-luau-plugins";
const MANAGER_PAGE: &str = "luau-plugins";
const PACKAGE_ID_PARAM: &str = "package_id";
const WRITE_DRAFT_PREFIX: &str = "/plugin ";
const PLUGIN_CHATS_MAX_SCOPES: usize = 32;
const PLUGIN_CHATS_MAX_CHATS: usize = 32;

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum NavDispatch {
    ActiveWorkOpen {
        run: String,
        #[serde(default)]
        project: Option<String>,
    },
    ActiveWorkStop {
        run: String,
    },
    ActiveWorkClose {
        run: String,
    },
    HistoryOpen {
        run: String,
        #[serde(default)]
        project: Option<String>,
        #[serde(default)]
        revision: Option<String>,
    },
    SidebarOpen {
        row: String,
        #[serde(default)]
        compact: Option<bool>,
    },
    SidebarToggleGroup {
        row: String,
        #[serde(default)]
        compact: Option<bool>,
    },
    PhoneNav {
        action: String,
    },
    PhoneTab {
        tab: String,
    },
    InboxTab {
        done: bool,
    },
    InboxNewRun {},
    InboxSelect {
        row: String,
    },
    InboxPreview {
        row: String,
    },
    InboxPreviewBack {},
    InboxPreviewOpenRun {},
    InboxPreviewSend {},
    InboxPreviewAnswer {
        id: String,
    },
    PluginChatsWritePlugin {},
    PluginChatsSelectScope {
        entry: String,
        project_id: String,
    },
    PluginChatsOpenChat {
        run_id: String,
    },
    PluginDirectoryOpen {
        package: String,
        #[serde(default)]
        revision: Option<String>,
    },
    PluginDirectorySetEnabled {
        package: String,
        enabled: bool,
        #[serde(default)]
        revision: Option<String>,
    },
    PluginDirectoryChooseRole {
        slot: String,
        candidate: String,
    },
    PluginDirectoryChooseTitlePolicy {
        package: String,
    },
    PluginDirectoryResetTitlePolicy {},
    PluginDirectoryWrite {},
}

/// Handles Nav, Lists & Discovery direct-dispatch payloads.
/// Returns `true` if the payload matched a Nav domain action (whether or not
/// live validation admitted it).
pub(super) fn try_apply(
    state: &mut RuneShellState,
    _tx: Option<&mut Tx>,
    value: &Value,
) -> bool {
    let Ok(event) = serde_json::from_value::<NavDispatch>(value.clone()) else {
        return false;
    };
    match event {
        NavDispatch::ActiveWorkOpen { run, project } => {
            apply_active_work_open(state, &run, project.as_deref());
        }
        NavDispatch::ActiveWorkStop { run } => {
            apply_active_work_stop(state, &run);
        }
        NavDispatch::ActiveWorkClose { run } => {
            apply_active_work_close(state, &run);
        }
        NavDispatch::HistoryOpen {
            run,
            project,
            revision,
        } => {
            apply_history_open(
                state,
                &run,
                project.as_deref(),
                revision.as_deref(),
            );
        }
        NavDispatch::SidebarOpen { row, compact } => {
            apply_sidebar(state, &row, compact, false);
        }
        NavDispatch::SidebarToggleGroup { row, compact } => {
            apply_sidebar(state, &row, compact, true);
        }
        NavDispatch::PhoneNav { action } => {
            apply_phone_nav(state, &action);
        }
        NavDispatch::PhoneTab { tab } => {
            apply_phone_tab(state, &tab);
        }
        NavDispatch::InboxTab { done } => {
            if state
                .with_workspace(|ws| matches!(ws.route(), Route::Inbox { .. }))
            {
                state.apply(ShellAction::SetInboxDone(done));
            }
        }
        NavDispatch::InboxNewRun {} => {
            if state
                .with_workspace(|ws| matches!(ws.route(), Route::Inbox { .. }))
            {
                state.apply(ShellAction::Navigate(ShellRoute::NewRun));
            }
        }
        NavDispatch::InboxSelect { row } => {
            apply_inbox_row(state, &row, false);
        }
        NavDispatch::InboxPreview { row } => {
            apply_inbox_row(state, &row, true);
        }
        NavDispatch::InboxPreviewBack {} => {
            if live_inbox_preview_exists(state) {
                state.apply(ShellAction::GoBack);
            }
        }
        NavDispatch::InboxPreviewOpenRun {} => {
            apply_inbox_preview_open_run(state);
        }
        NavDispatch::InboxPreviewSend {} => {
            apply_inbox_preview_send(state);
        }
        NavDispatch::InboxPreviewAnswer { id } => {
            apply_inbox_preview_answer(state, &id);
        }
        NavDispatch::PluginChatsWritePlugin {} => {
            apply_plugin_chats_write(state);
        }
        NavDispatch::PluginChatsSelectScope { entry, project_id } => {
            apply_plugin_chats_select_scope(state, &entry, &project_id);
        }
        NavDispatch::PluginChatsOpenChat { run_id } => {
            apply_plugin_chats_open_chat(state, &run_id);
        }
        NavDispatch::PluginDirectoryOpen { package, revision } => {
            apply_plugin_directory_open(state, &package, revision.as_deref());
        }
        NavDispatch::PluginDirectorySetEnabled {
            package,
            enabled,
            revision,
        } => {
            apply_plugin_directory_set_enabled(
                state,
                &package,
                enabled,
                revision.as_deref(),
            );
        }
        NavDispatch::PluginDirectoryChooseRole { slot, candidate } => {
            apply_plugin_directory_choose_role(state, &slot, &candidate);
        }
        NavDispatch::PluginDirectoryChooseTitlePolicy { package } => {
            apply_plugin_directory_choose_title_policy(state, &package);
        }
        NavDispatch::PluginDirectoryResetTitlePolicy {} => {
            apply_plugin_directory_reset_title_policy(state);
        }
        NavDispatch::PluginDirectoryWrite {} => {
            apply_plugin_directory_write(state);
        }
    }
    true
}

/// Validates a `history_open` payload against live state and returns
/// `(active_project_id, run_id)` if admitted.
pub(crate) fn validate_history_open(
    state: &RuneShellState,
    value: &Value,
) -> Option<(Option<String>, String)> {
    let NavDispatch::HistoryOpen {
        run,
        project,
        revision,
    } = serde_json::from_value::<NavDispatch>(value.clone()).ok()?
    else {
        return None;
    };
    state.with_workspace(|workspace| {
        if workspace.route() != &Route::History {
            return None;
        }
        let active = workspace.active_project_id();
        let active_str = active.as_ref().map(|id| id.as_str());
        if project.is_some() && project.as_deref() != active_str {
            return None;
        }
        let scoped: Vec<&RunSummary> = state
            .runs
            .iter()
            .filter(|r| active_str.is_none_or(|p| r.project_id == p))
            .collect();
        if let Some(expected_rev) = revision.as_deref() {
            let identity: Vec<(&str, &str)> = scoped
                .iter()
                .map(|r| (r.id.as_str(), r.project_id.as_str()))
                .collect();
            let live_rev = digest((active_str, identity));
            if live_rev != expected_rev {
                return None;
            }
        }
        scoped
            .iter()
            .find(|candidate| candidate.id == run)
            .map(|candidate| (active.map(|id| id.0), candidate.id.clone()))
    })
}

fn apply_active_work_open(
    state: &mut RuneShellState,
    run: &str,
    project: Option<&str>,
) {
    let valid = state.with_workspace(|ws| {
        if !matches!(ws.route(), Route::Active) {
            return false;
        }
        let work = ws.active_work();
        Lane::ALL.into_iter().any(|lane| {
            work.lane(lane).any(|item| {
                item.run.0.as_ref() == run
                    && project.is_none_or(|p| item.project.0 == p)
            })
        })
    });
    if valid {
        let run_id = RunId(run.to_owned().into());
        state.update_workspace(|ws| ((), ws.open_active(&run_id)));
    }
}

fn apply_active_work_stop(state: &mut RuneShellState, run: &str) {
    let valid = state.with_workspace(|ws| {
        if !matches!(ws.route(), Route::Active) {
            return false;
        }
        let work = ws.active_work();
        Lane::ALL.into_iter().any(|lane| {
            work.lane(lane).any(|item| {
                item.run.0.as_ref() == run
                    && item.live
                    && !state.cancelling_runs.contains(run)
            })
        })
    });
    if valid {
        state.stop_run(&RunId(run.to_owned().into()));
    }
}

fn apply_active_work_close(state: &mut RuneShellState, run: &str) {
    let valid = state.with_workspace(|ws| {
        if !matches!(ws.route(), Route::Active) {
            return false;
        }
        let work = ws.active_work();
        Lane::ALL.into_iter().any(|lane| {
            work.lane(lane)
                .any(|item| item.run.0.as_ref() == run && !item.live)
        })
    });
    if valid {
        let run_id = RunId(run.to_owned().into());
        let now = heiko_ui_state::class_a::now_nanos();
        state.update_workspace(|ws| ((), vec![ws.close_run(&run_id, now)]));
    }
}

fn apply_history_open(
    state: &mut RuneShellState,
    run: &str,
    project: Option<&str>,
    revision: Option<&str>,
) {
    let valid = state.with_workspace(|workspace| {
        if workspace.route() != &Route::History {
            return false;
        }
        let active = workspace.active_project_id();
        let active_str = active.as_ref().map(|id| id.as_str());
        if project.is_some() && project != active_str {
            return false;
        }
        let scoped: Vec<&RunSummary> = state
            .runs
            .iter()
            .filter(|r| active_str.is_none_or(|p| r.project_id == p))
            .collect();
        if let Some(expected_rev) = revision {
            let identity: Vec<(&str, &str)> = scoped
                .iter()
                .map(|r| (r.id.as_str(), r.project_id.as_str()))
                .collect();
            if digest((active_str, identity)) != expected_rev {
                return false;
            }
        }
        scoped.iter().any(|candidate| candidate.id == run)
    });
    if valid {
        state.apply(ShellAction::Navigate(ShellRoute::Run(run.to_owned())));
    }
}

enum SidebarTarget {
    Shell(ShellRoute),
    Workspace(Route),
    Listed(PageEntry),
    Run { id: String, grouped: bool },
    Search,
    Project(String),
}

fn apply_sidebar(
    state: &mut RuneShellState,
    row_id: &str,
    expected_compact: Option<bool>,
    toggle: bool,
) {
    let compact = phone_layout(state);
    if let Some(was_compact) = expected_compact
        && was_compact != compact
    {
        return;
    }
    let project = state.with_workspace(|ws| ws.active_project_id());
    let project_str = project.as_ref().map(|p| p.as_str());
    let pages = state.client_page_entries();
    let Some(target) =
        resolve_sidebar_target(state, project_str, &pages, compact, row_id)
    else {
        return;
    };
    if toggle && !matches!(target, SidebarTarget::Run { grouped: true, .. }) {
        return;
    }
    match target {
        SidebarTarget::Shell(route) => {
            state.apply(ShellAction::Navigate(route));
        }
        SidebarTarget::Workspace(route) => state.navigate_workspace(route),
        SidebarTarget::Listed(entry) => {
            let _ = state.open_listed_client_page(entry);
        }
        SidebarTarget::Run { id, .. } if toggle => {
            state.apply(ShellAction::ToggleRunTree(id));
        }
        SidebarTarget::Run { id, .. } => {
            state.apply(ShellAction::Navigate(ShellRoute::Run(id)));
        }
        SidebarTarget::Search => state.apply(ShellAction::OpenSearch),
        SidebarTarget::Project(id) => {
            state.apply(ShellAction::SelectProject(id));
        }
    }
}

fn resolve_sidebar_target(
    state: &RuneShellState,
    project: Option<&str>,
    pages: &[PageEntry],
    compact: bool,
    row_id: &str,
) -> Option<SidebarTarget> {
    if compact {
        for entry in &state.projects {
            if address_id("nav-project", &entry.id) == row_id {
                return Some(SidebarTarget::Project(entry.id.clone()));
            }
        }
    }
    match row_id {
        "nav-new-run" => return Some(SidebarTarget::Shell(ShellRoute::NewRun)),
        "btn-search" => return Some(SidebarTarget::Search),
        "nav-inbox" => return Some(SidebarTarget::Shell(ShellRoute::Inbox)),
        "nav-active" => return Some(SidebarTarget::Shell(ShellRoute::Active)),
        "nav-plugins" => {
            return Some(SidebarTarget::Shell(ShellRoute::Plugins));
        }
        "nav-history" => {
            return Some(SidebarTarget::Shell(ShellRoute::History));
        }
        "nav-pairing" => {
            if !compact && registry().get("heiko-phones").is_some() {
                return Some(SidebarTarget::Workspace(Route::Plugin {
                    plugin: "heiko-phones".into(),
                    page: "phones".into(),
                    params: Default::default(),
                }));
            }
            return Some(SidebarTarget::Shell(ShellRoute::Pairing));
        }
        "nav-models" => return Some(SidebarTarget::Shell(ShellRoute::Models)),
        _ => {}
    }

    if let Some(project) = project {
        match row_id {
            "nav-workspace" => {
                return Some(SidebarTarget::Shell(ShellRoute::Workspace));
            }
            "nav-repositories" => {
                return Some(SidebarTarget::Shell(ShellRoute::Repositories));
            }
            "nav-issues" => {
                return Some(SidebarTarget::Workspace(Route::Issues {
                    view: IssuesView::Board,
                    column: None,
                    filters: Default::default(),
                }));
            }
            _ => {}
        }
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
        for run in roots {
            let grouped = children.get(run.id.as_str());
            let collapsed =
                grouped.map(|_| state.collapsed_run_trees.contains(&run.id));
            if address_id("nav-run", &run.id) == row_id {
                return Some(SidebarTarget::Run {
                    id: run.id.clone(),
                    grouped: collapsed.is_some(),
                });
            }
            if let Some(group) = grouped.filter(|_| collapsed == Some(false)) {
                for child in group {
                    if address_id("nav-run", &child.id) == row_id {
                        return Some(SidebarTarget::Run {
                            id: child.id.clone(),
                            grouped: false,
                        });
                    }
                }
            }
        }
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
                if id == row_id {
                    return Some(SidebarTarget::Workspace(target));
                }
            }
        }
    }

    for entry in pages {
        if address_id("nav-client-page", &entry.address) == row_id {
            return Some(SidebarTarget::Listed(entry.clone()));
        }
    }

    for (plugin, entry) in contributions_by(state, points::EVERYWHERE, &AtApp) {
        if !entry.label.eq_ignore_ascii_case("Phones") {
            let target = link_to_route(state, plugin, entry.to);
            let id = address_id(
                "nav-app",
                (plugin, heiko_ui_client::route::Route::from(&target)),
            );
            if id == row_id {
                return Some(SidebarTarget::Workspace(target));
            }
        }
    }

    None
}

fn apply_phone_nav(state: &mut RuneShellState, action: &str) {
    if !phone_layout(state) {
        return;
    }
    match action {
        "search" => state.apply(ShellAction::OpenSearch),
        "details" => {
            if state.active_run_id().is_some() {
                state.apply(ShellAction::ToggleInspector);
            }
        }
        "cancel_run" => {
            if state.can_cancel_active_run()
                && !state.is_cancelling_active_run()
            {
                state.apply(ShellAction::StopActiveRun);
            }
        }
        "outbox" => {
            let step = state.with_workspace(|ws| {
                if ws.pairing.unsent.is_empty() {
                    return None;
                }
                Some(if ws.pairing.tries > 0 {
                    PairStep::Unreachable
                } else {
                    PairStep::Paired
                })
            });
            if let Some(step) = step {
                state.navigate_workspace(Route::Pair(step));
            }
        }
        _ => {}
    }
}

fn apply_phone_tab(state: &mut RuneShellState, tab: &str) {
    let target = match tab {
        "inbox" => WorkspaceTab::Inbox,
        "issues" => WorkspaceTab::Issues,
        "runs" => WorkspaceTab::Runs,
        "more" => WorkspaceTab::More,
        _ => return,
    };
    state.switch_workspace_tab(target);
}

fn apply_inbox_row(state: &mut RuneShellState, row_id: &str, preview: bool) {
    let compact = phone_layout(state);
    let Some((done, project)) = state.with_workspace(|ws| {
        let Route::Inbox { done, .. } = ws.route() else {
            return None;
        };
        Some((
            *done,
            ws.active_project_id().map(|id| id.0).unwrap_or_default(),
        ))
    }) else {
        return;
    };
    let found: Option<(String, Option<String>)> = if done {
        let plugins = state.plugin_inbox_items();
        let resolved = state.done_inbox_entries_with(&plugins);
        resolved.into_iter().find_map(|entry| {
            let key = digest((&project, done, &entry.id, &entry.run_id));
            (key == row_id).then_some((entry.id, entry.run_id))
        })
    } else {
        let wait = state.waiting_inbox_items();
        wait.into_iter().find_map(|entry| {
            let key = digest((&project, done, &entry.id, Some(&entry.run_id)));
            (key == row_id)
                .then_some((entry.id.clone(), Some(entry.run_id.clone())))
        })
    };
    let Some((item_id, run_id)) = found else {
        return;
    };
    if preview || !compact {
        state.apply(ShellAction::SelectInboxItem(item_id));
    } else if let Some(run) = run_id {
        state.apply(ShellAction::Navigate(ShellRoute::Run(run)));
    }
}

enum LivePreview {
    Waiting {
        run_id: String,
    },
    Done {
        run_id: Option<String>,
    },
    Plugin {
        owner: &'static str,
        project: String,
        item: Box<PluginItem>,
    },
}

fn resolve_live_inbox_preview(state: &RuneShellState) -> Option<LivePreview> {
    let compact = phone_layout(state);
    let (route, project) = state.with_workspace(|ws| {
        (ws.route().clone(), ws.active_project_id().map(|id| id.0))
    });
    let Route::Inbox { done, item } = &route else {
        return None;
    };
    if compact && item.is_none() {
        return None;
    }
    if *done {
        let entry = state.done_preview_item()?;
        Some(LivePreview::Done {
            run_id: entry.run_id,
        })
    } else if let Some(selected) =
        item.as_ref().filter(|id| id.starts_with("inbox-plugin/"))
    {
        let (owner, plugin_item) = state
            .plugin_inbox_items()
            .into_iter()
            .find(|(owner, item)| {
                inbox_plugin_resolution_id(owner, &item.id) == *selected
            })?;
        Some(LivePreview::Plugin {
            owner,
            project: project.unwrap_or_default(),
            item: Box::new(plugin_item),
        })
    } else {
        let entry = state.inbox_preview_item()?;
        Some(LivePreview::Waiting {
            run_id: entry.run_id.clone(),
        })
    }
}

fn live_inbox_preview_exists(state: &RuneShellState) -> bool {
    resolve_live_inbox_preview(state).is_some()
}

fn apply_inbox_preview_open_run(state: &mut RuneShellState) {
    let Some(preview) = resolve_live_inbox_preview(state) else {
        return;
    };
    let run = match &preview {
        LivePreview::Waiting { run_id } => Some(run_id.as_str()),
        LivePreview::Done { run_id } => run_id.as_deref(),
        LivePreview::Plugin { item, .. } => {
            item.run.as_ref().map(|id| id.0.as_ref())
        }
    };
    let open_run = run.and_then(|id| {
        state.with_workspace(|ws| {
            ws.synced
                .runs
                .iter()
                .find(|entry| {
                    entry.id.0.as_ref() == id && ws.run_in_active_project(entry)
                })
                .map(|entry| entry.id.0.to_string())
        })
    });
    if let Some(run_id) = open_run {
        state.apply(ShellAction::Navigate(ShellRoute::Run(run_id)));
    }
}

fn apply_inbox_preview_send(state: &mut RuneShellState) {
    let Some(LivePreview::Waiting { run_id }) =
        resolve_live_inbox_preview(state)
    else {
        return;
    };
    let reply_allowed = state.with_workspace(|ws| {
        ws.synced.runs.iter().any(|entry| {
            entry.id.0.as_ref() == run_id
                && ws.run_in_active_project(entry)
                && entry.ending.is_none()
                && ws.composer_target_run().as_ref() == Some(&entry.id)
        })
    });
    let has_content = !state.composer_text().trim().is_empty()
        || !state.composer_images.is_empty();
    if reply_allowed && has_content {
        state.apply(ShellAction::SubmitPrompt);
    }
}

fn apply_inbox_preview_answer(state: &mut RuneShellState, answer_id: &str) {
    let Some(LivePreview::Plugin {
        owner,
        project,
        item,
    }) = resolve_live_inbox_preview(state)
    else {
        return;
    };
    let matched = item.actions.iter().enumerate().find(|(index, action)| {
        digest((owner, &item.id, index, action)) == answer_id
    });
    if let Some((_, action)) = matched {
        crate::inbox_controls::apply_inbox_plugin_answer(
            state, owner, &project, &item, action,
        );
    }
}

struct LivePluginChats {
    own_project: Option<String>,
    route_params: BTreeMap<String, String>,
    entry: Option<String>,
    can_write_plugin: bool,
    workspace_available: bool,
    scope_ids: Vec<String>,
    chat_run_ids: Vec<String>,
}

fn resolve_live_plugin_chats(
    workspace: &HeadlessWorkspace,
) -> Option<LivePluginChats> {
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

    let entry = requested_entry.map(str::to_owned);
    let mut scope_ids = Vec::new();
    if entry.is_some() {
        scope_ids.push(String::new());
        for project in catalog
            .listed_projects()
            .filter(|project| {
                Some(project.id.as_str()) != own_project.as_deref()
            })
            .take(PLUGIN_CHATS_MAX_SCOPES.saturating_sub(1))
        {
            scope_ids.push(project.id.0.clone());
        }
    }
    let chat_run_ids = if entry.is_none()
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
            .map(|run| run.id.0.to_string())
            .collect()
    } else {
        Vec::new()
    };

    Some(LivePluginChats {
        own_project,
        route_params: params.clone(),
        entry,
        can_write_plugin,
        workspace_available,
        scope_ids,
        chat_run_ids,
    })
}

fn apply_plugin_chats_write(state: &mut RuneShellState) {
    let Some(live) = state.with_workspace(resolve_live_plugin_chats) else {
        return;
    };
    if !live.can_write_plugin || !live.workspace_available {
        return;
    }
    let Some(own_project) = live.own_project else {
        return;
    };
    let selectable = state.with_workspace(|ws| {
        let id = ProjectId::from(own_project.clone());
        ws.synced.catalog.projects.is_empty()
            || ws.synced.catalog.is_listed_project(&id)
    });
    if selectable {
        state.apply(ShellAction::SelectProject(own_project));
        state.apply(ShellAction::Navigate(ShellRoute::NewRun));
        let existing = state.composer_text();
        let next = if existing.starts_with(WRITE_DRAFT_PREFIX) {
            existing.to_owned()
        } else if existing.is_empty() {
            WRITE_DRAFT_PREFIX.to_owned()
        } else {
            format!("{WRITE_DRAFT_PREFIX}{existing}")
        };
        state.set_composer_text(next);
        state.focus_plugin_composer = true;
    } else {
        state.put_plugin_composer_text(WRITE_DRAFT_PREFIX.to_owned());
    }
}

fn apply_plugin_chats_select_scope(
    state: &mut RuneShellState,
    entry: &str,
    project_id: &str,
) {
    let Some(live) = state.with_workspace(resolve_live_plugin_chats) else {
        return;
    };
    if live.entry.as_deref() != Some(entry)
        || !live.scope_ids.iter().any(|id| id == project_id)
    {
        return;
    }
    let mut params = live.route_params;
    params.insert(ENTRY.to_owned(), entry.to_owned());
    if project_id.is_empty() {
        params.remove(SCOPE);
    } else {
        params.insert(SCOPE.to_owned(), project_id.to_owned());
    }
    state.navigate_workspace(Route::Plugin {
        plugin: MANAGER.to_owned(),
        page: MANAGER_PAGE.to_owned(),
        params,
    });
}

fn apply_plugin_chats_open_chat(state: &mut RuneShellState, run_id: &str) {
    let Some(live) = state.with_workspace(resolve_live_plugin_chats) else {
        return;
    };
    if !live.chat_run_ids.iter().any(|id| id == run_id) {
        return;
    }
    state.navigate_workspace(Route::Run(RunId(run_id.to_owned().into())));
}

struct LiveDirectoryPackage {
    name: String,
    is_luau: bool,
    enabled: bool,
    route: Option<Route>,
    revision: String,
}

fn resolve_directory_package(
    state: &RuneShellState,
    package_id: &str,
) -> Option<LiveDirectoryPackage> {
    state.with_workspace(|ws| {
        if !matches!(ws.route(), Route::Plugins) {
            return None;
        }
        let managed = catalog_plugin_data_raw(ws, MANAGER);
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
                        entry
                            .get("overrides_built_in")
                            .and_then(Value::as_bool),
                    ),
                ))
            })
            .collect::<BTreeMap<_, _>>();
        let plugin = state.plugins.iter().find(|plugin| {
            digest(("package", plugin.is_luau, &plugin.name)) == package_id
        })?;
        let route = directory_plugin_route(plugin);
        let address = route.as_ref().map(heiko_ui_client::route::Route::from);
        let build = plugin
            .is_luau
            .then(|| builds.get(plugin.name.as_str()))
            .flatten();
        let revision = digest((
            package_id,
            plugin.enabled,
            &plugin.status_note,
            &address,
            build,
        ));
        Some(LiveDirectoryPackage {
            name: plugin.name.clone(),
            is_luau: plugin.is_luau,
            enabled: plugin.enabled,
            route,
            revision,
        })
    })
}

fn apply_plugin_directory_open(
    state: &mut RuneShellState,
    package_id: &str,
    expected_revision: Option<&str>,
) {
    let Some(pkg) = resolve_directory_package(state, package_id) else {
        return;
    };
    if let Some(rev) = expected_revision
        && rev != pkg.revision
    {
        return;
    }
    if let Some(route) = pkg.route {
        state.navigate_workspace(route);
    }
}

fn apply_plugin_directory_set_enabled(
    state: &mut RuneShellState,
    package_id: &str,
    enabled: bool,
    expected_revision: Option<&str>,
) {
    let Some(pkg) = resolve_directory_package(state, package_id) else {
        return;
    };
    if !pkg.is_luau || pkg.enabled == enabled {
        return;
    }
    if let Some(rev) = expected_revision
        && rev != pkg.revision
    {
        return;
    }
    state.apply(ShellAction::TogglePlugin(pkg.name));
}

fn apply_plugin_directory_choose_role(
    state: &mut RuneShellState,
    slot: &str,
    candidate: &str,
) {
    let valid = state.with_workspace(|ws| {
        matches!(ws.route(), Route::Plugins)
            && plugin_roles(ws).iter().any(|role| {
                role.slot == slot
                    && role.candidates.iter().any(|c| c == candidate)
            })
    });
    if !valid {
        return;
    }
    let now = heiko_ui_state::class_a::now_nanos();
    state.update_workspace(|workspace| {
        (
            (),
            choose_plugin_role(workspace, slot, candidate, now)
                .into_iter()
                .collect(),
        )
    });
}

fn apply_plugin_directory_choose_title_policy(
    state: &mut RuneShellState,
    package: &str,
) {
    let effect = state.with_workspace(|ws| {
        if !matches!(ws.route(), Route::Plugins) {
            return None;
        }
        let policy = luau_title_policy(ws)?;
        if !policy.candidates.iter().any(|c| c == package) {
            return None;
        }
        choose_luau_title_policy(
            ws,
            &TitlePolicyChoice::Select {
                package: package.to_owned(),
            },
        )
    });
    state.pending_workspace_events.extend(effect);
}

fn apply_plugin_directory_reset_title_policy(state: &mut RuneShellState) {
    let effect = state.with_workspace(|ws| {
        if !matches!(ws.route(), Route::Plugins) {
            return None;
        }
        let policy = luau_title_policy(ws)?;
        policy.preferred.as_ref()?;
        choose_luau_title_policy(ws, &TitlePolicyChoice::Reset)
    });
    state.pending_workspace_events.extend(effect);
}

fn apply_plugin_directory_write(state: &mut RuneShellState) {
    let can_write = state.with_workspace(|ws| {
        matches!(ws.route(), Route::Plugins)
            && (catalog_plugin_data_raw(ws, MANAGER).is_some()
                || ws
                    .synced
                    .catalog
                    .plugins
                    .iter()
                    .any(|plugin| plugin.name == MANAGER))
    });
    if can_write {
        state.put_plugin_composer_text(WRITE_DRAFT_PREFIX.to_owned());
    }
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

fn plugin_entry_id(entry: &Value) -> String {
    let field = |k| entry.get(k).and_then(Value::as_str).unwrap_or_default();
    digest((field("name"), field("version"), field("approval_digest")))
}

fn address_id(namespace: &str, value: impl serde::Serialize) -> String {
    format!("{namespace}-{}", digest(value))
}
