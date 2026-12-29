//! Direct Luau dispatch handlers for Setup, Pairing, and Repositories screens.

use heiko_ui_client::bridge::{
    SetupCommand as SetupDispatchEvent,
    state::setup::RepositoryStatus,
};
use heiko_ui_state::{
    pairing::{PairRequest, PairStep, PairingUpdate, Progress as PairProgress},
    route::Route,
    setup::{ReposState, SetupStep},
    workspace::WorkspaceEvent,
};

use crate::{
    RuneShellState,
    effect::ShellEffect,
    plugins::{plugin_setup_meta, plugin_setup_steps},
    shell::luau_root::{
        canonical_digest as digest,
        native_slots::phones_management,
        ui_state::setup_helpers as repository_add,
    },
};

pub(super) fn apply(
    state: &mut RuneShellState,
    effects: &mut Vec<ShellEffect>,
    event: SetupDispatchEvent,
) {
    match event {
        SetupDispatchEvent::SetupStart => {
            if state.with_workspace(|ws| {
                ws.route() == &Route::Setup(SetupStep::Welcome)
            }) {
                let meta = plugin_setup_meta(state);
                state.update_workspace(|ws| ((), ws.start_setup_steps(&meta)));
            }
        }
        SetupDispatchEvent::SetupSelect { package, step } => {
            apply_setup_select(state, &package, &step);
        }
        SetupDispatchEvent::SetupSkip => apply_setup_skip(state),
        SetupDispatchEvent::SetupCancel => {
            if state.with_workspace(|ws| {
                matches!(*ws.route(),Route::Setup(step) if step.is_import())

            }) {
                state.update_workspace(|ws| ((), ws.leave_setup()));
            }
        }
        SetupDispatchEvent::SetupReposToggle { row } => {
            apply_setup_repos_toggle(state, &row);
        }
        SetupDispatchEvent::SetupReposRetry => apply_setup_repos_retry(state),
        SetupDispatchEvent::SetupReposMore => {
            state.repos_expanded = !state.repos_expanded;
        }
        SetupDispatchEvent::SetupReposSubmit => apply_setup_repos_submit(state),
        SetupDispatchEvent::SetupReadySkip => {
            if state.with_workspace(|ws| {
                ws.route() == &Route::Setup(SetupStep::Cloning)
            }) {
                state.update_workspace(|ws| ((), ws.leave_setup()));
            }
        }
        SetupDispatchEvent::SetupReadyRetry { row } => {
            apply_setup_ready_retry(state, &row);
        }
        SetupDispatchEvent::PairFlowScan => {
            if state.with_workspace(|ws| {
                ws.route() == &Route::Pair(PairStep::Welcome)
            }) {
                start_scan(state);
            }
        }
        SetupDispatchEvent::PairFlowAddress => {
            if state.with_workspace(|ws| {
                matches!(
                    ws.route(),
                    Route::Pair(
                        PairStep::Welcome
                            | PairStep::Scan
                            | PairStep::Unreachable
                    )
                )
            }) {
                enter_address(state);
            }
        }
        SetupDispatchEvent::PairFlowBack => {
            let allowed = state.with_workspace(|ws| match ws.route() {
                Route::Pair(PairStep::Scan) => true,
                Route::Pair(PairStep::Address) => !matches!(
                    ws.pairing.progress(),
                    PairProgress::Compare { .. }
                ),
                _ => false,
            });
            if allowed {
                state.navigate_workspace(Route::Pair(PairStep::Welcome));
            }
        }
        SetupDispatchEvent::PairFlowCancel => {
            let allowed = state.with_workspace(|ws| {
                ws.route() == &Route::Pair(PairStep::Address)
                    && matches!(
                        ws.pairing.progress(),
                        PairProgress::Connecting { .. }
                            | PairProgress::Compare { .. }
                            | PairProgress::Pairing { .. }
                    )
            });
            if allowed {
                cancel_pairing(state);
            }
        }
        SetupDispatchEvent::PairFlowDone => {
            state.navigate_workspace(Route::inbox());
        }
        SetupDispatchEvent::PhonesSetAllowed { allowed } => {
            phones_management::allow(state, allowed)
        }
        SetupDispatchEvent::PhonesChoose { id } => {
            phones_management::choose(state, &id)
        }
        SetupDispatchEvent::RepoRowToggle { repository } => {
            apply_repo_row(state, &repository, None);
        }
        SetupDispatchEvent::RepoRowUpdate { repository } => {
            apply_repo_row(state, &repository, Some(RepoAction::Update));
        }
        SetupDispatchEvent::RepoRowRemove { repository } => {
            apply_repo_row(state, &repository, Some(RepoAction::Remove));
        }
        SetupDispatchEvent::RepoAddClone => apply_repo_add_clone(state),
        SetupDispatchEvent::RepoAddChooseFolder => {
            apply_repo_add_choose_folder(state, effects);
        }
    }
}

fn apply_setup_select(state: &mut RuneShellState, package: &str, step: &str) {
    let pages = plugin_setup_meta(state);
    if let Some(chosen) = pages
        .iter()
        .find(|s| s.page.plugin == package && s.page.step == step)
    {
        state.update_workspace(|ws| {
            ((), ws.select_setup_step(chosen.page, &pages))
        });
    }
}

