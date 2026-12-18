//! Direct-bridge `window.state` projections for `new_run`, `run_chrome`,
//! `run_steer`, and `run_fork`.

use std::collections::BTreeSet;

use heiko_ui_state::{
    launch::LaunchState,
    route::Route,
    view::{Item, Origin},
};
use serde_json::{Map, Value, json};

use super::{ended_bar_for, logical_item_id, unique_item_id};
use crate::{
    RuneShellState,
    shell::luau_root::{
        MAX_LABEL_BYTES,
        canonical_digest as digest,
        display_capped as capped,
    },
    state::SteeringDelivery,
};

const NEW_RUN_HEADLINE: &str = "What should this run do?";
const MAX_LAUNCHES: usize = 32;
const MAX_RECENT_RUNS: usize = 6;
const MAX_TITLE_BYTES: usize = 8192;
const MAX_TEXT_BYTES: usize = 4096;
const MAX_ERROR_BYTES: usize = 400;

pub(super) fn insert(map: &mut Map<String, Value>, state: &RuneShellState) {
    if let Some(val) = capture_new_run(state) {
        map.insert("new_run".into(), val);
    }
    if let Some(val) = capture_run_chrome(state) {
        map.insert("run_chrome".into(), val);
    }
    if let Some(val) = capture_run_steer(state) {
        map.insert("run_steer".into(), val);
    }
    if let Some(val) = capture_run_fork(state) {
        map.insert("run_fork".into(), val);
    }
}

