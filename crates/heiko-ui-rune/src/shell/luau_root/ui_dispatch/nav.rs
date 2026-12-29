//! Direct-bridge dispatch handler for Nav, Lists & Discovery screens:
//! `active_work`, `history`, `sidebar`, `phone_navigation`, `inbox_list`,
//! `inbox_preview`, and `plugin_directory`.

use heiko_agent::tool::RunId;
use heiko_ui_client::bridge::NavCommand as NavDispatch;
use heiko_ui_plugin::{luau::Act, points, title::TitlePolicyChoice};
use heiko_ui_state::{
    pairing::PairStep,
    route::{Route, Tab as WorkspaceTab},
};

use crate::{
    RuneShellState,
    ShellAction,
    plugins::{
        choose_plugin_role,
        contributions_by,
        link_to_route,
        plugin_roles,
    },
    shell::luau_root::{
        inbox::{InboxPage, InboxPreview},
        phone_layout,
        ui_state::nav::{SidebarTarget, destination, directory_target},
    },
};

fn has_active_work(
    state: &RuneShellState,
    run: &str,
    want_live: Option<bool>,
) -> bool {
    state.with_workspace(|ws| {
        matches!(ws.route(), Route::Active)
            && ws.synced.runs.iter().any(|r| {
                r.id.0.as_ref() == run
                    && !ws.synced.is_closed(&r.id)
                    && r.ending.is_none()
                    && want_live.is_none_or(|live| r.status.is_live() == live)
            })
    })
}

/// Handles Nav, Lists & Discovery commands.
pub(super) fn apply(state: &mut RuneShellState, event: NavDispatch) {
    match event {
        NavDispatch::ActiveWorkOpen { run } => {
            if has_active_work(state, &run, None) {
                let run_id = RunId(run.into());
                state.update_workspace(|ws| ((), ws.open_active(&run_id)));
            }
        }
        NavDispatch::ActiveWorkStop { run } => {
            if has_active_work(state, &run, Some(true)) {
                state.stop_run(&RunId(run.into()));
            }
        }
        NavDispatch::ActiveWorkClose { run } => {
            if has_active_work(state, &run, Some(false)) {
                let run_id = RunId(run.into());
                let now = heiko_ui_state::class_a::now_nanos();
                state.update_workspace(|ws| {
                    ((), vec![ws.close_run(&run_id, now)])
                });
            }
        }
        NavDispatch::HistoryOpen { run } => {
            let id = RunId(run.into());
            if state.with_workspace(|ws| {
                ws.route() == &Route::History && ws.owned_run(&id).is_some()
            }) {
                state.history_focus = Some(id.clone());
                state.apply(ShellAction::Navigate(Route::Run(id)));
            }
        }
        NavDispatch::SidebarOpen { row } => apply_sidebar(state, &row),
        NavDispatch::PhoneNav { action } => apply_phone_nav(state, &action),
        NavDispatch::PhoneTab { tab } => {
            let target = match tab.as_str() {
                "inbox" => WorkspaceTab::Inbox,
                "issues" => WorkspaceTab::Issues,
                "runs" => WorkspaceTab::Runs,
                "more" => WorkspaceTab::More,
                _ => return,
            };
            state.switch_workspace_tab(target);
        }
        NavDispatch::InboxTab { done } => {
            state.apply(ShellAction::SetInboxDone(done));
        }
        NavDispatch::InboxNewRun => {
            state.apply(ShellAction::Navigate(Route::NewRun));
        }
        NavDispatch::InboxSelect { row } => apply_inbox_row(state, &row, false),
        NavDispatch::InboxPreview { row } => apply_inbox_row(state, &row, true),
        NavDispatch::InboxPreviewBack => state.apply(ShellAction::GoBack),

        NavDispatch::InboxPreviewOpenRun { run } => {
            if let Some(preview) =
                InboxPreview::capture(state, phone_layout(state))
                && let Some(target) = preview.open_run()
                && target.0.as_ref() == run
            {
                state.apply(ShellAction::Navigate(Route::Run(target.clone())));
            }
        }
        NavDispatch::InboxPreviewSend { run } => {
            if let Some(preview) =
                InboxPreview::capture(state, phone_layout(state))
                && let Some(target) = preview.waiting_run()
                && target.0.as_ref() == run
                && state.with_workspace(|ws| {
                    ws.composer_target()
                        .and_then(|target| target.run())
                        .is_some_and(|row| &row.id == target)
                })
            {
                state.apply(ShellAction::SubmitPrompt);
            }
        }
        NavDispatch::InboxPreviewAnswer { id } => {
            if let Some(preview) =
                InboxPreview::capture(state, phone_layout(state))
            {
                preview.answer(state, &id);
            }
        }

        NavDispatch::PluginDirectoryOpen { package, revision } => {
            if let Some(route) = state.with_workspace(|ws| {
                directory_target(ws, &package, &revision, |route, _| route)
            }) {
                state.navigate_workspace(route);
            }
        }
        NavDispatch::PluginDirectorySetEnabled {
            package,
            enabled,
            revision,
        } => {
            let name = state.with_workspace(|ws| {
                directory_target(ws, &package, &revision, |_, entry| {
                    let entry = entry?;
                    (entry.enabled() != enabled).then(|| entry.name.clone())
                })
            });
            if let Some(name) = name {
                super::manage(
                    state,
                    Act::SetEnabled {
                        plugin: name,
                        enabled,
                    },
                );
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
    }
}

fn apply_sidebar(state: &mut RuneShellState, row: &str) {
    let Some(target) = destination(state, row) else {
        return;
    };
    match target {
        SidebarTarget::Route(route) => {
            state.apply(ShellAction::Navigate(route))
        }
        SidebarTarget::Search => state.apply(ShellAction::OpenSearch),
        SidebarTarget::Owner(id) => {
            if let Some((plugin, link)) =
                contributions_by(state, points::OWNER_APPS, &id)
                    .into_iter()
                    .next()
            {
                let route = link_to_route(
                    state,
                    plugin,
                    link.to.param("owner", id.to_string()),
                );
                state.apply(ShellAction::Navigate(route));
            } else {
                state.select_owner(id);
            }
        }
    }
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
    let Some(row) = InboxPage::capture(state, compact).and_then(|page| {
        page.list.rows.into_iter().find(|row| row.id == row_id)
    }) else {
        return;
    };
    if compact
        && !preview
        && let Some(run) = row.run
    {
        state.apply(ShellAction::Navigate(Route::run_id(run)));
    } else {
        state.apply(ShellAction::SelectInboxItem(row.item));
    }
}

fn apply_title_policy(state: &mut RuneShellState, package: Option<&str>) {
    let effect = state.with_workspace(|ws| {
        if !matches!(ws.route(), Route::Plugins) {
            return None;
        }
        let policy = ws.synced.catalog.luau()?.title_policy.as_ref()?;
        let choice = match package {
            Some(pkg)
                if policy.preferred.as_deref() != Some(pkg)
                    && policy.candidates.iter().any(|c| c == pkg) =>
            {
                TitlePolicyChoice::Select {
                    package: pkg.to_owned(),
                }
            }
            None if policy.preferred.is_some() => TitlePolicyChoice::Reset,
            _ => return None,
        };
        Some(choice)
    });
    if let Some(choice) = effect {
        super::manage(state, Act::SetTitlePolicy { choice });
    }
}
