//! Direct-bridge dispatch handler for Nav, Lists & Discovery screens:
//! `active_work`, `history`, `sidebar`, `phone_navigation`, `inbox_list`,
//! `inbox_preview`, `plugin_chats`, and `plugin_directory`.

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    ENTRY,
    ProjectId,
    SCOPE,
    points::{self, AtApp, AtProject},
    title::TitlePolicyChoice,
};
use heiko_ui_state::{
    pairing::PairStep,
    plugins::registry,
    route::{IssuesView, Route, Tab as WorkspaceTab},
};
use rune::Tx;
use serde::Deserialize;
use serde_json::Value;

use crate::{
    RuneShellState,
    ShellAction,
    ShellRoute,
    plugins::{
        catalog_plugins,
        choose_luau_title_policy,
        choose_plugin_role,
        contributions_by,
        link_to_route,
        luau_title_policy,
        plugin_roles,
    },
    shell::luau_root::{
        canonical_digest as digest,
        phone_layout,
        plugin_helpers::catalog_plugin_data_raw,
        ui_state::nav::{
            ActiveRunRow,
            InboxPreviewTarget,
            MANAGER,
            MANAGER_PAGE,
            active_work_runs,
            address_id,
            directory_package_revision,
            directory_plugin_route,
            inbox_preview_run_state,
            managed_plugin_builds,
            project_run_tree,
            resolve_inbox_preview,
            resolve_plugin_chats,
        },
    },
};

const WRITE_DRAFT_PREFIX: &str = "/plugin ";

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
    InboxNewRun,
    InboxSelect {
        row: String,
    },
    InboxPreview {
        row: String,
    },
    InboxPreviewBack,
    InboxPreviewOpenRun,
    InboxPreviewSend,
    InboxPreviewAnswer {
        id: String,
    },
    PluginChatsWritePlugin,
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
    PluginDirectoryResetTitlePolicy,
    PluginDirectoryWrite,
}

