//! Direct Luau dispatch handlers for Setup, Pairing, Phones, and Repositories screens.

use std::collections::BTreeSet;

use heiko_ui_plugin::points::{SetupAt, SetupView};
use heiko_ui_state::{
    pairing::{PairRequest, PairStep, PairingUpdate, Progress as PairProgress},
    route::Route,
    setup::{CloneState, ReposState, SetupStep},
    workspace::{
        AddTo,
        WorkspaceEvent,
        headless::{HeadlessWorkspace, PluginSetupStep},
    },
};
use serde::Deserialize;
use serde_json::json;

use crate::{
    RuneShellState,
    effect::ShellEffect,
    plugins::{plugin_setup_meta, plugin_setup_steps},
    shell::luau_root::{
        canonical_digest as digest,
        display_capped as capped,
        plugin_helpers::{
            catalog_plugin_data,
            emit_plugin_act,
            is_desktop_local,
        },
        ui_state::setup_helpers as repository_add,
    },
};

const PHONES_PLUGIN: &str = "heiko-phones";
const PHONES_PAGE: &str = "phones";
const MAX_ADDRESSES: usize = 64;
const MAX_PAIRED: usize = 256;

use heiko_ui_client::bridge::SetupCommand as SetupDispatchEvent;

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
                matches!(ws.route(), Route::Setup(_)) && ws.setup_goal.is_some()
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
        SetupDispatchEvent::SetupReposSkip => {
            let can_skip = state.with_workspace(|ws| {
                ws.route() == &Route::Setup(SetupStep::Repos)
                    && ws.project_add_clones.is_empty()
                    && !matches!(ws.adding_to, AddTo::Project(_))
            });
            if can_skip {
                let steps = plugin_setup_meta(state);
                state.update_workspace(|ws| ((), ws.skip_repos(&steps)));
            }
        }
        SetupDispatchEvent::SetupReadyStart => {
            if state.with_workspace(|ws| {
                ws.route() == &Route::Setup(SetupStep::Ready)
            }) && !state
                .synced_edit(crate::SyncedField::SetupFirstTask)
                .text()
                .trim()
                .is_empty()
            {
                submit_first_run(state);
            }
        }
        SetupDispatchEvent::SetupReadySkip => {
            if state.with_workspace(|ws| {
                ws.route() == &Route::Setup(SetupStep::Ready)
            }) {
                state.update_workspace(|ws| ((), ws.finish_setup()));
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
            if let Some(raw) = live_phones_data(state)
                && raw.allowed != allowed
            {
                emit_plugin_act(
                    state,
                    PHONES_PLUGIN,
                    json!({ "act": "allow", "allow": allowed }),
                );
            }
        }
        SetupDispatchEvent::PhonesListenOn { id } => {
            apply_phones_listen_on(state, &id);
        }
        SetupDispatchEvent::PhonesRevoke { id, paired_at } => {
            apply_phones_revoke(state, &id, &paired_at);
        }
        SetupDispatchEvent::RepoRowToggle { repository } => {
            apply_repo_row(state, RepoRowAction::Toggle, &repository, None);
        }
        SetupDispatchEvent::RepoRowUpdate { repository } => {
            apply_repo_row(state, RepoRowAction::Update, &repository, None);
        }
        SetupDispatchEvent::RepoRowRemove { repository } => {
            apply_repo_row(state, RepoRowAction::Remove, &repository, None);
        }
        SetupDispatchEvent::RepoRowOpenPicker { repository } => {
            apply_repo_row(state, RepoRowAction::OpenPicker, &repository, None);
        }
        SetupDispatchEvent::RepoRowClosePicker => {
            state.repository_operations.set_picker(None);
        }
        SetupDispatchEvent::RepoRowMove {
            repository,
            project,
        } => apply_repo_row(
            state,
            RepoRowAction::Move,
            &repository,
            Some(&project),
        ),
        SetupDispatchEvent::RepoAddClone => apply_repo_add_clone(state),
        SetupDispatchEvent::RepoAddChooseFolder => {
            apply_repo_add_choose_folder(state, effects);
        }
        SetupDispatchEvent::RepoAddRetryClone { row } => {
            apply_repo_add_retry_clone(state, &row);
        }
    }
}

fn setup_meta_from(
    contributions: &[(SetupStep, SetupView)],
) -> Vec<PluginSetupStep> {
    contributions
        .iter()
        .map(|(step, view)| PluginSetupStep {
            step: *step,
            title: view.title.clone(),
            at: view.at,
            disabled: view.disabled.is_some(),
        })
        .collect()
}

