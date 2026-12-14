//! Bounded host projection and launch-tracker dispatch for the New run screen
//! (issue #340).
//!
//! Launch rows are projected directly from `ws.launches.of_project(&project)`
//! so there is never a duplicate client-side launch tracker. Retry, Edit, and
//! Dismiss dispatch through the existing `HeadlessWorkspace` / `RuneShellState`
//! launch methods, preserving correlation and route-destination rules.

use std::rc::Rc;

use heiko_ui_client::new_run::{
    Action,
    Binding,
    HEADLINE,
    LaunchRow,
    LaunchStatus,
    MAX_LAUNCHES,
    MAX_RECENT_RUNS,
    RecentRunRow,
    View,
};
use heiko_ui_kit_rune::theme::Theme;
use heiko_ui_plugin::ProjectId;
use heiko_ui_state::{
    launch::LaunchState,
    route::Route,
    workspace::headless::HeadlessWorkspace,
};

use super::{
    ActiveRoot,
    canonical_digest as digest,
    display_capped as display,
    plugin_helpers::catalog_plugin_data_raw,
};
use crate::{
    ShellRoute,
    state::{RuneShellState, ShellAction, ShellLayout},
};

pub(super) const COMPOSER_SLOT: &str = heiko_ui_client::new_run::COMPOSER_SLOT;

const LUAU_PLUGINS: &str = "heiko-luau-plugins";
const PLAN_PLUGIN: &str = "heiko-plan";
const PLAN_COMMAND: &str = "/plan";

#[derive(PartialEq)]
pub(super) struct NewRun {
    pub(super) project: Option<ProjectId>,
    pub(super) view: View,
}

fn plan_first_offered(workspace: &HeadlessWorkspace) -> bool {
    let in_catalog = workspace
        .synced
        .catalog
        .plugins
        .iter()
        .any(|info| info.name == PLAN_PLUGIN);
    if in_catalog {
        return true;
    }
    let in_luau_data = catalog_plugin_data_raw(workspace, LUAU_PLUGINS)
        .and_then(|value| value.get("plugins"))
        .and_then(|plugins| plugins.get(PLAN_PLUGIN))
        .is_some_and(|entry| entry.get("off").is_none_or(|off| off.is_null()));
    if in_luau_data {
        return true;
    }
    workspace.synced.catalog.plugins.is_empty()
        && heiko_ui_state::plugins::registry()
            .get(PLAN_PLUGIN)
            .is_some()
}

fn has_plan_prefix(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed == PLAN_COMMAND
        || trimmed
            .strip_prefix(PLAN_COMMAND)
            .is_some_and(|rest| rest.starts_with(char::is_whitespace))
}

fn strip_plan_prefix(text: &str) -> String {
    let trimmed = text.trim_start();
    if trimmed == PLAN_COMMAND {
        return String::new();
    }
    if let Some(rest) = trimmed.strip_prefix(PLAN_COMMAND)
        && rest.starts_with(char::is_whitespace)
    {
        return rest.trim_start().to_owned();
    }
    text.to_owned()
}

fn add_plan_prefix(text: &str) -> String {
    if has_plan_prefix(text) {
        return text.to_owned();
    }
    let trimmed = text.trim_start();
    if trimmed.is_empty() {
        format!("{PLAN_COMMAND} ")
    } else {
        format!("{PLAN_COMMAND} {trimmed}")
    }
}