fn has_active_work(
    state: &RuneShellState,
    pred: impl Fn(&ActiveRunRow) -> bool,
) -> bool {
    state.with_workspace(|ws| {
        matches!(ws.route(), Route::Active)
            && active_work_runs(ws).iter().any(&pred)
    })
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
            if has_active_work(state, |i| {
                i.run.0.as_ref() == run
                    && project.as_deref().is_none_or(|p| i.project.0 == p)
            }) {
                let run_id = RunId(run.into());
                state.update_workspace(|ws| ((), ws.open_active(&run_id)));
            }
        }
        NavDispatch::ActiveWorkStop { run } => {
            if has_active_work(state, |i| {
                i.run.0.as_ref() == run
                    && i.live
                    && !state.cancelling_runs.contains(run.as_str())
            }) {
                state.stop_run(&RunId(run.into()));
            }
        }
        NavDispatch::ActiveWorkClose { run } => {
            if has_active_work(state, |i| i.run.0.as_ref() == run && !i.live) {
                let run_id = RunId(run.into());
                let now = heiko_ui_state::class_a::now_nanos();
                state.update_workspace(|ws| {
                    ((), vec![ws.close_run(&run_id, now)])
                });
            }
        }
        NavDispatch::HistoryOpen {
            run,
            project,
            revision,
        } => {
            if validate_history_fields(
                state,
                &run,
                project.as_deref(),
                revision.as_deref(),
            )
            .is_some()
            {
                state.apply(ShellAction::Navigate(ShellRoute::Run(run)));
            }
        }
        NavDispatch::SidebarOpen { row, compact } => {
            apply_sidebar(state, &row, compact, false);
        }
        NavDispatch::SidebarToggleGroup { row, compact } => {
            apply_sidebar(state, &row, compact, true);
        }
        NavDispatch::PhoneNav { action } => apply_phone_nav(state, &action),
        NavDispatch::PhoneTab { tab } => {
            let target = match tab.as_str() {
                "inbox" => WorkspaceTab::Inbox,
                "issues" => WorkspaceTab::Issues,
                "runs" => WorkspaceTab::Runs,
                "more" => WorkspaceTab::More,
                _ => return true,
            };
            state.switch_workspace_tab(target);
        }
        NavDispatch::InboxTab { done } => {
            if state
                .with_workspace(|ws| matches!(ws.route(), Route::Inbox { .. }))
            {
                state.apply(ShellAction::SetInboxDone(done));
            }
        }
        NavDispatch::InboxNewRun => {
            if state
                .with_workspace(|ws| matches!(ws.route(), Route::Inbox { .. }))
            {
                state.apply(ShellAction::Navigate(ShellRoute::NewRun));
            }
        }
        NavDispatch::InboxSelect { row } => apply_inbox_row(state, &row, false),
        NavDispatch::InboxPreview { row } => apply_inbox_row(state, &row, true),
        NavDispatch::InboxPreviewBack => {
            if resolve_inbox_preview(state, phone_layout(state)).is_some() {
                state.apply(ShellAction::GoBack);
            }
        }
        NavDispatch::InboxPreviewOpenRun => {
            if let Some((_, _, _, target)) =
                resolve_inbox_preview(state, phone_layout(state))
                && let (Some(run_id), _) =
                    inbox_preview_run_state(state, &target)
            {
                state.apply(ShellAction::Navigate(ShellRoute::Run(run_id)));
            }
        }
        NavDispatch::InboxPreviewSend => {
            if let Some((_, _, _, target)) =
                resolve_inbox_preview(state, phone_layout(state))
                && inbox_preview_run_state(state, &target).1
                && (!state.composer_text().trim().is_empty()
                    || !state.composer_images.is_empty())
            {
                state.apply(ShellAction::SubmitPrompt);
            }
        }
        NavDispatch::InboxPreviewAnswer { id } => {
            if let Some((
                _,
                _,
                project,
                InboxPreviewTarget::Plugin { owner, item },
            )) = resolve_inbox_preview(state, phone_layout(state))
                && let Some((_, action)) =
                    item.actions.iter().enumerate().find(|(index, action)| {
                        digest((owner, &item.id, index, action)) == id
                    })
            {
                crate::inbox_controls::apply_inbox_plugin_answer(
                    state,
                    owner,
                    &project.unwrap_or_default(),
                    &item,
                    action,
                );
            }
        }
        NavDispatch::PluginChatsWritePlugin => {
            apply_plugin_chats_write(state);
        }
        NavDispatch::PluginChatsSelectScope { entry, project_id } => {
            if let Some(live) = state.with_workspace(resolve_plugin_chats)
                && live.raw_entry.as_deref() == Some(entry.as_str())
                && live.scopes.iter().any(|(id, _)| id == &project_id)
            {
                let mut params = live.route_params;
                params.insert(ENTRY.to_owned(), entry);
                if project_id.is_empty() {
                    params.remove(SCOPE);
                } else {
                    params.insert(SCOPE.to_owned(), project_id);
                }
                state.navigate_workspace(Route::Plugin {
                    plugin: MANAGER.to_owned(),
                    page: MANAGER_PAGE.to_owned(),
                    params,
                });
            }
        }
        NavDispatch::PluginChatsOpenChat { run_id } => {
            if let Some(live) = state.with_workspace(resolve_plugin_chats)
                && live.chats.iter().any(|(id, _, _)| id == &run_id)
            {
                state.navigate_workspace(Route::Run(RunId(run_id.into())));
            }
        }
        NavDispatch::PluginDirectoryOpen { package, revision } => {
            if let Some(pkg) =
                resolve_directory_package(state, &package, revision.as_deref())
                && let Some(route) = pkg.route
            {
                state.navigate_workspace(route);
            }
        }
        NavDispatch::PluginDirectorySetEnabled {
            package,
            enabled,
            revision,
        } => {
            if let Some(pkg) =
                resolve_directory_package(state, &package, revision.as_deref())
                && pkg.is_luau
                && pkg.enabled != enabled
            {
                state.apply(ShellAction::TogglePlugin(pkg.name));
            }
        }
        NavDispatch::PluginDirectoryChooseRole { slot, candidate } => {
            let valid = state.with_workspace(|ws| {
                matches!(ws.route(), Route::Plugins)
                    && plugin_roles(ws).iter().any(|r| {
                        r.slot == slot
                            && r.candidates.iter().any(|c| c == &candidate)
                    })
            });
            if valid {
                let now = heiko_ui_state::class_a::now_nanos();
                state.update_workspace(|ws| {
                    (
                        (),
                        choose_plugin_role(ws, &slot, &candidate, now)
                            .into_iter()
                            .collect(),
                    )
                });
            }
        }
        NavDispatch::PluginDirectoryChooseTitlePolicy { package } => {
            apply_title_policy(state, Some(&package));
        }
        NavDispatch::PluginDirectoryResetTitlePolicy => {
            apply_title_policy(state, None);
        }
        NavDispatch::PluginDirectoryWrite => {
            let can_write = state.with_workspace(|ws| {
                matches!(ws.route(), Route::Plugins)
                    && (catalog_plugin_data_raw(ws, MANAGER).is_some()
                        || ws
                            .synced
                            .catalog
                            .plugins
                            .iter()
                            .any(|p| p.name == MANAGER))
            });
            if can_write {
                state.put_plugin_composer_text(WRITE_DRAFT_PREFIX.to_owned());
            }
        }
    }
    true
}