fn duplicate_repo_names(ws: &HeadlessWorkspace) -> BTreeSet<&str> {
    let mut seen = BTreeSet::new();
    let mut duplicates = BTreeSet::new();
    for repo in ws.setup.repos.iter().filter(|repo| repo.available) {
        if !seen.insert(repo.name.as_str()) {
            duplicates.insert(repo.name.as_str());
        }
    }
    duplicates
}

fn apply_setup_select(
    state: &mut RuneShellState,
    target_package: &str,
    target_step: &str,
) {
    let Route::Setup(current) = state.with_workspace(|ws| ws.route().clone())
    else {
        return;
    };
    let contributions = plugin_setup_steps(state);
    let active_is_model = contributions
        .iter()
        .find(|(step, _)| *step == current)
        .is_some_and(|(_, view)| view.at == SetupAt::Model);
    if !active_is_model {
        return;
    }
    let Some(chosen) = contributions.iter().find_map(|(step, view)| {
        (view.at == SetupAt::Model
            && view.disabled.is_none()
            && matches!(
                *step,
                SetupStep::Plugin { plugin, step: id }
                    if plugin == target_package && id == target_step
            ))
        .then_some(*step)
    }) else {
        return;
    };
    let meta = setup_meta_from(&contributions);
    state.update_workspace(|ws| ((), ws.select_setup_step(chosen, &meta)));
}

fn apply_setup_skip(state: &mut RuneShellState) {
    let Route::Setup(current @ SetupStep::Plugin { plugin, .. }) =
        state.with_workspace(|ws| ws.route().clone())
    else {
        return;
    };
    let contributions = plugin_setup_steps(state);
    let can_skip = contributions
        .iter()
        .find(|(step, view)| *step == current && view.disabled.is_none())
        .is_none_or(|(_, view)| !view.required);
    if !can_skip {
        return;
    }
    let meta = setup_meta_from(&contributions);
    state.update_workspace(|ws| ((), ws.skip_plugin_setup_step(plugin, &meta)));
}

fn apply_setup_repos_toggle(state: &mut RuneShellState, row: &str) {
    let target = state.with_workspace(|ws| {
        if ws.route() != &Route::Setup(SetupStep::Repos)
            || !ws.project_add_clones.is_empty()
        {
            return None;
        }
        let filter = state
            .synced_edit(crate::SyncedField::SetupRepoFilter)
            .text();
        let (choices, _) = ws.setup.shown(filter, state.repos_expanded);
        let duplicates = duplicate_repo_names(ws);
        choices.into_iter().find_map(|entry| {
            let name = capped(&entry.name, 128);
            if name.trim().is_empty()
                || entry.available && duplicates.contains(entry.name.as_str())
            {
                return None;
            }
            (digest(entry.identity()) == row).then(|| {
                (entry.name.clone(), entry.identity().1.map(str::to_owned))
            })
        })
    });
    if let Some((name, remote)) = target {
        state.update_workspace(|ws| {
            ws.setup.toggle_identity(&name, remote.as_deref());
            ((), Vec::new())
        });
    }
}

fn apply_setup_repos_retry(state: &mut RuneShellState) {
    let can_retry = state.with_workspace(|ws| {
        if ws.route() != &Route::Setup(SetupStep::Repos)
            || !ws.project_add_clones.is_empty()
        {
            return false;
        }
        let total = ws.setup.repos.iter().filter(|r| r.available).count();
        matches!(ws.setup.repos_state, ReposState::Failed(_))
            || (matches!(ws.setup.repos_state, ReposState::Ready) && total == 0)
    });
    if can_retry {
        state.update_workspace(|ws| ((), vec![ws.retry_repos()]));
    }
}

fn apply_setup_repos_submit(state: &mut RuneShellState) {
    let can_submit = state.with_workspace(|ws| {
        if ws.route() != &Route::Setup(SetupStep::Repos)
            || !ws.project_add_clones.is_empty()
        {
            return false;
        }
        let name = state
            .synced_edit(crate::SyncedField::SetupProjectName)
            .text()
            .trim();
        let selected: Vec<_> = ws.setup.selected().collect();
        let show_project_name = matches!(ws.adding_to, AddTo::New(_));
        let into = match &ws.adding_to {
            AddTo::New(saved) => {
                let typed = if name.is_empty() { saved.trim() } else { name };
                (!typed.is_empty()).then(|| AddTo::New(typed.into()))
            }
            _ => ws.adding_into(),
        };
        let duplicates = duplicate_repo_names(ws);
        into.is_some()
            && (!selected.is_empty() || show_project_name)
            && selected.iter().all(|repo| {
                repo.available && !duplicates.contains(repo.name.as_str())
            })
    });
    if !can_submit {
        return;
    }
    let steps = plugin_setup_meta(state);
    let typed = state
        .synced_edit(crate::SyncedField::SetupProjectName)
        .text()
        .to_owned();
    state.update_workspace(|ws| {
        if !typed.trim().is_empty() {
            ws.set_project_name(&typed);
        }
        ((), ws.clone_selected(&steps))
    });
}