impl NewRun {
    pub(super) fn capture(state: &RuneShellState) -> Option<Self> {
        let (project, offered, launches) =
            state.with_workspace(|workspace| {
                if !matches!(workspace.route(), Route::NewRun) {
                    return None;
                }
                let project = workspace.active_project_id();
                let offered =
                    project.is_some() && plan_first_offered(workspace);
                let launches: Vec<LaunchRow> = project
                    .as_ref()
                    .map(|project| {
                        workspace
                            .launches
                            .of_project(project)
                            .take(MAX_LAUNCHES)
                            .map(|launch| LaunchRow {
                                request: launch.request.clone(),
                                project: launch.project.0.clone(),
                                headline: display(&launch.headline(), 200),
                                model: display(&launch.model.model, 120),
                                status: match &launch.state {
                                    LaunchState::Pending => {
                                        LaunchStatus::Pending
                                    }
                                    LaunchState::Failed(reason) => {
                                        LaunchStatus::Failed {
                                            reason: display(reason, 320),
                                        }
                                    }
                                },
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Some((project, offered, launches))
            })?;

        let recent_runs: Vec<RecentRunRow> = if project.is_some() {
            state
                .runs
                .iter()
                .take(MAX_RECENT_RUNS)
                .map(|run| RecentRunRow {
                    run: run.id.clone(),
                    title: display(&run.title, 200),
                    status_label: run.status.label().to_owned(),
                })
                .collect()
        } else {
            Vec::new()
        };

        let plan_first_enabled =
            offered && has_plan_prefix(state.composer_text());
        let has_composer_slot = true;
        let project_id = project.as_ref().map_or("", |id| id.0.as_str());
        let revision = digest((
            project_id,
            offered,
            plan_first_enabled,
            &launches,
            &recent_runs,
        ));

        let view = View {
            project: project_id.to_owned(),
            revision,
            headline: HEADLINE.to_owned(),
            has_composer_slot,
            plan_first_offered: offered,
            plan_first_enabled,
            launches,
            recent_runs,
        };

        Some(Self { project, view })
    }

    pub(super) fn composer_authority(
        &self,
        installation: u64,
    ) -> Option<crate::composer::ComposerAuthority> {
        if !self.view.has_composer_slot {
            return None;
        }
        let project = self.project.clone();
        Some(Rc::new(move |state| {
            matches!(
                &state.window_root,
                ActiveRoot::Installed {
                    installation: active,
                    ..
                } if *active == installation
            ) && state.with_workspace(|workspace| {
                matches!(workspace.route(), Route::NewRun)
                    && workspace.active_project_id() == project
            })
        }))
    }

    pub(super) fn draw_composer(
        &self,
        state: &RuneShellState,
        layout: ShellLayout,
        theme: &Theme,
        installation: u64,
    ) -> Option<rune::El> {
        let permits = self.composer_authority(installation)?;
        crate::composer::draw_scoped_composer(state, layout, theme, permits)
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        if !self.admits(binding) {
            return;
        }
        match &binding.action {
            Action::RetryLaunch { request, .. } => {
                let Some(expected_project) = self.project.clone() else {
                    return;
                };
                let req = request.clone();
                state.update_workspace(|ws| {
                    if !is_current_project_launch(ws, &expected_project, &req) {
                        return ((), Vec::new());
                    }
                    ((), ws.retry_launch(&req))
                });
            }
            Action::EditLaunch { request, .. } => {
                let Some(expected_project) = self.project.clone() else {
                    return;
                };
                let eligible = state.with_workspace(|ws| {
                    is_current_project_launch(ws, &expected_project, request)
                        && ws.launches.get(request).is_some_and(|launch| {
                            matches!(launch.state, LaunchState::Failed(_))
                        })
                });
                if eligible {
                    state.edit_launch(request);
                }
            }
            Action::DismissLaunch { request, .. } => {
                let Some(expected_project) = self.project.clone() else {
                    return;
                };
                let req = request.clone();
                state.update_workspace(|ws| {
                    if is_current_project_launch(ws, &expected_project, &req) {
                        ws.dismiss_launch(&req);
                    }
                    ((), Vec::new())
                });
            }
            Action::OpenRecentRun { run, .. } => {
                if state.runs.iter().any(|entry| entry.id == *run) {
                    state.apply(ShellAction::Navigate(ShellRoute::Run(
                        run.clone(),
                    )));
                }
            }
            Action::TogglePlanFirst { enabled, .. } => {
                let offered = state.with_workspace(|ws| {
                    matches!(ws.route(), Route::NewRun)
                        && self.project.is_some()
                        && ws.active_project_id() == self.project
                        && plan_first_offered(ws)
                });
                if !offered {
                    return;
                }
                let updated = if *enabled {
                    add_plan_prefix(state.composer_text())
                } else {
                    strip_plan_prefix(state.composer_text())
                };
                state.set_composer_text(updated);
            }
        }
    }
}

fn is_current_project_launch(
    ws: &HeadlessWorkspace,
    expected_project: &ProjectId,
    request: &str,
) -> bool {
    matches!(ws.route(), Route::NewRun)
        && ws.active_project_id().as_ref() == Some(expected_project)
        && ws
            .launches
            .get(request)
            .is_some_and(|launch| launch.project == *expected_project)
}
