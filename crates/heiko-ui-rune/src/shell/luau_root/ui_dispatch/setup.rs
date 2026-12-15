//! Direct Luau dispatch handlers for Setup, Pairing, Phones, and Repositories screens.

use std::collections::BTreeSet;

use heiko_ui_plugin::points::SetupAt;
use heiko_ui_state::{
    pairing::{PairStep, Progress as PairProgress},
    route::Route,
    setup::{CloneState, ReposState, SetupStep},
    workspace::{
        AddTo,
        RepoOperation,
        WorkspaceEvent,
        headless::PluginSetupStep,
    },
};
use rune::Tx;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    RuneShellState,
    pairing_controls,
    plugins::{plugin_setup_meta, plugin_setup_steps},
    setup_controls,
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

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum SetupDispatchEvent {
    SetupStart,
    SetupSelect { package: String, step: String },
    SetupSkip,
    SetupCancel,
    SetupReposToggle { row: String },
    SetupReposRetry,
    SetupReposMore,
    SetupReposSubmit,
    SetupReposSkip,
    SetupReadyStart,
    SetupReadySkip,
    SetupReadyRetry { row: String },
    PairFlowScan,
    PairFlowAddress,
    PairFlowBack,
    PairFlowCancel,
    PairFlowDone,
    PhonesSetAllowed { allowed: bool },
    PhonesListenOn { id: String },
    PhonesRevoke { id: String, paired_at: String },
    RepoRowToggle { repository: String },
    RepoRowUpdate { repository: String },
    RepoRowRemove { repository: String },
    RepoRowOpenPicker { repository: String },
    RepoRowClosePicker { repository: String },
    RepoRowMove { repository: String, project: String },
    RepoAddClone,
    RepoAddChooseFolder,
    RepoAddRetryClone { row: String },
}

pub(super) fn try_apply(
    state: &mut RuneShellState,
    tx: Option<&mut Tx>,
    value: &Value,
) -> bool {
    let Ok(event) = serde_json::from_value::<SetupDispatchEvent>(value.clone())
    else {
        return false;
    };
    match event {
        SetupDispatchEvent::SetupStart => apply_setup_start(state),
        SetupDispatchEvent::SetupSelect { package, step } => {
            apply_setup_select(state, &package, &step)
        }
        SetupDispatchEvent::SetupSkip => apply_setup_skip(state),
        SetupDispatchEvent::SetupCancel => apply_setup_cancel(state),
        SetupDispatchEvent::SetupReposToggle { row } => {
            apply_setup_repos_toggle(state, &row)
        }
        SetupDispatchEvent::SetupReposRetry => apply_setup_repos_retry(state),
        SetupDispatchEvent::SetupReposMore => apply_setup_repos_more(state),
        SetupDispatchEvent::SetupReposSubmit => apply_setup_repos_submit(state),
        SetupDispatchEvent::SetupReposSkip => apply_setup_repos_skip(state),
        SetupDispatchEvent::SetupReadyStart => apply_setup_ready_start(state),
        SetupDispatchEvent::SetupReadySkip => apply_setup_ready_skip(state),
        SetupDispatchEvent::SetupReadyRetry { row } => {
            apply_setup_ready_retry(state, &row)
        }
        SetupDispatchEvent::PairFlowScan => apply_pair_flow_scan(state),
        SetupDispatchEvent::PairFlowAddress => apply_pair_flow_address(state),
        SetupDispatchEvent::PairFlowBack => apply_pair_flow_back(state),
        SetupDispatchEvent::PairFlowCancel => apply_pair_flow_cancel(state),
        SetupDispatchEvent::PairFlowDone => apply_pair_flow_done(state),
        SetupDispatchEvent::PhonesSetAllowed { allowed } => {
            apply_phones_set_allowed(state, allowed)
        }
        SetupDispatchEvent::PhonesListenOn { id } => {
            apply_phones_listen_on(state, &id)
        }
        SetupDispatchEvent::PhonesRevoke { id, paired_at } => {
            apply_phones_revoke(state, &id, &paired_at)
        }
        SetupDispatchEvent::RepoRowToggle { repository } => {
            apply_repo_row(state, RepoRowAction::Toggle, &repository, None)
        }
        SetupDispatchEvent::RepoRowUpdate { repository } => {
            apply_repo_row(state, RepoRowAction::Update, &repository, None)
        }
        SetupDispatchEvent::RepoRowRemove { repository } => {
            apply_repo_row(state, RepoRowAction::Remove, &repository, None)
        }
        SetupDispatchEvent::RepoRowOpenPicker { repository } => {
            apply_repo_row(state, RepoRowAction::OpenPicker, &repository, None)
        }
        SetupDispatchEvent::RepoRowClosePicker { repository } => {
            apply_repo_row(state, RepoRowAction::ClosePicker, &repository, None)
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
            apply_repo_add_choose_folder(state, tx)
        }
        SetupDispatchEvent::RepoAddRetryClone { row } => {
            apply_repo_add_retry_clone(state, &row)
        }
    }
    true
}

