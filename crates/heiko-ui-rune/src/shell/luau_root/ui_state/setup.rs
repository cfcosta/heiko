//! Direct Luau bridge state for Setup, Pairing, Phones, Repositories, and Settings screens.

use std::collections::BTreeSet;

use heiko_agent::event::StopReason;
use heiko_ui_data::format::counted;
use heiko_ui_plugin::{ENTRY, points::SetupAt};
use heiko_ui_state::{
    attention::Attention,
    catalog::Repo,
    client_navigation::NavigationSnapshot,
    pairing::{PairStep, Progress as PairProgress},
    route::Route,
    setup::{CloneState, ReposState, SetupStep, Stage},
    view::{Item, Origin, RunStatus, RunView},
    workspace::{
        AddTo,
        headless::{HeadlessWorkspace, run_attention},
    },
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::nav::strip_nulls;
use crate::{
    RuneShellState,
    plugin_page::local_plugin_page,
    plugins::plugin_setup_steps,
    setup_controls::{first_run_wait_text, provider_name},
    shell::luau_root::{
        canonical_digest as digest,
        display_capped as capped,
        plugin_helpers::{catalog_plugin_data, is_desktop_local},
        ui_state::setup_helpers as repository_add,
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
    _navigation: &NavigationSnapshot,
    map: &mut Map<String, Value>,
) {
    let mut put = |k: &str, v: Option<Value>| {
        if let Some(v) = v {
            map.insert(k.into(), strip_nulls(v));
        }
    };
    let model = state.active_model_choice();
    let (
        route,
        setup_repos,
        setup_ready,
        pair_flow,
        phones,
        repo_rows,
        repo_add,
    ) = state.with_workspace(|ws| {
        let route = ws.route().clone();
        (
            route,
            capture_setup_repos(state, ws),
            capture_setup_ready(state, ws, &model),
            capture_pair_flow(ws),
            capture_phones_management(state, ws),
            capture_repository_rows(state, ws),
            capture_repository_add(state, ws),
        )
    });

    put("setup", capture_setup(state, &route));
    put("setup_repos", setup_repos);
    put("setup_ready", setup_ready);
    put("pair_flow", pair_flow);
    put("phones_management", phones);
    put("repository_rows", repo_rows);
    put("repository_add", repo_add);
    put("settings", capture_settings(state, &route));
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
    let stages = Stage::all(
        contributions
            .iter()
            .map(|(step, view)| (*step, view.title.clone(), view.at)),
    );
    let active = contributions
        .iter()
        .find(|(step, _)| *step == current)
        .map(|(_, view)| view);
    let providers: Vec<Value> =
        if active.is_some_and(|view| view.at == SetupAt::Model) {
            contributions
                .iter()
                .filter(|(_, view)| view.at == SetupAt::Model)
                .map(|(step, view)| {
                    json!({
                        "step": step_json(*step),
                        "label": provider_name(view),
                        "disabled": view.disabled,
                    })
                })
                .collect()
        } else {
            Vec::new()
        };
    let provider = active.filter(|view| view.disabled.is_none());
    let skip = match (&current, provider) {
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
    let stage_names: Vec<String> =
        stages.into_iter().map(|stage| stage.name).collect();
    Some(json!({
        "current": step_json(current),
        "revision": state.setup_revision.to_string(),
        "active_stage": active_stage,
        "stages": stage_names,
        "providers": providers,
        "cancel": cancel,
        "skip": skip,
        "slot": provider.map(|_| SETUP_PROVIDER_SLOT),
    }))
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
        (_, count) => format!("Clone {}", counted(count, "repository")),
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
    Some(json!({
        "revision": digest(&row_ids),
        "count": rows.len(),
        "start": 0,
        "rows": rows,
        "total_repositories": total,
        "selected": selected.len(),
        "unavailable_selected": unavailable_selected,
        "title": title,
        "show_project_name": show_project_name,
        "state": fetch_state,
        "more": more,
        "submit": submit,
        "can_submit": can_submit,
        "can_skip": can_skip,
    }))
}

fn capture_setup_ready(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
    model: &heiko_ui_state::models::ModelChoice,
) -> Option<Value> {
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
    Some(json!({
        "count": clones.len(),
        "clone_revision": digest(&clone_ids),
        "start": 0,
        "clones": clones,
        "model": model_label,
        "waiting": waiting,
        "can_start": !prompt.trim().is_empty(),
    }))
}

fn capture_pair_flow(ws: &HeadlessWorkspace) -> Option<Value> {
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
        paired.push(json!({
            "id": id,
            "name": capped(&device.name, 120),
            "paired_at": capped(&format_when(&device.paired_at), 64),
            "last_seen": device.last_seen.as_deref().map(|s| capped(&format_when(s), 64)),
        }));
    }

    Some(json!({
        "allowed": raw.allowed,
        "listening": raw.listening.as_deref().map(|l| capped(l, 120)),
        "error": raw.error.as_deref().map(|e| capped(e, 240)),
        "addresses": addresses,
        "paired": paired,
        "has_pairing_slot": raw.allowed,
    }))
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
        json!({
            "id": repo.id.0.to_string(),
            "name": capped(&repo.name, 120),
            "branch": capped(repo.trunk.as_deref().unwrap_or("main"), 120),
            "project": catalog
                .project(&repo.project)
                .map_or_else(String::new, |p| capped(&p.name, 120)),
            "open_prs": repo.open_prs,
            "runs": repo_runs(workspace, repo),
            "unpushed": repo_unpushed(workspace, repo),
            "pending": operations.pending(catalog, repo),
            "error": operations.error(repo),
        })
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
    Some(json!({
        "revision": revision,
        "count": rows.len(),
        "start": 0,
        "rows": rows,
        "selected": active.map(build_row),
        "destinations": destinations,
        "can_move": can_move,
    }))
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
                    repository_add::FolderStatus::Choosing
                        | repository_add::FolderStatus::Adding
                ) || repository_add::pending(state))
        })
        .map(|status| match status {
            repository_add::FolderStatus::Choosing => "choosing",
            repository_add::FolderStatus::Adding => "adding",
            repository_add::FolderStatus::Added => "added",
            repository_add::FolderStatus::DestinationGone => "destination_gone",
            repository_add::FolderStatus::AccessRevoked => "access_revoked",
            repository_add::FolderStatus::ChooserFailed => "chooser_failed",
            repository_add::FolderStatus::ImportFailed => "import_failed",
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
    Some(json!({
        "project": name,
        "can_choose_folder": can_choose_folder,
        "status": status,
        "clones": clones,
    }))
}

fn capture_settings(state: &RuneShellState, route: &Route) -> Option<Value> {
    let Route::Plugin {
        plugin,
        page,
        params,
    } = route
    else {
        return None;
    };
    let is_settings = page == "settings"
        || (plugin == "heiko-luau-plugins"
            && page == "luau-plugins"
            && params.contains_key(ENTRY)
            && params.get("page").is_none_or(|page| page == "settings"));

    let panel = |title: String,
                 framed: bool,
                 slot: Option<&str>,
                 message: Option<String>| {
        json!({
            "title": title,
            "framed": framed,
            "slot": slot,
            "message": message,
        })
    };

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