fn apply_setup_skip(state: &mut RuneShellState) {
    let Route::Setup(SetupStep::Plugin(page)) =
        state.with_workspace(|ws| ws.route().clone())
    else {
        return;
    };
    if plugin_setup_steps(state).iter().any(|(candidate, view)| {
        *candidate == page && view.disabled.is_none() && view.required
    }) {
        return;
    }
    let pages = plugin_setup_meta(state);
    state.update_workspace(|ws| {
        ((), ws.skip_plugin_setup_step(page.plugin, &pages))
    });
}

fn apply_setup_repos_toggle(state: &mut RuneShellState, row: &str) {
    let target = state.with_workspace(|ws| {
        if ws.route() != &Route::Setup(SetupStep::Repos) {
            return None;
        }
        let filter = state.repo_filter.text();
        let (choices, _) = ws.setup.shown(filter, state.repos_expanded);
        choices
            .into_iter()
            .find(|row_data| digest(&row_data.repo.name) == row)
            .map(|entry| entry.repo.name.clone())
    });
    if let Some(name) = target {
        state.update_workspace(|ws| {
            ws.setup.toggle(name.as_str());
            ((), Vec::new())
        });
    }
}

fn apply_setup_repos_retry(state: &mut RuneShellState) {
    let can_retry = state.with_workspace(|ws| {
        if ws.route() != &Route::Setup(SetupStep::Repos) {
            return false;
        }
        let total = ws.setup.available_count();
        matches!(ws.setup.repos_state, ReposState::Failed(_))
            || (matches!(ws.setup.repos_state, ReposState::Ready) && total == 0)
    });
    if can_retry {
        state.update_workspace(|ws| ((), vec![ws.retry_repos()]));
    }
}

fn apply_setup_repos_submit(state: &mut RuneShellState) {
    state.update_workspace(|ws| ((), ws.clone_selected()));
}

fn apply_setup_ready_retry(state: &mut RuneShellState, row: &str) {
    state.update_workspace(|ws| {
        let request = ws
            .setup
            .clones()
            .iter()
            .find(|c| c.request.to_string() == row)
            .map(|c| c.request);
        let retry = request
            .filter(|_| ws.route() == &Route::Setup(SetupStep::Cloning))
            .and_then(|request| ws.setup.retry_clone(request));
        ((), retry.into_iter().collect())
    });
}

use heiko_ui_state::workspace::RepoAction;

fn apply_repo_row(
    state: &mut RuneShellState,
    repository: &str,
    action: Option<RepoAction>,
) {
    let Some((id, registration)) = state.with_workspace(|workspace| {
        if workspace.route() != &Route::Repositories {
            return None;
        }
        let catalog = &workspace.synced.catalog;
        let (repo, access) =
            catalog.registrations().find(|(repo, access)| {
                repository_add::row_key(&repo.id, access.registration)
                    == repository
            })?;
        if action.is_some()
            && (state.repo_row_menu.as_ref() != Some(&repo.id)
                || matches!(
                    state.repository_operations.status(
                        catalog,
                        &repo.id,
                        access.registration
                    ),
                    RepositoryStatus::Pending { .. }
                ))
        {
            return None;
        }
        Some((repo.id.clone(), access.registration))
    }) else {
        return;
    };
    match action {
        Some(action) => state
            .pending_workspace_events
            .push(state.repository_operations.begin(id, registration, action)),
        None => {
            state.repo_row_menu =
                (state.repo_row_menu.as_ref() != Some(&id)).then_some(id)
        }
    }
}

fn apply_repo_add_clone(state: &mut RuneShellState) {
    if state.with_workspace(|ws| ws.route() == &Route::Repositories) {
        let steps = plugin_setup_meta(state);
        state.update_workspace(|ws| ((), ws.pick_repos(&steps)));
    }
}

fn apply_repo_add_choose_folder(
    state: &mut RuneShellState,
    effects: &mut Vec<ShellEffect>,
) {
    effects.extend(repository_add::choose_folder(state));
}

fn start_scan(state: &mut RuneShellState) {
    state.update_workspace(|ws| {
        ws.pairing
            .update(PairingUpdate::Progress(PairProgress::Scanning));
        let mut events = ws.navigate(Route::Pair(PairStep::Scan));
        events.push(WorkspaceEvent::Pair(PairRequest::Scan));
        ((), events)
    });
    state.overlay.dismiss();
}

fn enter_address(state: &mut RuneShellState) {
    state.update_workspace(|ws| {
        let cancel =
            ws.route() == &Route::Pair(PairStep::Scan) && ws.pairing.leave();
        let mut events = ws.navigate(Route::Pair(PairStep::Address));
        if cancel {
            events.insert(0, WorkspaceEvent::Pair(PairRequest::Cancel));
        }
        ((), events)
    });
}

fn cancel_pairing(state: &mut RuneShellState) {
    state.pair_code.clear();
    state.update_workspace(|ws| {
        let event = ws
            .pairing
            .leave()
            .then_some(WorkspaceEvent::Pair(PairRequest::Cancel));
        ((), event.into_iter().collect())
    });
}
