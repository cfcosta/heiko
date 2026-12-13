//! Bounded History run list host adapter and exact revision-bound navigation.

use heiko_ui_client::{
    history::{Action, Binding, Row, View},
    plan::{VirtualViewport, virtual_window},
};
use heiko_ui_state::{route::Route, workspace::headless::HeadlessWorkspace};

use super::{canonical_digest as digest, display_capped as capped};
use crate::{
    RuneShellState,
    screens::{format_tokens, status_display_label},
    state::{RunSummary, ShellAction, ShellRoute},
};

pub(crate) const LIST: &str = "history-runs";
#[cfg(test)]
pub(crate) const SCROLLER: &str = "client-list-history-runs";
#[cfg(test)]
pub(crate) const ROW_HEIGHT: f32 = 64.0;

pub(super) fn capture(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
    viewport: Option<&VirtualViewport>,
    selected_run: Option<&str>,
) -> Option<View> {
    if workspace.route() != &Route::History {
        return None;
    }
    let active = workspace.active_project_id();
    let active_str = active.as_ref().map(|id| id.as_str());
    let scoped = scoped_runs(state, active_str);
    let count = scoped.len();
    let revision = history_revision(active_str, &scoped);
    let selected_run = selected_run
        .filter(|id| scoped.iter().any(|run| run.id == *id))
        .map(str::to_owned);
    let selected_ref = selected_run.as_deref();
    let window = virtual_window(count, viewport, &revision, |anchor| {
        scoped.iter().position(|run| run.id == anchor).or_else(|| {
            selected_ref
                .and_then(|id| scoped.iter().position(|run| run.id == id))
        })
    });
    let rows = scoped[window.range]
        .iter()
        .map(|run| row(run, selected_ref))
        .collect();
    Some(View {
        revision,
        project: active.map(|id| id.0),
        count,
        start: window.start,
        anchor_index: window.anchor_index,
        selected_run,
        rows,
    })
}

pub(super) fn resolve(
    state: &RuneShellState,
    binding: &Binding,
) -> Option<(Option<String>, String)> {
    state.with_workspace(|workspace| {
        if workspace.route() != &Route::History {
            return None;
        }
        let active = workspace.active_project_id();
        let active_str = active.as_ref().map(|id| id.as_str());
        let scoped = scoped_runs(state, active_str);
        if history_revision(active_str, &scoped) != binding.revision {
            return None;
        }
        let Action::Open { run } = &binding.action;
        scoped
            .iter()
            .find(|candidate| candidate.id == *run)
            .map(|candidate| (active.map(|id| id.0), candidate.id.clone()))
    })
}

pub(super) fn apply(state: &mut RuneShellState, run_id: String) {
    state.apply(ShellAction::Navigate(ShellRoute::Run(run_id)));
}

fn scoped_runs<'a>(
    state: &'a RuneShellState,
    active: Option<&str>,
) -> Vec<&'a RunSummary> {
    state
        .runs
        .iter()
        .filter(|run| active.is_none_or(|project| run.project_id == project))
        .collect()
}

fn history_revision(active: Option<&str>, runs: &[&RunSummary]) -> String {
    let identity: Vec<(&str, &str)> = runs
        .iter()
        .map(|run| (run.id.as_str(), run.project_id.as_str()))
        .collect();
    digest((active, identity))
}

fn row(run: &RunSummary, selected_run: Option<&str>) -> Row {
    let status = status_display_label(run.status).to_owned();
    let subtitle =
        format!("{} · {} · {}", run.repository, run.branch, run.model);
    let meta = format!("{} · {status}", format_tokens(run.tokens_used));
    Row {
        id: run.id.clone(),
        project: capped(&run.project_id, 120),
        title: capped(&run.title, 120),
        subtitle: capped(&subtitle, 160),
        meta: capped(&meta, 80),
        status,
        selected: selected_run == Some(run.id.as_str()),
    }
}