fn capture_new_run(state: &RuneShellState) -> Option<Value> {
    let (project, launches) = state.with_workspace(|workspace| {
        if !matches!(workspace.route(), Route::NewRun) {
            return None;
        }
        let project = workspace.active_project_id();
        let launches: Vec<Value> = project
            .as_ref()
            .map(|project| {
                workspace
                    .launches
                    .of_project(project)
                    .take(MAX_LAUNCHES)
                    .map(|launch| {
                        let status = match &launch.state {
                            LaunchState::Pending => {
                                json!({ "kind": "pending" })
                            }
                            LaunchState::Failed(reason) => json!({
                                "kind": "failed",
                                "reason": capped(reason, 320),
                            }),
                        };
                        json!({
                            "request": launch.request,
                            "project": launch.project.0,
                            "headline": capped(&launch.headline(), 200),
                            "model": capped(&launch.model.model, 120),
                            "status": status,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some((project, launches))
    })?;

    let recent_runs: Vec<Value> = if project.is_some() {
        state.with_workspace(|ws| {
            ws.synced
                .runs
                .iter()
                .take(MAX_RECENT_RUNS)
                .map(|run| {
                    let status = crate::format::project_run_status(
                        &run.status,
                        &heiko_ui_state::workspace::headless::run_attention(
                            run,
                        ),
                    );
                    json!({
                        "run": run.id.0.as_ref(),
                        "title": capped(&run.title, 200),
                        "status_label": status.label(),
                    })
                })
                .collect()
        })
    } else {
        Vec::new()
    };

    let project_id = project.as_ref().map_or("", |id| id.0.as_str());
    let ready_issues: Vec<Value> = if !project_id.is_empty() {
        let at = heiko_ui_plugin::points::AtProject::new(project_id.to_owned());
        crate::plugins::contributions_by(
            state,
            heiko_ui_plugin::points::ISSUES,
            &at,
        )
        .into_iter()
        .next()
        .map(|(_, book)| {
            let ready_col = book
                .columns
                .iter()
                .find(|c| c.id.eq_ignore_ascii_case("ready"))
                .map(|c| c.id.as_str())
                .unwrap_or("ready");
            book.issues
                .iter()
                .filter(|issue| issue.column.eq_ignore_ascii_case(ready_col))
                .take(MAX_RECENT_RUNS)
                .map(|issue| {
                    json!({
                        "id": capped(&issue.id, 48),
                        "title": capped(&issue.title, 200),
                        "priority": capped(&issue.priority, 16),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
    } else {
        Vec::new()
    };

    let revision = digest((
        project_id,
        launches.len(),
        recent_runs.len(),
        ready_issues.len(),
    ));

    Some(json!({
        "project": project_id,
        "revision": revision,
        "headline": NEW_RUN_HEADLINE,
        "has_composer_slot": true,
        "launches": launches,
        "ready_issues": ready_issues,
        "recent_runs": recent_runs,
    }))
}

fn capture_run_chrome(state: &RuneShellState) -> Option<Value> {
    state.with_workspace(|workspace| {
        let Route::Run(route_id) = workspace.route() else {
            return None;
        };
        let selected = workspace.selected_client_run();
        let project = workspace.active_project_id();
        let project_id = project.as_ref().map(|id| id.as_str());
        let Some(run) = selected
            .run()
            .filter(|run| run.title.len() <= MAX_TITLE_BYTES)
        else {
            return Some(json!({
                "revision": digest(("unavailable", route_id.0.as_ref(), project_id)),
                "available": false,
                "project": "",
                "branch": "",
                "title": "",
                "can_cancel": false,
                "cancelling": false,
                "fork_origin": Value::Null,
                "review": Value::Null,
                "alert": Value::Null,
                "fork_failure": Value::Null,
            }));
        };
        let project_label = (!run.project.0.is_empty())
            .then_some(run.project.0.as_ref())
            .or(project_id)
            .map(|id| {
                workspace
                    .synced
                    .catalog
                    .projects
                    .iter()
                    .find(|entry| entry.id.0.as_str() == id)
                    .map(|entry| entry.name.clone())
                    .unwrap_or_else(|| id.to_owned())
            })
            .unwrap_or_default();
        let branch = run
            .repos
            .first()
            .and_then(|id| workspace.synced.catalog.repo_by_id(id))
            .and_then(|repo| repo.trunk.clone())
            .unwrap_or_else(|| "main".to_owned());
        let can_cancel = run.status.is_live();
        let cancelling =
            can_cancel && state.cancelling_runs.contains(run.id.0.as_ref());
        let fork_origin = match &run.origin {
            Origin::Fork { turn, .. } => Some(*turn),
            Origin::Root | Origin::SubAgent { .. } => None,
        };
        let pr = workspace.synced.pull_requests.get(&run.id);
        let review = crate::shell::luau_root::ui_state::review::review_chrome(
            run,
            pr,
            state.ship_requests.get(&run.id),
        );
        let alert = state
            .run_alert
            .as_ref()
            .filter(|alert| *run.id.0 == *alert.run)
            .map(|alert| {
                json!({
                    "title": alert.title,
                    "message": alert.message,
                })
            });
        let fork_failure =
            state.forks.get(run.id.0.as_ref()).and_then(|intent| {
                let error = intent.error.as_deref()?;
                Some(json!({
                    "error": error,
                    "prompt": intent.prompt,
                    "can_edit": !intent.prompt.is_empty() || !intent.images.is_empty(),
                }))
            });
        let revision = digest((
            project_id,
            &project_label,
            run.id.0.as_ref(),
            &branch,
            &run.title,
            can_cancel,
            cancelling,
            fork_origin,
        ));
        Some(json!({
            "revision": revision,
            "available": true,
            "project": project_label,
            "branch": branch,
            "title": run.title,
            "can_cancel": can_cancel,
            "cancelling": cancelling,
            "fork_origin": fork_origin,
            "review": review,
            "alert": alert,
            "fork_failure": fork_failure,
        }))
    })
}

fn capture_run_steer(state: &RuneShellState) -> Option<Value> {
    state.with_workspace(|workspace| {
        let Route::Run(route_id) = workspace.route() else {
            return None;
        };
        let run = workspace.selected_client_run().run()?;
        if run.id != *route_id {
            return None;
        }
        let active_project = workspace
            .active_project_id()
            .map(|id| id.as_str().to_owned())
            .unwrap_or_default();
        let project = if !run.project.as_str().is_empty() {
            run.project.as_str().to_owned()
        } else {
            active_project.clone()
        };
        let offline = state.remote_connection() == Some(false);
        let ended = run.ending.as_ref().map(|ending| {
            let (headline, parent_run) =
                ended_bar_for(ending, run.origin.parent());
            json!({
                "headline": headline,
                "parent_run": parent_run,
            })
        });
        let is_live = ended.is_none() && run.status.is_live();
        let cancelling =
            is_live && state.cancelling_runs.contains(run.id.0.as_ref());
        let can_cancel = !offline && is_live && !cancelling;

        let pending: Vec<Value> = state
            .pending_steers_for(run.id.0.as_ref())
            .iter()
            .map(|steer| {
                let (status, recoverable) = match steer.delivery {
                    SteeringDelivery::Sending => {
                        (json!({ "kind": "sending" }), false)
                    }
                    SteeringDelivery::Queued => {
                        (json!({ "kind": "queued" }), false)
                    }
                    SteeringDelivery::Cancelled => {
                        (json!({ "kind": "cancelled" }), true)
                    }
                    SteeringDelivery::Failed => (
                        json!({
                            "kind": "failed",
                            "error": capped(
                                steer.error.as_deref().unwrap_or("Could not send"),
                                MAX_ERROR_BYTES,
                            ),
                        }),
                        true,
                    ),
                };
                let image_labels: Vec<String> = steer
                    .images
                    .iter()
                    .map(|img| capped(&img.label, MAX_LABEL_BYTES))
                    .collect();
                json!({
                    "id": steer.id,
                    "request": steer.request.clone().unwrap_or_default(),
                    "text": capped(&steer.text, MAX_TEXT_BYTES),
                    "image_labels": image_labels,
                    "status": status,
                    "recoverable": recoverable,
                })
            })
            .collect();

        let revision = digest((
            &project,
            &active_project,
            run.id.0.as_ref(),
            offline,
            can_cancel,
            cancelling,
            pending.len(),
            ended.is_some(),
        ));

        Some(json!({
            "run": run.id.0.as_ref(),
            "project": project,
            "revision": revision,
            "offline": offline,
            "can_cancel": can_cancel,
            "cancelling": cancelling,
            "pending": pending,
            "ended": ended,
        }))
    })
}

fn capture_run_fork(state: &RuneShellState) -> Option<Value> {
    state.with_workspace(|workspace| {
        let Route::Run(_) = workspace.route() else {
            return None;
        };
        let run = workspace.selected_client_run().run()?;
        let project = workspace.active_project_id();
        let project_id = project.as_ref().map(|id| id.as_str());

        let status_label = state
            .fork_action_status(run.id.0.as_ref())
            .map(str::to_owned);
        let (pending_request, failure) =
            match state.forks.get(run.id.0.as_ref()) {
                Some(intent) if intent.error.is_none() => {
                    (Some(intent.request.clone()), None)
                }
                Some(intent) => {
                    let error = intent.error.as_deref().unwrap_or_default();
                    (
                        None,
                        Some(json!({
                            "request": intent.request,
                            "turn": intent.turn,
                            "error": capped(error, MAX_TEXT_BYTES),
                            "prompt": capped(&intent.prompt, MAX_TEXT_BYTES),
                            "can_edit": !intent.prompt.is_empty() || !intent.images.is_empty(),
                        })),
                    )
                }
                None => (None, None),
            };

        let can_fork = status_label.is_none()
            && pending_request.is_none()
            && failure.is_none();
        let label = status_label
            .clone()
            .unwrap_or_else(|| "Fork here".to_owned());

        let mut seen_ids = BTreeSet::new();
        let mut checkpoints = Vec::new();
        let mut checkpoint_positions = Vec::new();
        for (index, item) in run.items.iter().enumerate() {
            let Item::TurnEnd { turn } = item else {
                continue;
            };
            let id = unique_item_id(logical_item_id(&run.id, item), &mut seen_ids);
            checkpoint_positions.push((index, id.clone(), *turn));
            checkpoints.push(json!({
                "id": id,
                "turn": turn,
                "can_fork": can_fork,
                "label": label,
            }));
        }

        let revision = digest((
            project_id,
            run.id.0.as_ref(),
            &status_label,
            &pending_request,
            &checkpoint_positions,
            failure.is_some(),
        ));
        for cp in &mut checkpoints {
            if let Some(obj) = cp.as_object_mut() {
                obj.insert("revision".into(), json!(revision));
            }
        }

        Some(json!({
            "run": run.id.0.as_ref(),
            "revision": revision,
            "status_label": status_label,
            "pending_request": pending_request,
            "checkpoints": checkpoints,
            "failure": failure,
        }))
    })
}