fn apply_setup_ready_retry(state: &mut RuneShellState, row: &str) {
    let target = state.with_workspace(|ws| {
        if ws.route() != &Route::Setup(SetupStep::Ready) {
            return None;
        }
        let into = ws.adding_into().unwrap_or_else(|| ws.adding_to.clone());
        ws.setup.clones.iter().find_map(|clone| {
            let id = digest((&into, state.setup_revision, &clone.name));
            (id == row && matches!(clone.state, CloneState::Failed(_)))
                .then(|| clone.name.clone())
        })
    });
    if let Some(name) = target {
        state.update_workspace(|ws| {
            ((), ws.retry_clone(&name).into_iter().collect())
        });
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
struct RawPhonesData {
    #[serde(default)]
    allowed: bool,
    #[serde(default)]
    addresses: Vec<RawLocalAddress>,
    #[serde(default)]
    listening: Option<String>,
    #[serde(default)]
    paired: Vec<RawPaired>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawLocalAddress {
    ip: String,
}

#[derive(Debug, Clone, Deserialize)]
struct RawPaired {
    id: String,
    paired_at: String,
}

fn format_when(stamp: &str) -> String {
    stamp
        .get(..16)
        .map_or_else(|| stamp.to_owned(), |minute| minute.replace('T', " "))
}

fn live_phones_data(state: &RuneShellState) -> Option<RawPhonesData> {
    if !is_desktop_local(state, false) {
        return None;
    }
    state.with_workspace(|ws| {
        let Route::Plugin { plugin, page, .. } = ws.route() else {
            return None;
        };
        if plugin != PHONES_PLUGIN || page != PHONES_PAGE {
            return None;
        }
        Some(catalog_plugin_data(ws, PHONES_PLUGIN).unwrap_or_default())
    })
}

fn apply_phones_listen_on(state: &mut RuneShellState, id: &str) {
    let Some(raw) = live_phones_data(state) else {
        return;
    };
    if !raw.allowed {
        return;
    }
    let chosen = raw
        .listening
        .as_deref()
        .and_then(|address| address.rsplit_once(':'))
        .map(|(host, _)| host);
    let ip = raw
        .addresses
        .into_iter()
        .take(MAX_ADDRESSES)
        .find_map(|addr| {
            (digest(("phones-address", &addr.ip)) == id
                && chosen != Some(addr.ip.as_str()))
            .then_some(addr.ip)
        });
    if let Some(ip) = ip {
        emit_plugin_act(
            state,
            PHONES_PLUGIN,
            json!({ "act": "listen-on", "ip": ip }),
        );
    }
}

fn apply_phones_revoke(state: &mut RuneShellState, id: &str, paired_at: &str) {
    let Some(raw) = live_phones_data(state) else {
        return;
    };
    let device_id = raw.paired.into_iter().take(MAX_PAIRED).find_map(|dev| {
        (digest(("phones-device", &dev.id)) == id
            && capped(&format_when(&dev.paired_at), 64) == paired_at)
            .then_some(dev.id)
    });
    if let Some(device_id) = device_id {
        emit_plugin_act(
            state,
            PHONES_PLUGIN,
            json!({ "act": "revoke", "id": device_id }),
        );
    }
}

#[derive(Copy, Clone)]
enum RepoRowAction {
    Toggle,
    Update,
    Remove,
    OpenPicker,
    Move,
}

fn apply_repo_row(
    state: &mut RuneShellState,
    action: RepoRowAction,
    repository: &str,
    destination: Option<&str>,
) {
    let resolved = state.with_workspace(|workspace| {
        let catalog = &workspace.synced.catalog;
        if workspace.route() != &Route::Repositories {
            return None;
        }
        let repo = catalog
            .listed()
            .find(|repo| repo.id.0.as_str() == repository)?;
        let operations = &state.repository_operations;
        let picker = operations.picker()
            == Some(&(repo.id.clone(), repo.project.clone()));
        let selected = state.repo_row_menu.as_ref() == Some(&repo.id);
        let ready = selected && operations.pending(catalog, repo).is_none();
        let allowed = match action {
            RepoRowAction::Toggle => operations.picker().is_none(),
            RepoRowAction::Update | RepoRowAction::Remove => ready && !picker,
            RepoRowAction::OpenPicker => {
                ready
                    && !picker
                    && catalog
                        .listed_projects()
                        .any(|project| project.id != repo.project)
            }
            RepoRowAction::Move => {
                ready
                    && picker
                    && destination.is_some_and(|project| {
                        catalog.listed_projects().any(|dest| {
                            dest.id.as_str() == project
                                && dest.id != repo.project
                        })
                    })
            }
        };
        allowed
            .then(|| (repo.id.clone(), repo.project.clone(), repo.name.clone()))
    });
    let Some((id, owner, repo)) = resolved else {
        return;
    };
    let operations = &mut state.repository_operations;
    match action {
        RepoRowAction::Toggle => {
            state.repo_row_menu =
                (state.repo_row_menu.as_ref() != Some(&id)).then_some(id);
        }
        RepoRowAction::OpenPicker => operations.set_picker(Some((id, owner))),
        RepoRowAction::Update => {
            let scope = operations.begin(id, owner, "Updating…");
            state
                .pending_workspace_events
                .push(WorkspaceEvent::UpdateRepo {
                    repo,
                    scope: Some(scope),
                });
        }
        RepoRowAction::Remove => {
            let scope = operations.begin(id, owner, "Removing…");
            state
                .pending_workspace_events
                .push(WorkspaceEvent::RemoveRepo {
                    repo,
                    scope: Some(scope),
                });
        }
        RepoRowAction::Move => {
            let Some(project) = destination else {
                return;
            };
            operations.set_picker(None);
            let scope = operations.begin(id, owner, "Moving…");
            state
                .pending_workspace_events
                .push(WorkspaceEvent::MoveRepo {
                    repo,
                    project: project.into(),
                    scope: Some(scope),
                });
        }
    }
}

fn apply_repo_add_clone(state: &mut RuneShellState) {
    let Some(project) = state.with_workspace(|ws| {
        if ws.route() != &Route::Repositories {
            return None;
        }
        Some(
            ws.project
                .as_ref()
                .filter(|id| ws.synced.catalog.is_listed_project(id))
                .cloned(),
        )
    }) else {
        return;
    };
    let steps = plugin_setup_meta(state);
    state.update_workspace(|ws| {
        let events = match project {
            Some(project) => ws.pick_project_repos_scoped(project, &steps),
            None => ws.new_project(&steps),
        };
        ((), events)
    });
}

fn apply_repo_add_choose_folder(
    state: &mut RuneShellState,
    effects: &mut Vec<ShellEffect>,
) {
    if !repository_add::supports_folder(state) || repository_add::pending(state)
    {
        return;
    }
    let project = state.with_workspace(|ws| {
        if ws.route() != &Route::Repositories {
            return None;
        }
        ws.project
            .as_ref()
            .filter(|id| ws.synced.catalog.is_listed_project(id))
            .cloned()
    });
    if let Some(project) = project
        && let Some(effect) = repository_add::choose_folder(state, project)
    {
        effects.push(effect);
    }
}

fn apply_repo_add_retry_clone(state: &mut RuneShellState, row: &str) {
    let target = state.with_workspace(|ws| {
        if ws.route() != &Route::Setup(SetupStep::Repos)
            || !ws.scoped_project_clones()
            || ws.project_add_clones.is_empty()
        {
            return None;
        }
        let AddTo::Project(project) = &ws.adding_to else {
            return None;
        };
        if !ws.synced.catalog.is_listed_project(project) {
            return None;
        }
        ws.project_add_clones.iter().find_map(|clone| {
            (digest(&clone.name) == row
                && matches!(clone.state, CloneState::Failed(_)))
            .then(|| clone.name.clone())
        })
    });
    if let Some(name) = target {
        state.update_workspace(|ws| {
            ((), ws.retry_clone(&name).into_iter().collect())
        });
    }
}

/// Starts the first run in the project being set up (issue #109): at
/// once when it is cloned, else once it is; the task stays typed while
/// it waits.
pub(crate) fn submit_first_run(state: &mut RuneShellState) {
    let prompt = state
        .synced_edit(crate::SyncedField::SetupFirstTask)
        .text()
        .to_owned();
    let model = state.active_model_choice();
    let now = heiko_ui_state::class_a::now_nanos();
    state.update_workspace(|ws| ((), ws.start_first_run(prompt, model, now)));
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
    state.pair_code_mut().clear();
    state.update_workspace(|ws| {
        let event = ws
            .pairing
            .leave()
            .then_some(WorkspaceEvent::Pair(PairRequest::Cancel));
        ((), event.into_iter().collect())
    });
}
