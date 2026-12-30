//! Direct-bridge dispatch handler for Nav, Lists & Discovery screens:
//! `active_work`, `conversations`, `sidebar`, `phone_navigation`, `inbox_list`,
//! `inbox_preview`, and `plugin_directory`.

use heiko_agent::tool::RunId;
use heiko_ui_client::bridge::{NavCommand as NavDispatch, PhoneAction};
use heiko_ui_plugin::{luau::Act, points};
use heiko_ui_state::{pairing::PairStep, route::Route};

use crate::{
    RuneShellState,
    ShellAction,
    effect::ShellEffect,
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
pub(super) fn apply(
    state: &mut RuneShellState,
    effects: &mut Vec<ShellEffect>,
    event: NavDispatch,
) {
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
        NavDispatch::ConversationOpen { run } => {
            let id = RunId(run.into());
            if state.with_workspace(|ws| {
                ws.route() == &Route::Conversations
                    && ws.owned_run(&id).is_some()
            }) {
                state.conversation_focus = Some(id.clone());
                state.apply(ShellAction::Navigate(Route::Run(id)));
            }
        }
        NavDispatch::SidebarOpen { row } => apply_sidebar(state, effects, &row),
        NavDispatch::PhoneNav { action } => apply_phone_nav(state, action),
        NavDispatch::PhoneTab { tab } => state.switch_workspace_tab(tab),
        NavDispatch::InboxTab { done } => {
            state.apply(ShellAction::SetInboxDone(done));
        }
        NavDispatch::InboxNewRun => open_new_work(state, effects),
        NavDispatch::InboxSelect { row } => apply_inbox_row(state, &row, false),
        NavDispatch::InboxPreview { row } => apply_inbox_row(state, &row, true),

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
    }
}

fn open_new_work(state: &mut RuneShellState, effects: &mut Vec<ShellEffect>) {
    if let Some(key) = state.open_new_work() {
        effects.push(ShellEffect::FocusWhenShown {
            key: key.to_owned(),
            select_all: false,
        });
    }
}

fn apply_sidebar(
    state: &mut RuneShellState,
    effects: &mut Vec<ShellEffect>,
    row: &str,
) {
    let Some(target) = destination(state, row) else {
        return;
    };
    match target {
        SidebarTarget::Route(Route::NewRun) => open_new_work(state, effects),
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

fn apply_phone_nav(state: &mut RuneShellState, action: PhoneAction) {
    if !phone_layout(state) {
        return;
    }
    match action {
        PhoneAction::Search => state.apply(ShellAction::OpenSearch),
        PhoneAction::Details if state.active_run_id().is_some() => {
            state.apply(ShellAction::ToggleInspector);
        }
        PhoneAction::Outbox => {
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
        PhoneAction::Details => {}
    }
}

fn apply_inbox_row(state: &mut RuneShellState, row_id: &str, preview: bool) {
    let compact = phone_layout(state);
    let Some(row) = InboxPage::capture(state, compact, None).and_then(|page| {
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