fn validate_history_fields(
    state: &RuneShellState,
    run: &str,
    project: Option<&str>,
    revision: Option<&str>,
) -> Option<(Option<String>, String)> {
    state.with_workspace(|workspace| {
        if workspace.route() != &Route::History {
            return None;
        }
        let active = workspace.active_project_id();
        let active_str = active.as_ref().map(|id| id.as_str());
        if project.is_some() && project != active_str {
            return None;
        }
        let scoped: Vec<(&str, String)> = workspace
            .synced
            .runs
            .iter()
            .filter_map(|r| {
                let project_id = workspace.project_of(r).0;
                active_str
                    .is_none_or(|p| project_id == p)
                    .then_some((r.id.0.as_ref(), project_id))
            })
            .collect();
        if let Some(expected_rev) = revision {
            let identity: Vec<(&str, &str)> = scoped
                .iter()
                .map(|(id, project_id)| (*id, project_id.as_str()))
                .collect();
            if digest((active_str, identity)) != expected_rev {
                return None;
            }
        }
        scoped
            .iter()
            .find(|(id, _)| *id == run)
            .map(|(id, _)| (active.map(|p| p.0), (*id).to_owned()))
    })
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
    validate_history_fields(
        state,
        &run,
        project.as_deref(),
        revision.as_deref(),
    )
}

