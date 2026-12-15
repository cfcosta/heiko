//! Direct Luau bridge state for Setup, Pairing, Phones, Repositories, and Settings screens.

use std::collections::BTreeSet;

use heiko_agent::event::StopReason;
use heiko_ui_plugin::{ENTRY, points::SetupAt};
use heiko_ui_state::{
    attention::Attention,
    catalog::Repo,
    client_navigation::NavigationSnapshot,
    pairing::{PairStep, Progress as PairProgress},
    route::{PROJECT_PARAM, Route},
    setup::{CloneState, ReposState, SetupStep, Stage},
    view::{Item, Origin, RunStatus, RunView},
    workspace::{
        AddTo,
        headless::{HeadlessWorkspace, PluginSetupStep, run_attention},
    },
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::{
    RuneShellState,
    plugin_page::local_plugin_page,
    plugins::plugin_setup_steps,
    setup_controls::{first_run_wait_text, provider_name},
    shell::luau_root::{
        canonical_digest as digest,
        display_capped as capped,
        plugin_helpers::{catalog_plugin_data, is_desktop_local},
        repository_add,
    },
};

const PHONES_PLUGIN: &str = "heiko-phones";
const PHONES_PAGE: &str = "phones";
const MAX_ADDRESSES: usize = 64;
const MAX_PAIRED: usize = 256;
const SETUP_PROVIDER_SLOT: &str = "native/setup-provider";
const SETTINGS_SLOT: &str = "native/plugin-settings";

pub(super) fn populate(
    state: &RuneShellState,
    navigation: &NavigationSnapshot,
    map: &mut Map<String, Value>,
) {
    let project = navigation.project.as_deref();
    let route = state.with_workspace(|ws| ws.route().clone());

    if let Some(setup) = capture_setup(state, &route) {
        map.insert("setup".into(), setup);
    }
    if let Some(setup_repos) =
        state.with_workspace(|ws| capture_setup_repos(state, ws))
    {
        map.insert("setup_repos".into(), setup_repos);
    }
    if let Some(setup_ready) = capture_setup_ready(state, &route) {
        map.insert("setup_ready".into(), setup_ready);
    }
    if let Some(pair_flow) = capture_pair_flow(state) {
        map.insert("pair_flow".into(), pair_flow);
    }
    if let Some(phones) =
        state.with_workspace(|ws| capture_phones_management(state, ws))
    {
        map.insert("phones_management".into(), phones);
    }
    if let Some(repo_rows) =
        state.with_workspace(|ws| capture_repository_rows(state, ws))
    {
        map.insert("repository_rows".into(), repo_rows);
    }
    if let Some(repo_add) =
        state.with_workspace(|ws| capture_repository_add(state, ws))
    {
        map.insert("repository_add".into(), repo_add);
    }
    if let Some(settings) = capture_settings(state, &route, project) {
        map.insert("settings".into(), settings);
    }
}

fn step_json(step: SetupStep) -> Value {
    match step {
        SetupStep::Welcome => json!({ "kind": "welcome" }),
        SetupStep::Repos => json!({ "kind": "repos" }),
        SetupStep::Ready => json!({ "kind": "ready" }),
        SetupStep::Plugin { plugin, step } => json!({
            "kind": "plugin",
            "package": plugin,
            "step": step,
        }),
    }
}

fn capture_setup(state: &RuneShellState, route: &Route) -> Option<Value> {
    let Route::Setup(current) = *route else {
        return None;
    };
    let contributions = plugin_setup_steps(state);
    let meta = contributions
        .iter()
        .map(|(step, view)| PluginSetupStep {
            step: *step,
            title: view.title.clone(),
            at: view.at,
            disabled: view.disabled.is_some(),
        })
        .collect::<Vec<_>>();
    let stages = Stage::all(
        meta.iter()
            .map(|entry| (entry.step, entry.title.clone(), entry.at)),
    );
    let active = contributions
        .iter()
        .find(|(step, _)| *step == current)
        .map(|(_, view)| view);
    let providers = if active.is_some_and(|view| view.at == SetupAt::Model) {
        contributions
            .iter()
            .filter(|(_, view)| view.at == SetupAt::Model)
            .map(|(step, view)| {
                let mut obj = Map::new();
                obj.insert("step".into(), step_json(*step));
                obj.insert("label".into(), json!(provider_name(view)));
                if let Some(disabled) = &view.disabled {
                    obj.insert("disabled".into(), json!(disabled));
                }
                Value::Object(obj)
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let provider = contributions.into_iter().find_map(|(step, view)| {
        (step == current && view.disabled.is_none()).then_some(view)
    });
    let skip = match (&current, &provider) {
        (SetupStep::Plugin { .. }, None) => Some("Continue"),
        (SetupStep::Plugin { .. }, Some(view)) if !view.required => {
            Some("Skip for now")
        }
        _ => None,
    };
    let cancel = state.with_workspace(|ws| {
        ws.setup_goal.map(|_| {
            if ws.project_add_clones.is_empty() {
                "Cancel"
            } else {
                "Back to app"
            }
        })
    });
    let active_stage = current.stage(&stages).map(|index| index + 1);
    let stage_names = stages
        .into_iter()
        .map(|stage| stage.name)
        .collect::<Vec<_>>();
    let mut obj = Map::new();
    obj.insert("current".into(), step_json(current));
    obj.insert("revision".into(), json!(state.setup_revision.to_string()));
    if let Some(idx) = active_stage {
        obj.insert("active_stage".into(), json!(idx));
    }
    obj.insert("stages".into(), json!(stage_names));
    obj.insert("providers".into(), Value::Array(providers));
    if let Some(label) = cancel {
        obj.insert("cancel".into(), json!(label));
    }
    if let Some(label) = skip {
        obj.insert("skip".into(), json!(label));
    }
    if provider.is_some() {
        obj.insert("slot".into(), json!(SETUP_PROVIDER_SLOT));
    }
    Some(Value::Object(obj))
}

fn capture_setup_repos(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
) -> Option<Value> {
    if workspace.route() != &Route::Setup(SetupStep::Repos)
        || !workspace.project_add_clones.is_empty()
    {
        return None;
    }
    let filter = state.setup_repo_filter.text();
    let name = state.setup_project_name.text().trim();
    let (choices, hidden) = workspace.setup.shown(filter, state.repos_expanded);
    let selected = workspace.setup.selected().collect::<Vec<_>>();
    let total = workspace
        .setup
        .repos
        .iter()
        .filter(|repo| repo.available)
        .count();
    let unavailable_selected =
        selected.iter().filter(|repo| !repo.available).count();
    let show_project_name = matches!(workspace.adding_to, AddTo::New(_));
    let into = match &workspace.adding_to {
        AddTo::New(saved) => {
            let typed = if name.is_empty() { saved.trim() } else { name };
            (!typed.is_empty()).then(|| AddTo::New(typed.into()))
        }
        _ => workspace.adding_into(),
    };
    let destination_valid = into.is_some()
        && unavailable_selected == 0
        && (!selected.is_empty() || show_project_name);
    let can_skip = !matches!(workspace.adding_to, AddTo::Project(_));
    let title = match &workspace.adding_to {
        AddTo::New(_) => "New project".to_owned(),
        AddTo::Project(project) if workspace.scoped_project_clones() => {
            let catalog = &workspace.synced.catalog;
            match catalog
                .project(project)
                .filter(|_| catalog.is_listed_project(project))
            {
                Some(project) => format!(
                    "Add a repository to {}",
                    capped(&project.name, 100)
                ),
                None => {
                    "The destination project is no longer listed.".to_owned()
                }
            }
        }
        AddTo::Project(_) => "Add a repository".to_owned(),
        AddTo::Own => "Pick repositories".to_owned(),
    };
    let submit = match (&workspace.adding_to, selected.len()) {
        (AddTo::New(_), 0) => "Create project".into(),
        (AddTo::Project(_), 0) => "Add repositories".into(),
        (_, 0) => "Clone repositories".into(),
        (_, 1) => "Clone 1 repository".into(),
        (_, count) => format!("Clone {count} repositories"),
    };
    let fetch_state = match &workspace.setup.repos_state {
        ReposState::Idle => json!({ "kind": "idle" }),
        ReposState::Loading => json!({ "kind": "loading" }),
        ReposState::Ready if total == 0 => json!({ "kind": "empty" }),
        ReposState::Ready => json!({ "kind": "ready" }),
        ReposState::Failed(message) => json!({
            "kind": "failed",
            "message": capped(message, 180),
        }),
    };
    let mut seen_names = BTreeSet::new();
    let mut duplicates = BTreeSet::new();
    for repo in workspace.setup.repos.iter().filter(|repo| repo.available) {
        if !seen_names.insert(repo.name.as_str()) {
            duplicates.insert(repo.name.as_str());
        }
    }
    let can_submit = destination_valid
        && !selected
            .iter()
            .any(|repo| duplicates.contains(repo.name.as_str()));
    let mut seen_ids = BTreeSet::new();
    let mut row_ids = Vec::new();
    let mut rows = Vec::new();
    for entry in choices {
        let name = capped(&entry.name, 128);
        if name.trim().is_empty()
            || entry.available && duplicates.contains(entry.name.as_str())
        {
            continue;
        }
        let id = digest(entry.identity());
        if !seen_ids.insert(id.clone()) {
            continue;
        }
        row_ids.push(id.clone());
        rows.push(json!({
            "id": id,
            "name": name,
            "description": capped(&entry.description, 150),
            "branch": capped(&entry.branch, 64),
            "selected": entry.selected,
            "available": entry.available,
        }));
    }
    let more = if state.repos_expanded {
        Some("Show fewer".to_owned())
    } else {
        (hidden > 0).then(|| format!("Show {hidden} more"))
    };
    let revision = digest(&row_ids);
    let mut obj = Map::new();
    obj.insert("revision".into(), json!(revision));
    obj.insert("count".into(), json!(rows.len()));
    obj.insert("start".into(), json!(0));
    obj.insert("rows".into(), Value::Array(rows));
    obj.insert("total_repositories".into(), json!(total));
    obj.insert("selected".into(), json!(selected.len()));
    obj.insert("unavailable_selected".into(), json!(unavailable_selected));
    obj.insert("title".into(), json!(title));
    obj.insert("show_project_name".into(), json!(show_project_name));
    obj.insert("state".into(), fetch_state);
    if let Some(label) = more {
        obj.insert("more".into(), json!(label));
    }
    obj.insert("submit".into(), json!(submit));
    obj.insert("can_submit".into(), json!(can_submit));
    obj.insert("can_skip".into(), json!(can_skip));
    Some(Value::Object(obj))
}

fn capture_setup_ready(state: &RuneShellState, route: &Route) -> Option<Value> {
    if route != &Route::Setup(SetupStep::Ready) {
        return None;
    }
    let model = state.active_model_choice();
    state.with_workspace(|workspace| {
        if workspace.route() != &Route::Setup(SetupStep::Ready) {
            return None;
        }
        let prompt = state.setup_first_task.text();
        let into = workspace
            .adding_into()
            .unwrap_or_else(|| workspace.adding_to.clone());
        let mut seen = BTreeSet::new();
        let mut clone_ids = Vec::new();
        let mut clones = Vec::new();
        for clone in &workspace.setup.clones {
            let id = digest((&into, state.setup_revision, &clone.name));
            if !seen.insert(id.clone()) {
                continue;
            }
            let phase = match &clone.state {
                CloneState::Ready => json!({ "kind": "ready" }),
                CloneState::Failed(message) => json!({
                    "kind": "failed",
                    "message": capped(message, 180),
                }),
                CloneState::Cloning { share, detail } => json!({
                    "kind": "progress",
                    "percent": (share.clamp(0.0, 1.0) * 100.0).round() as u8,
                    "detail": capped(detail, 100),
                }),
            };
            clone_ids.push(id.clone());
            clones.push(json!({
                "id": id,
                "name": capped(&clone.name, 128),
                "state": phase,
            }));
        }
        let clone_revision = digest(&clone_ids);
        let waiting = workspace
            .first_run_wait()
            .map(|wait| capped(&first_run_wait_text(wait), 220));
        let model_label = if workspace.synced.catalog.models.access.signed_in
            && !model.model.is_empty()
        {
            capped(&model.model, 128)
        } else {
            "no model yet".into()
        };
        let mut obj = Map::new();
        obj.insert("count".into(), json!(clones.len()));
        obj.insert("clone_revision".into(), json!(clone_revision));
        obj.insert("start".into(), json!(0));
        obj.insert("clones".into(), Value::Array(clones));
        obj.insert("model".into(), json!(model_label));
        if let Some(wait) = waiting {
            obj.insert("waiting".into(), json!(wait));
        }
        obj.insert("can_start".into(), json!(!prompt.trim().is_empty()));
        Some(Value::Object(obj))
    })
}

fn capture_pair_flow(state: &RuneShellState) -> Option<Value> {
    state.with_workspace(|ws| {
        let Route::Pair(step) = ws.route() else {
            return None;
        };
        let step_name = match step {
            PairStep::Welcome => "welcome",
            PairStep::Scan => "scan",
            PairStep::Address => "address",
            PairStep::Paired => "paired",
            PairStep::Unreachable => "unreachable",
        };
        let progress = ws.pairing.progress();
        let can_back = *step == PairStep::Scan
            || (*step == PairStep::Address
                && !matches!(progress, PairProgress::Compare { .. }));
        let can_cancel = *step == PairStep::Address
            && matches!(
                progress,
                PairProgress::Connecting { .. }
                    | PairProgress::Compare { .. }
                    | PairProgress::Pairing { .. }
            );
        Some(json!({
            "step": step_name,
            "has_native_controls": *step != PairStep::Welcome,
            "can_back": can_back,
            "can_cancel": can_cancel,
        }))
    })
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
    #[serde(default)]
    error: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawLocalAddress {
    ip: String,
    label: String,
}

#[derive(Debug, Clone, Deserialize)]
struct RawPaired {
    id: String,
    name: String,
    paired_at: String,
    #[serde(default)]
    last_seen: Option<String>,
}

fn format_when(stamp: &str) -> String {
    stamp
        .get(..16)
        .map_or_else(|| stamp.to_owned(), |minute| minute.replace('T', " "))
}

fn capture_phones_management(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
) -> Option<Value> {
    let Route::Plugin { plugin, page, .. } = workspace.route() else {
        return None;
    };
    if plugin != PHONES_PLUGIN
        || page != PHONES_PAGE
        || !is_desktop_local(state, false)
    {
        return None;
    }
    let raw: RawPhonesData =
        catalog_plugin_data(workspace, PHONES_PLUGIN).unwrap_or_default();
    let chosen = raw
        .listening
        .as_deref()
        .and_then(|address| address.rsplit_once(':'))
        .map(|(host, _)| host);

    let mut addresses = Vec::new();
    let mut seen_addrs = BTreeSet::new();
    for addr in raw.addresses.into_iter().take(MAX_ADDRESSES) {
        let id = digest(("phones-address", &addr.ip));
        if !seen_addrs.insert(id.clone()) {
            continue;
        }
        let active = chosen == Some(addr.ip.as_str());
        addresses.push(json!({
            "id": id,
            "label": capped(&addr.label, 80),
            "ip": capped(&addr.ip, 80),
            "active": active,
        }));
    }

    let mut paired = Vec::new();
    let mut seen_devices = BTreeSet::new();
    for device in raw.paired.into_iter().take(MAX_PAIRED) {
        let id = digest(("phones-device", &device.id));
        if !seen_devices.insert(id.clone()) {
            continue;
        }
        let mut row = Map::new();
        row.insert("id".into(), json!(id));
        row.insert("name".into(), json!(capped(&device.name, 120)));
        row.insert(
            "paired_at".into(),
            json!(capped(&format_when(&device.paired_at), 64)),
        );
        if let Some(seen) = device.last_seen.as_deref() {
            row.insert(
                "last_seen".into(),
                json!(capped(&format_when(seen), 64)),
            );
        }
        paired.push(Value::Object(row));
    }

    let mut obj = Map::new();
    obj.insert("allowed".into(), json!(raw.allowed));
    if let Some(listening) = raw.listening.as_deref() {
        obj.insert("listening".into(), json!(capped(listening, 120)));
    }
    if let Some(error) = raw.error.as_deref() {
        obj.insert("error".into(), json!(capped(error, 240)));
    }
    obj.insert("addresses".into(), Value::Array(addresses));
    obj.insert("paired".into(), Value::Array(paired));
    obj.insert("has_pairing_slot".into(), json!(raw.allowed));
    Some(Value::Object(obj))
}

fn capture_repository_rows(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
) -> Option<Value> {
    if workspace.route() != &Route::Repositories {
        return None;
    }
    let catalog = &workspace.synced.catalog;
    let operations = &state.repository_operations;
    let repos = catalog.listed().collect::<Vec<_>>();
    let active = state
        .repo_row_menu
        .as_ref()
        .and_then(|id| repos.iter().find(|repo| &repo.id == id).copied());
    let revision =
        digest(repos.iter().map(|repo| &repo.id).collect::<Vec<_>>());
    let build_row = |repo: &Repo| {
        let mut obj = Map::new();
        obj.insert("id".into(), json!(repo.id.0.to_string()));
        obj.insert("name".into(), json!(capped(&repo.name, 120)));
        obj.insert(
            "branch".into(),
            json!(capped(repo.trunk.as_deref().unwrap_or("main"), 120)),
        );
        obj.insert(
            "project".into(),
            json!(
                catalog
                    .project(&repo.project)
                    .map_or_else(String::new, |p| capped(&p.name, 120))
            ),
        );
        obj.insert("open_prs".into(), json!(repo.open_prs));
        obj.insert("runs".into(), Value::Array(repo_runs(workspace, repo)));
        obj.insert("unpushed".into(), json!(repo_unpushed(workspace, repo)));
        if let Some(pending) = operations.pending(catalog, repo) {
            obj.insert("pending".into(), json!(pending));
        }
        if let Some(error) = operations.error(repo) {
            obj.insert("error".into(), json!(error));
        }
        Value::Object(obj)
    };
    let mut can_move = false;
    let destinations = active.and_then(|repo| {
        let projects = catalog
            .listed_projects()
            .filter(|project| project.id != repo.project)
            .collect::<Vec<_>>();
        can_move = !projects.is_empty();
        if operations.picker() != Some(&(repo.id.clone(), repo.project.clone()))
        {
            return None;
        }
        let dest_revision = digest((
            &repo.id,
            projects
                .iter()
                .map(|project| &project.id)
                .collect::<Vec<_>>(),
        ));
        let dest_rows = projects
            .iter()
            .map(|project| {
                json!({
                    "id": project.id.to_string(),
                    "name": capped(&project.name, 120),
                })
            })
            .collect::<Vec<_>>();
        Some(json!({
            "revision": dest_revision,
            "count": dest_rows.len(),
            "start": 0,
            "projects": dest_rows,
        }))
    });
    let rows = repos.iter().map(|repo| build_row(repo)).collect::<Vec<_>>();
    let mut obj = Map::new();
    obj.insert("revision".into(), json!(revision));
    obj.insert("count".into(), json!(rows.len()));
    obj.insert("start".into(), json!(0));
    obj.insert("rows".into(), Value::Array(rows));
    if let Some(selected) = active {
        obj.insert("selected".into(), build_row(selected));
    }
    if let Some(dest) = destinations {
        obj.insert("destinations".into(), dest);
    }
    obj.insert("can_move".into(), json!(can_move));
    Some(Value::Object(obj))
}

fn repo_runs(workspace: &HeadlessWorkspace, repo: &Repo) -> Vec<Value> {
    workspace
        .synced
        .runs
        .iter()
        .filter(|run| {
            !workspace.synced.closed.contains(&run.id)
                && run.ending.is_none()
                && !matches!(run.origin, Origin::SubAgent { .. })
                && run.repos.contains(&repo.id)
                && run
                    .landings
                    .iter()
                    .find(|landing| landing.repo == repo.id)
                    .is_none_or(|landing| landing.landed.is_none())
        })
        .map(|run| {
            json!({
                "title": capped(&run.title, 80),
                "status": run_status_mark(run),
            })
        })
        .collect()
}

fn run_status_mark(run: &RunView) -> &'static str {
    match run_attention(run) {
        Attention::Working { .. } => "running",
        Attention::Asks { .. } => "waiting",
        Attention::ReadyToLand { .. } => "ready",
        Attention::WouldConflict { .. } | Attention::ConflictsOnMain { .. } => {
            "flagged"
        }
        Attention::Queued(_) => "held",
        Attention::Failed => "failed",
        Attention::Interrupted | Attention::Dropped => "stopped",
        Attention::Landed => "landed",
        Attention::Idle => match &run.status {
            RunStatus::Planning | RunStatus::Running => "running",
            RunStatus::Interrupted => "stopped",
            RunStatus::Finished(StopReason::Stop) => "done",
            RunStatus::Finished(StopReason::Error(_)) => "failed",
            RunStatus::Finished(
                StopReason::Cancelled | StopReason::Limit(_),
            ) => "stopped",
        },
    }
}

fn repo_unpushed(workspace: &HeadlessWorkspace, repo: &Repo) -> usize {
    workspace
        .synced
        .runs
        .iter()
        .map(|run| {
            if let Some(landing) =
                run.landings.iter().find(|landing| landing.repo == repo.id)
            {
                landing.landed.unwrap_or(0)
            } else if run.repos.first() == Some(&repo.id) {
                run.items
                    .iter()
                    .filter_map(|item| match item {
                        Item::Landed(card) => Some(card.changes.len()),
                        _ => None,
                    })
                    .sum()
            } else {
                0
            }
        })
        .sum()
}

fn capture_repository_add(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
) -> Option<Value> {
    let catalog = &workspace.synced.catalog;
    let progressing = workspace.route() == &Route::Setup(SetupStep::Repos)
        && workspace.scoped_project_clones()
        && !workspace.project_add_clones.is_empty();
    let project = match workspace.route() {
        Route::Repositories => workspace
            .project
            .as_ref()
            .filter(|id| catalog.is_listed_project(id)),
        Route::Setup(SetupStep::Repos) if progressing => {
            match &workspace.adding_to {
                AddTo::Project(project) => Some(project),
                _ => return None,
            }
        }
        _ => return None,
    };
    let name = project
        .and_then(|id| catalog.project(id))
        .map(|project| capped(&project.name, 128));
    let can_choose_folder = !progressing
        && project.is_some()
        && repository_add::supports_folder(state)
        && !repository_add::pending(state);
    let status = state
        .local_repo_add
        .status()
        .filter(|status| {
            !progressing
                && (!matches!(
                    status,
                    heiko_ui_client::repository_add::Status::Choosing
                        | heiko_ui_client::repository_add::Status::Adding
                ) || repository_add::pending(state))
        })
        .map(|status| match status {
            heiko_ui_client::repository_add::Status::Choosing => "choosing",
            heiko_ui_client::repository_add::Status::Adding => "adding",
            heiko_ui_client::repository_add::Status::Added => "added",
            heiko_ui_client::repository_add::Status::DestinationGone => {
                "destination_gone"
            }
            heiko_ui_client::repository_add::Status::AccessRevoked => {
                "access_revoked"
            }
            heiko_ui_client::repository_add::Status::ChooserFailed => {
                "chooser_failed"
            }
            heiko_ui_client::repository_add::Status::ImportFailed => {
                "import_failed"
            }
        });
    let clones = project.filter(|_| progressing).map(|project| {
        let clones = &workspace.project_add_clones;
        let ids = clones
            .iter()
            .map(|clone| digest(&clone.name))
            .collect::<Vec<_>>();
        let revision = digest((project, &ids));
        let rows = clones
            .iter()
            .zip(ids.iter())
            .map(|(clone, id)| {
                let (state_str, percent) = match &clone.state {
                    CloneState::Cloning { share, .. } => {
                        ("cloning", (share.clamp(0.0, 1.0) * 100.0) as u8)
                    }
                    CloneState::Ready => ("ready", 100),
                    CloneState::Failed(_) => ("failed", 0),
                };
                json!({
                    "id": id,
                    "name": capped(&clone.name, 128),
                    "percent": percent,
                    "state": state_str,
                })
            })
            .collect::<Vec<_>>();
        json!({
            "revision": revision,
            "count": rows.len(),
            "start": 0,
            "destination_available": catalog.is_listed_project(project),
            "rows": rows,
        })
    });
    let mut obj = Map::new();
    if let Some(name) = name {
        obj.insert("project".into(), json!(name));
    }
    obj.insert("can_choose_folder".into(), json!(can_choose_folder));
    if let Some(status) = status {
        obj.insert("status".into(), json!(status));
    }
    if let Some(clones) = clones {
        obj.insert("clones".into(), clones);
    }
    Some(Value::Object(obj))
}

fn capture_settings(
    state: &RuneShellState,
    route: &Route,
    project: Option<&str>,
) -> Option<Value> {
    let Route::Plugin {
        plugin,
        page,
        params,
    } = route
    else {
        return None;
    };
    let pages = state.client_page_entries_for(project);
    let entry = pages.iter().find(|entry| {
        entry.address.package.as_str() == plugin
            && entry.address.page.as_str() == page
    });
    let is_client_page =
        entry.is_some() || state.declares_client_page(plugin, page);
    let is_settings = page == "settings"
        || (plugin == "heiko-luau-plugins"
            && page == "luau-plugins"
            && params.contains_key(ENTRY)
            && params.get("page").is_none_or(|page| page == "settings"));
    let expected_project = params.get(PROJECT_PARAM).map(String::as_str);

    let panel = |title: String,
                 framed: bool,
                 slot: Option<&str>,
                 message: Option<String>| {
        let mut obj = Map::new();
        obj.insert("title".into(), json!(title));
        obj.insert("framed".into(), json!(framed));
        if let Some(slot) = slot {
            obj.insert("slot".into(), json!(slot));
        }
        if let Some(message) = message {
            obj.insert("message".into(), json!(message));
        }
        Value::Object(obj)
    };

    if is_client_page {
        if expected_project.is_none_or(|expected| Some(expected) == project)
            && let Some(entry) = entry
        {
            return Some(panel(entry.title.clone(), false, Some("page"), None));
        }
        return Some(panel(
            plugin.clone(),
            true,
            None,
            Some("This project page is unavailable.".into()),
        ));
    }
    if state.remote_connection().is_some() {
        return Some(panel(
            page.clone(),
            true,
            None,
            Some("This page is unavailable on the phone.".into()),
        ));
    }
    Some(match local_plugin_page(state, plugin, page, params) {
        Some((_, title, Some((_, framed)))) => {
            panel(title, is_settings && framed, Some(SETTINGS_SLOT), None)
        }
        Some((_, title, None)) => panel(
            title,
            true,
            None,
            Some("Nothing to show on this page.".into()),
        ),
        None => panel(
            plugin.clone(),
            true,
            None,
            Some(format!("Plugin '{plugin}' is not installed.")),
        ),
    })
}