fn apply_setup_start(state: &mut RuneShellState) {
    let route = state.with_workspace(|ws| ws.route().clone());
    if route != Route::Setup(SetupStep::Welcome) {
        return;
    }
    let meta = plugin_setup_meta(state);
    state.update_workspace(|ws| ((), ws.start_setup_steps(&meta)));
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
    let chosen = contributions.iter().find_map(|(step, view)| {
        if view.at == SetupAt::Model
            && view.disabled.is_none()
            && let SetupStep::Plugin { plugin, step: id } = *step
            && plugin == target_package
            && id == target_step
        {
            Some(*step)
        } else {
            None
        }
    });
    let Some(chosen) = chosen else {
        return;
    };
    let meta = contributions
        .iter()
        .map(|(step, view)| PluginSetupStep {
            step: *step,
            title: view.title.clone(),
            at: view.at,
            disabled: view.disabled.is_some(),
        })
        .collect::<Vec<_>>();
    state.update_workspace(|ws| ((), ws.select_setup_step(chosen, &meta)));
}

fn apply_setup_skip(state: &mut RuneShellState) {
    let Route::Setup(current @ SetupStep::Plugin { plugin, .. }) =
        state.with_workspace(|ws| ws.route().clone())
    else {
        return;
    };
    let contributions = plugin_setup_steps(state);
    let provider = contributions
        .iter()
        .find(|(step, view)| *step == current && view.disabled.is_none())
        .map(|(_, view)| view);
    let can_skip = match provider {
        None => true,
        Some(view) => !view.required,
    };
    if !can_skip {
        return;
    }
    let meta = contributions
        .iter()
        .map(|(step, view)| PluginSetupStep {
            step: *step,
            title: view.title.clone(),
            at: view.at,
            disabled: view.disabled.is_some(),
        })
        .collect::<Vec<_>>();
    state.update_workspace(|ws| ((), ws.skip_plugin_setup_step(plugin, &meta)));
}

fn apply_setup_cancel(state: &mut RuneShellState) {
    let can_cancel = state.with_workspace(|ws| {
        matches!(ws.route(), Route::Setup(_)) && ws.setup_goal.is_some()
    });
    if !can_cancel {
        return;
    }
    state.update_workspace(|ws| ((), ws.leave_setup()));
}