enum SidebarTarget {
    Shell(ShellRoute),
    Workspace(Route),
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
    if expected_compact.is_some_and(|was| was != compact) {
        return;
    }
    let project = state.with_workspace(|ws| ws.active_project_id());
    let Some(target) = resolve_sidebar_target(
        state,
        project.as_ref().map(|p| p.as_str()),
        compact,
        row_id,
    ) else {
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

fn find_plugin_sidebar_target(
    state: &RuneShellState,
    prefix: &str,
    skip_label: &str,
    row_id: &str,
    entries: Vec<(&'static str, heiko_ui_plugin::view::NavEntry)>,
) -> Option<SidebarTarget> {
    entries.into_iter().find_map(|(plugin, entry)| {
        if entry.label.eq_ignore_ascii_case(skip_label) {
            return None;
        }
        let target = link_to_route(state, plugin, entry.to);
        let id = address_id(
            prefix,
            (plugin, heiko_ui_client::route::Route::from(&target)),
        );
        (id == row_id).then_some(SidebarTarget::Workspace(target))
    })
}

fn resolve_sidebar_target(
    state: &RuneShellState,
    project: Option<&str>,
    compact: bool,
    row_id: &str,
) -> Option<SidebarTarget> {
    if compact
        && let Some(project_id) = state.with_workspace(|ws| {
            ws.synced
                .catalog
                .listed_projects()
                .find(|e| address_id("nav-project", &e.id.0) == row_id)
                .map(|e| e.id.0.clone())
        })
    {
        return Some(SidebarTarget::Project(project_id));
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
        "nav-models" => return Some(SidebarTarget::Shell(ShellRoute::Models)),
        "nav-pairing" => {
            return Some(
                if !compact && registry().get("heiko-phones").is_some() {
                    SidebarTarget::Workspace(Route::Plugin {
                        plugin: "heiko-phones".into(),
                        page: "phones".into(),
                        params: Default::default(),
                    })
                } else {
                    SidebarTarget::Shell(ShellRoute::Pairing)
                },
            );
        }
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
        if let Some(target) = state.with_workspace(|ws| {
            let (roots, children) = project_run_tree(ws, project);
            for run in roots {
                let run_id = run.id.0.as_ref();
                let grouped = children.get(run_id);
                let collapsed =
                    grouped.map(|_| state.collapsed_run_trees.contains(run_id));
                if address_id("nav-run", run_id) == row_id {
                    return Some(SidebarTarget::Run {
                        id: run_id.to_owned(),
                        grouped: collapsed.is_some(),
                    });
                }
                if let Some(group) =
                    grouped.filter(|_| collapsed == Some(false))
                    && let Some(child) = group.iter().find(|c| {
                        address_id("nav-run", c.id.0.as_ref()) == row_id
                    })
                {
                    return Some(SidebarTarget::Run {
                        id: child.id.0.to_string(),
                        grouped: false,
                    });
                }
            }
            None
        }) {
            return Some(target);
        }
        if let Some(target) = find_plugin_sidebar_target(
            state,
            "nav-plugin",
            "Issues",
            row_id,
            contributions_by(
                state,
                points::SIDEBAR_PROJECT,
                &AtProject {
                    project: project.into(),
                },
            ),
        ) {
            return Some(target);
        }
    }

    find_plugin_sidebar_target(
        state,
        "nav-app",
        "Phones",
        row_id,
        contributions_by(state, points::EVERYWHERE, &AtApp),
    )
}

fn apply_phone_nav(state: &mut RuneShellState, action: &str) {
    if !phone_layout(state) {
        return;
    }
    match action {
        "search" => state.apply(ShellAction::OpenSearch),
        "details" if state.active_run_id().is_some() => {
            state.apply(ShellAction::ToggleInspector);
        }
        "cancel_run"
            if state.can_cancel_active_run()
                && !state.is_cancelling_active_run() =>
        {
            state.apply(ShellAction::StopActiveRun);
        }
        "outbox" => {
            let step = state.with_workspace(|ws| {
                (!ws.pairing.unsent.is_empty()).then_some(
                    if ws.pairing.tries > 0 {
                        PairStep::Unreachable
                    } else {
                        PairStep::Paired
                    },
                )
            });
            if let Some(step) = step {
                state.navigate_workspace(Route::Pair(step));
            }
        }
        _ => {}
    }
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
    let found = if done {
        let plugins = state.plugin_inbox_items();
        state
            .done_inbox_entries_with(&plugins)
            .into_iter()
            .find_map(|entry| {
                (digest((&project, done, &entry.id, &entry.run_id)) == row_id)
                    .then_some((entry.id, entry.run_id))
            })
    } else {
        state.waiting_inbox_runs().into_iter().find_map(|entry| {
            (digest((&project, done, &entry.id, &entry.run_id)) == row_id)
                .then_some((entry.id, Some(entry.run_id)))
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

fn apply_plugin_chats_write(state: &mut RuneShellState) {
    let Some(live) = state.with_workspace(resolve_plugin_chats) else {
        return;
    };
    let (true, true, Some(own_project)) = (
        live.can_write_plugin,
        live.workspace_available,
        live.own_project,
    ) else {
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
        } else {
            format!("{WRITE_DRAFT_PREFIX}{existing}")
        };
        state.set_composer_text(next);
        state.focus_plugin_composer = true;
    } else {
        state.put_plugin_composer_text(WRITE_DRAFT_PREFIX.to_owned());
    }
}

struct LiveDirectoryPackage {
    name: String,
    is_luau: bool,
    enabled: bool,
    route: Option<Route>,
}

fn resolve_directory_package(
    state: &RuneShellState,
    package_id: &str,
    expected_revision: Option<&str>,
) -> Option<LiveDirectoryPackage> {
    state.with_workspace(|ws| {
        if !matches!(ws.route(), Route::Plugins) {
            return None;
        }
        let builds =
            managed_plugin_builds(catalog_plugin_data_raw(ws, MANAGER));
        let plugins = catalog_plugins(&ws.synced.catalog);
        let plugin = plugins
            .iter()
            .find(|p| digest(("package", p.is_luau, &p.name)) == package_id)?;
        let route = directory_plugin_route(plugin);
        let revision = directory_package_revision(
            package_id,
            plugin,
            route.as_ref(),
            &builds,
        );
        if expected_revision.is_some_and(|rev| rev != revision) {
            return None;
        }
        Some(LiveDirectoryPackage {
            name: plugin.name.clone(),
            is_luau: plugin.is_luau,
            enabled: plugin.enabled,
            route,
        })
    })
}

fn apply_title_policy(state: &mut RuneShellState, package: Option<&str>) {
    let effect = state.with_workspace(|ws| {
        if !matches!(ws.route(), Route::Plugins) {
            return None;
        }
        let policy = luau_title_policy(ws)?;
        let choice = match package {
            Some(pkg) if policy.candidates.iter().any(|c| c == pkg) => {
                TitlePolicyChoice::Select {
                    package: pkg.to_owned(),
                }
            }
            None if policy.preferred.is_some() => TitlePolicyChoice::Reset,
            _ => return None,
        };
        choose_luau_title_policy(ws, &choice)
    });
    state.pending_workspace_events.extend(effect);
}