fn apply_setup_repos_toggle(state: &mut RuneShellState, row: &str) {
    let target = state.with_workspace(|ws| {
        if ws.route() != &Route::Setup(SetupStep::Repos)
            || !ws.project_add_clones.is_empty()
        {
            return None;
        }
        let filter = state.setup_repo_filter.text();
        let (choices, _) = ws.setup.shown(filter, state.repos_expanded);
        let mut seen_names = BTreeSet::new();
        let mut duplicates = BTreeSet::new();
        for repo in ws.setup.repos.iter().filter(|repo| repo.available) {
            if !seen_names.insert(repo.name.as_str()) {
                duplicates.insert(repo.name.as_str());
            }
        }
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
    let Some((name, remote)) = target else {
        return;
    };
    state.update_workspace(|ws| {
        ws.setup.toggle_identity(&name, remote.as_deref());
        ((), Vec::new())
    });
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
    if !can_retry {
        return;
    }
    state.update_workspace(|ws| ((), vec![ws.retry_repos()]));
}

fn apply_setup_repos_more(state: &mut RuneShellState) {
    let can_more = state.with_workspace(|ws| {
        if ws.route() != &Route::Setup(SetupStep::Repos)
            || !ws.project_add_clones.is_empty()
        {
            return false;
        }
        if state.repos_expanded {
            return true;
        }
        let filter = state.setup_repo_filter.text();
        let (_, hidden) = ws.setup.shown(filter, false);
        hidden > 0
    });
    if can_more {
        state.repos_expanded = !state.repos_expanded;
    }
}

fn apply_setup_repos_submit(state: &mut RuneShellState) {
    let can_submit = state.with_workspace(|ws| {
        if ws.route() != &Route::Setup(SetupStep::Repos)
            || !ws.project_add_clones.is_empty()
        {
            return false;
        }
        let name = state.setup_project_name.text().trim();
        let selected = ws.setup.selected().collect::<Vec<_>>();
        let unavailable_selected =
            selected.iter().filter(|repo| !repo.available).count();
        let show_project_name = matches!(ws.adding_to, AddTo::New(_));
        let into = match &ws.adding_to {
            AddTo::New(saved) => {
                let typed = if name.is_empty() { saved.trim() } else { name };
                (!typed.is_empty()).then(|| AddTo::New(typed.into()))
            }
            _ => ws.adding_into(),
        };
        let destination_valid = into.is_some()
            && unavailable_selected == 0
            && (!selected.is_empty() || show_project_name);
        let mut seen_names = BTreeSet::new();
        let mut duplicates = BTreeSet::new();
        for repo in ws.setup.repos.iter().filter(|repo| repo.available) {
            if !seen_names.insert(repo.name.as_str()) {
                duplicates.insert(repo.name.as_str());
            }
        }
        destination_valid
            && !selected
                .iter()
                .any(|repo| duplicates.contains(repo.name.as_str()))
    });
    if !can_submit {
        return;
    }
    let steps = plugin_setup_meta(state);
    let typed = state.setup_project_name.text().to_owned();
    state.update_workspace(|ws| {
        if !typed.trim().is_empty() {
            ws.set_project_name(&typed);
        }
        ((), ws.clone_selected(&steps))
    });
}

fn apply_setup_repos_skip(state: &mut RuneShellState) {
    let can_skip = state.with_workspace(|ws| {
        ws.route() == &Route::Setup(SetupStep::Repos)
            && ws.project_add_clones.is_empty()
            && !matches!(ws.adding_to, AddTo::Project(_))
    });
    if !can_skip {
        return;
    }
    let steps = plugin_setup_meta(state);
    state.update_workspace(|ws| ((), ws.skip_repos(&steps)));
}

fn apply_setup_ready_start(state: &mut RuneShellState) {
    let on_ready = state
        .with_workspace(|ws| ws.route() == &Route::Setup(SetupStep::Ready));
    if !on_ready || state.setup_first_task.text().trim().is_empty() {
        return;
    }
    setup_controls::submit_first_run(state);
}

fn apply_setup_ready_skip(state: &mut RuneShellState) {
    let on_ready = state
        .with_workspace(|ws| ws.route() == &Route::Setup(SetupStep::Ready));
    if !on_ready {
        return;
    }
    state.update_workspace(|ws| ((), ws.finish_setup()));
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

fn apply_pair_flow_scan(state: &mut RuneShellState) {
    let allowed = state
        .with_workspace(|ws| ws.route() == &Route::Pair(PairStep::Welcome));
    if allowed {
        pairing_controls::start_scan(state);
    }
}

fn apply_pair_flow_address(state: &mut RuneShellState) {
    let allowed = state.with_workspace(|ws| {
        matches!(
            ws.route(),
            Route::Pair(
                PairStep::Welcome | PairStep::Scan | PairStep::Unreachable
            )
        )
    });
    if allowed {
        pairing_controls::enter_address(state);
    }
}

fn apply_pair_flow_back(state: &mut RuneShellState) {
    let allowed = state.with_workspace(|ws| match ws.route() {
        Route::Pair(PairStep::Scan) => true,
        Route::Pair(PairStep::Address) => {
            !matches!(ws.pairing.progress(), PairProgress::Compare { .. })
        }
        _ => false,
    });
    if allowed {
        state.navigate_workspace(Route::Pair(PairStep::Welcome));
    }
}

fn apply_pair_flow_cancel(state: &mut RuneShellState) {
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
        pairing_controls::cancel_pairing(state);
    }
}

fn apply_pair_flow_done(state: &mut RuneShellState) {
    let allowed =
        state.with_workspace(|ws| ws.route() == &Route::Pair(PairStep::Paired));
    if allowed {
        state.navigate_workspace(Route::inbox());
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

fn apply_phones_set_allowed(state: &mut RuneShellState, allowed: bool) {
    let Some(raw) = live_phones_data(state) else {
        return;
    };
    if raw.allowed == allowed {
        return;
    }
    emit_plugin_act(
        state,
        PHONES_PLUGIN,
        json!({ "act": "allow", "allow": allowed }),
    );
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
    ClosePicker,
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
            RepoRowAction::ClosePicker => selected && picker,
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
    let (label, build_event): (
        &'static str,
        fn(String, RepoOperation) -> WorkspaceEvent,
    ) = match action {
        RepoRowAction::Toggle => {
            state.repo_row_menu =
                (state.repo_row_menu.as_ref() != Some(&id)).then_some(id);
            return;
        }
        RepoRowAction::OpenPicker => {
            operations.set_picker(Some((id, owner)));
            return;
        }
        RepoRowAction::ClosePicker => {
            operations.set_picker(None);
            return;
        }
        RepoRowAction::Update => {
            ("Updating…", |repo, scope| WorkspaceEvent::UpdateRepo {
                repo,
                scope: Some(scope),
            })
        }
        RepoRowAction::Remove => {
            ("Removing…", |repo, scope| WorkspaceEvent::RemoveRepo {
                repo,
                scope: Some(scope),
            })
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
            return;
        }
    };
    let scope = operations.begin(id, owner, label);
    state
        .pending_workspace_events
        .push(build_event(repo, scope));
}

fn apply_repo_add_clone(state: &mut RuneShellState) {
    let project = state.with_workspace(|ws| {
        if ws.route() != &Route::Repositories {
            return None;
        }
        let catalog = &ws.synced.catalog;
        Some(
            ws.project
                .as_ref()
                .filter(|id| catalog.is_listed_project(id))
                .cloned(),
        )
    });
    let Some(project) = project else {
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
    tx: Option<&mut Tx>,
) {
    let Some(tx) = tx else {
        return;
    };
    if !repository_add::supports_folder(state) || repository_add::pending(state)
    {
        return;
    }
    let project = state.with_workspace(|ws| {
        if ws.route() != &Route::Repositories {
            return None;
        }
        let catalog = &ws.synced.catalog;
        ws.project
            .as_ref()
            .filter(|id| catalog.is_listed_project(id))
            .cloned()
    });
    if let Some(project) = project {
        repository_add::choose_folder(state, tx, project);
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
