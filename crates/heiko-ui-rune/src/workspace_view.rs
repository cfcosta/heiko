//! Ephemeral local UI state for the Workspace screen, projecting directly from
//! host-replicated [`ProjectWorkspaceSnapshot`]s.

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_data::diff::FileDiff;
use heiko_ui_plugin::ProjectId;
use heiko_ui_state::{
    models::ModelChoice,
    project_workspace::{
        ProjectWorkspaceCombinedFile,
        ProjectWorkspaceSnapshot,
        ProjectWorkspaceSurface,
        QueuedWorkspaceRoute,
        WorkspaceDependencyBlock,
        WorkspaceDiscardScope,
    },
    route::Route,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};

use crate::state::RuneShellState;

const STALE_DISCARD_NOTICE: &str = "Your changes updated \u{2014} review the latest changes before discarding.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DiffOutcome {
    Unavailable { reason: Option<String> },
    Failed { message: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingMove {
    pub request: Option<String>,
    pub target_run: RunId,
    pub submitted_revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MoveFeedback {
    Pending {
        target_run: RunId,
    },
    Queued {
        target_run: RunId,
        file_count: usize,
    },
    Applied {
        target_run: RunId,
    },
    Failed {
        target_run: RunId,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingExtract {
    pub request: Option<String>,
    pub title: String,
    pub file_count: usize,
    pub submitted_revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ExtractOutcome {
    Pending,
    Created {
        run: RunId,
        title: String,
        file_count: usize,
    },
    Failed {
        message: String,
    },
}

/// Minimal device-local ephemeral UI state for one project's Workspace screen.
#[derive(Debug, Clone, Default)]
pub(crate) struct WorkspaceUiState {
    pub selected_file: Option<(String, String)>,
    pub repo_filter: Option<String>,
    pub run_filter: Option<RunId>,
    pub target_run: Option<RunId>,
    pub commit_title: String,
    pub optimistic_excluded: BTreeMap<RunId, (u64, bool)>,
    pub loaded_combined_diffs:
        BTreeMap<(String, String), ((String, String), FileDiff)>,
    pub pending_combined_diffs: BTreeMap<(String, String), (String, String)>,
    pub combined_diff_outcomes:
        BTreeMap<(String, String), ((String, String), DiffOutcome)>,
    pub confirming_discard: Option<WorkspaceDiscardScope>,
    pub local_notice: Option<String>,
    pub pending_move: Option<PendingMove>,
    pub move_feedback: Option<MoveFeedback>,
    pub pending_extract: Option<PendingExtract>,
    pub extract_outcome: Option<ExtractOutcome>,
    pub terminal_picker_open: bool,
    pub had_dirty_or_queued: bool,
}

pub(crate) fn sanitize_single_line(raw: &str) -> String {
    raw.chars().filter(|&ch| ch != '\n' && ch != '\r').collect()
}

pub(crate) fn visible_combined_files<'a>(
    snap: &'a ProjectWorkspaceSnapshot,
    repo_filter: Option<&str>,
    run_filter: Option<&RunId>,
) -> Vec<&'a ProjectWorkspaceCombinedFile> {
    snap.combined_files
        .iter()
        .filter(|file| {
            repo_filter.is_none_or(|repo| file.repo == repo)
                && run_filter.is_none_or(|run| file.touched_by.contains(run))
        })
        .collect()
}

pub(crate) fn file_exists_on_surface(
    snap: &ProjectWorkspaceSnapshot,
    repo_filter: Option<&str>,
    run_filter: Option<&RunId>,
    repo: &str,
    path: &str,
) -> bool {
    match snap.surface() {
        ProjectWorkspaceSurface::EmptyNoRepos => false,
        ProjectWorkspaceSurface::Conflicts => snap
            .conflicts
            .iter()
            .any(|c| c.repo == repo && c.path == path),
        ProjectWorkspaceSurface::YourChanges => snap
            .dirty_files
            .iter()
            .any(|f| f.repo == repo && f.path == path),
        ProjectWorkspaceSurface::CombinedDiff => {
            visible_combined_files(snap, repo_filter, run_filter)
                .into_iter()
                .any(|f| f.repo == repo && f.path == path)
        }
    }
}

impl WorkspaceUiState {
    pub fn effective_excluded(
        &self,
        snap: &ProjectWorkspaceSnapshot,
        run: &RunId,
    ) -> bool {
        if let Some((_, excluded)) = self.optimistic_excluded.get(run) {
            return *excluded;
        }
        snap.runs
            .iter()
            .find(|entry| &entry.run == run)
            .is_none_or(|entry| entry.excluded)
    }

    pub fn effective_queued_route<'a>(
        &self,
        snap: &'a ProjectWorkspaceSnapshot,
    ) -> Option<&'a QueuedWorkspaceRoute> {
        snap.queued_route.as_ref().filter(|queued| {
            snap.runs.iter().any(|entry| {
                entry.run == queued.target_run
                    && !self.effective_excluded(snap, &entry.run)
            })
        })
    }

    pub fn effective_dependency_block(
        &self,
        snap: &ProjectWorkspaceSnapshot,
    ) -> Option<WorkspaceDependencyBlock> {
        if !snap.is_dirty()
            || snap.has_conflicts()
            || self.effective_queued_route(snap).is_some()
        {
            return None;
        }
        let block = snap.dependency_block.as_ref()?;
        let blocking_runs: Vec<RunId> = block
            .blocking_runs
            .iter()
            .filter(|run_id| {
                snap.runs.iter().any(|entry| {
                    &entry.run == *run_id
                        && !self.effective_excluded(snap, &entry.run)
                })
            })
            .cloned()
            .collect();
        (!blocking_runs.is_empty()).then(|| WorkspaceDependencyBlock {
            blocking_runs,
            paths: block.paths.clone(),
            commit_title: block.commit_title.clone(),
        })
    }

    pub fn sanitized_repo_filter(
        &self,
        snap: &ProjectWorkspaceSnapshot,
    ) -> Option<String> {
        self.repo_filter
            .as_ref()
            .filter(|repo| snap.repo_names.contains(repo))
            .cloned()
    }

    pub fn sanitized_run_filter(
        &self,
        snap: &ProjectWorkspaceSnapshot,
    ) -> Option<RunId> {
        self.run_filter
            .as_ref()
            .filter(|run| snap.runs.iter().any(|entry| &entry.run == *run))
            .cloned()
    }

    pub fn sanitized_target_run(
        &self,
        snap: &ProjectWorkspaceSnapshot,
    ) -> Option<RunId> {
        if let Some(current) = &self.target_run
            && snap.runs.iter().any(|entry| {
                &entry.run == current
                    && !self.effective_excluded(snap, &entry.run)
            })
        {
            return Some(current.clone());
        }
        snap.runs
            .iter()
            .find(|entry| !self.effective_excluded(snap, &entry.run))
            .map(|entry| entry.run.clone())
    }

    pub fn sanitized_selected_file(
        &self,
        snap: &ProjectWorkspaceSnapshot,
        repo_filter: Option<&str>,
        run_filter: Option<&RunId>,
    ) -> Option<(String, String)> {
        let (repo, path) = self.selected_file.as_ref()?;
        file_exists_on_surface(snap, repo_filter, run_filter, repo, path)
            .then(|| (repo.clone(), path.clone()))
    }

    pub fn can_act_on_dirty(&self, snap: &ProjectWorkspaceSnapshot) -> bool {
        !snap.repo_names.is_empty()
            && snap.is_dirty()
            && !snap.has_conflicts()
            && self.effective_queued_route(snap).is_none()
            && self.pending_move.is_none()
            && self.pending_extract.is_none()
    }

    pub fn confirming_discard_valid(
        &self,
        snap: &ProjectWorkspaceSnapshot,
    ) -> bool {
        self.can_act_on_dirty(snap)
            && self
                .confirming_discard
                .as_ref()
                .is_some_and(|scope| *scope == snap.discard_scope())
    }

    pub fn loaded_diff_for<'a>(
        &'a self,
        snap: &ProjectWorkspaceSnapshot,
        repo: &str,
        path: &str,
    ) -> Option<&'a FileDiff> {
        let (diff_key, diff) = self
            .loaded_combined_diffs
            .get(&(repo.to_owned(), path.to_owned()))?;
        let matches = *diff_key == snap.diff_key_for(repo)
            && snap.combined_files.iter().any(|f| {
                f.repo == repo
                    && f.path == path
                    && f.kind == diff.kind
                    && f.added == diff.added
                    && f.removed == diff.removed
            });
        matches.then_some(diff)
    }

    pub fn diff_outcome_for<'a>(
        &'a self,
        snap: &ProjectWorkspaceSnapshot,
        repo: &str,
        path: &str,
    ) -> Option<&'a DiffOutcome> {
        let (diff_key, outcome) = self
            .combined_diff_outcomes
            .get(&(repo.to_owned(), path.to_owned()))?;
        (*diff_key == snap.diff_key_for(repo)).then_some(outcome)
    }

    pub fn sanitize(&mut self, snapshot: Option<&ProjectWorkspaceSnapshot>) {
        self.commit_title = sanitize_single_line(&self.commit_title);
        let Some(snap) = snapshot else {
            self.repo_filter = None;
            self.run_filter = None;
            self.target_run = None;
            self.selected_file = None;
            self.optimistic_excluded.clear();
            self.loaded_combined_diffs.clear();
            self.pending_combined_diffs.clear();
            self.combined_diff_outcomes.clear();
            self.confirming_discard = None;
            self.local_notice = None;
            self.pending_move = None;
            self.move_feedback = None;
            self.pending_extract = None;
            self.extract_outcome = None;
            self.terminal_picker_open = false;
            return;
        };
        self.repo_filter = self.sanitized_repo_filter(snap);
        self.run_filter = self.sanitized_run_filter(snap);
        self.target_run = self.sanitized_target_run(snap);
        self.selected_file = self.sanitized_selected_file(
            snap,
            self.repo_filter.as_deref(),
            self.run_filter.as_ref(),
        );
        self.pending_combined_diffs
            .retain(|(repo, path), revision| {
                *revision == snap.diff_key_for(repo)
                    && snap
                        .combined_files
                        .iter()
                        .any(|f| &f.repo == repo && &f.path == path)
            });
        self.loaded_combined_diffs
            .retain(|(repo, path), (diff_key, diff)| {
                *diff_key == snap.diff_key_for(repo)
                    && snap.combined_files.iter().any(|f| {
                        &f.repo == repo
                            && &f.path == path
                            && f.kind == diff.kind
                            && f.added == diff.added
                            && f.removed == diff.removed
                    })
            });
        self.combined_diff_outcomes
            .retain(|(repo, path), (diff_key, _)| {
                *diff_key == snap.diff_key_for(repo)
                    && snap
                        .combined_files
                        .iter()
                        .any(|f| &f.repo == repo && &f.path == path)
            });
        if let Some(scope) = &self.confirming_discard {
            if !self.can_act_on_dirty(snap) {
                self.confirming_discard = None;
            } else if *scope != snap.discard_scope() {
                self.confirming_discard = None;
                self.local_notice = Some(STALE_DISCARD_NOTICE.to_owned());
            }
        }
        if !snap.is_dirty() {
            self.local_notice = None;
        }
        if snap.repo_names.len() <= 1 {
            self.terminal_picker_open = false;
        }
    }

    pub fn request_combined_diff(
        &mut self,
        snap: &ProjectWorkspaceSnapshot,
        key: (String, String),
    ) -> Option<WorkspaceEvent> {
        if self.loaded_combined_diffs.contains_key(&key)
            || self.pending_combined_diffs.contains_key(&key)
        {
            return None;
        }
        self.combined_diff_outcomes.remove(&key);
        let diff_key = snap.diff_key_for(&key.0);
        self.pending_combined_diffs
            .insert(key.clone(), diff_key.clone());
        let (repo, path) = key;
        Some(WorkspaceEvent::LoadProjectWorkspaceFileDiff {
            project: snap.project.clone(),
            repo,
            path,
            diff_key,
        })
    }

    pub fn on_snapshot(
        &mut self,
        snapshot: &ProjectWorkspaceSnapshot,
    ) -> Vec<WorkspaceEvent> {
        self.optimistic_excluded
            .retain(|run_id, (toggle_rev, desired)| {
                if snapshot.revision > *toggle_rev {
                    return false;
                }
                let Some(entry) =
                    snapshot.runs.iter().find(|r| &r.run == run_id)
                else {
                    return snapshot.revision < *toggle_rev;
                };
                !(snapshot.revision == *toggle_rev
                    && entry.excluded == *desired)
            });

        if let Some(pending) = self.pending_move.clone() {
            if let Some(queued) = self.effective_queued_route(snapshot)
                && queued.target_run == pending.target_run
            {
                self.pending_move = None;
                self.move_feedback = Some(MoveFeedback::Queued {
                    target_run: queued.target_run.clone(),
                    file_count: queued.file_count,
                });
            } else if !snapshot.is_dirty()
                && snapshot.revision > pending.submitted_revision
            {
                self.pending_move = None;
                self.move_feedback = Some(MoveFeedback::Applied {
                    target_run: pending.target_run,
                });
            } else if snapshot.revision > pending.submitted_revision
                || !snapshot.runs.iter().any(|r| {
                    r.run == pending.target_run
                        && !self.effective_excluded(snapshot, &r.run)
                })
            {
                self.pending_move = None;
                self.move_feedback = Some(MoveFeedback::Failed {
                    target_run: pending.target_run,
                    message: snapshot.last_notice.clone().unwrap_or_else(
                        || {
                            "Move did not complete \u{2014} your changes are still here."
                                .to_owned()
                        },
                    ),
                });
            }
        } else if let Some(MoveFeedback::Queued { target_run, .. }) =
            self.move_feedback.clone()
            && self.effective_queued_route(snapshot).is_none()
        {
            if !snapshot.is_dirty() {
                self.move_feedback = Some(MoveFeedback::Applied { target_run });
            } else {
                self.move_feedback = None;
            }
        }

        if let Some(pending) = &self.pending_extract {
            if snapshot.dependency_block.is_some() {
                self.pending_extract = None;
                self.extract_outcome = None;
            } else if snapshot.revision > pending.submitted_revision
                && snapshot.is_dirty()
                && snapshot.last_notice.is_some()
            {
                let message =
                    snapshot.last_notice.clone().unwrap_or_else(|| {
                        "Could not create a new run.".to_owned()
                    });
                self.pending_extract = None;
                self.extract_outcome = Some(ExtractOutcome::Failed { message });
            }
        }

        let has_pending_edits = snapshot.is_dirty()
            || self.effective_queued_route(snapshot).is_some()
            || self.pending_move.is_some()
            || self.pending_extract.is_some();
        if has_pending_edits {
            self.had_dirty_or_queued = true;
        } else if self.had_dirty_or_queued {
            self.commit_title.clear();
            self.had_dirty_or_queued = false;
        }

        let had_requested_selection =
            self.selected_file.as_ref().is_some_and(|key| {
                self.loaded_combined_diffs.contains_key(key)
                    || self.pending_combined_diffs.contains_key(key)
                    || self.combined_diff_outcomes.contains_key(key)
            });

        self.sanitize(Some(snapshot));

        let mut events = Vec::new();
        if had_requested_selection
            && snapshot.surface() == ProjectWorkspaceSurface::CombinedDiff
            && let Some(key) = self.selected_file.clone()
            && !self.combined_diff_outcomes.contains_key(&key)
        {
            events.extend(self.request_combined_diff(snapshot, key));
        }
        events
    }

    pub fn on_file_diff(
        &mut self,
        snapshot: Option<&ProjectWorkspaceSnapshot>,
        repo: String,
        path: String,
        diff_key: (String, String),
        diff: Option<FileDiff>,
        error: Option<String>,
    ) {
        let key = (repo, path);
        let Some(snap) = snapshot else {
            self.pending_combined_diffs.remove(&key);
            self.loaded_combined_diffs.remove(&key);
            self.combined_diff_outcomes.remove(&key);
            return;
        };
        if diff_key != snap.diff_key_for(&key.0) {
            return;
        }
        self.pending_combined_diffs.remove(&key);
        let Some(entry) = snap
            .combined_files
            .iter()
            .find(|f| f.repo == key.0 && f.path == key.1)
        else {
            self.loaded_combined_diffs.remove(&key);
            self.combined_diff_outcomes.remove(&key);
            return;
        };
        let matches_entry = |diff: &FileDiff| {
            diff.path == key.1
                && entry.kind == diff.kind
                && entry.added == diff.added
                && entry.removed == diff.removed
        };
        if self
            .loaded_combined_diffs
            .get(&key)
            .is_some_and(|(k, d)| *k == diff_key && matches_entry(d))
        {
            return;
        }
        if let Some(message) = error {
            self.loaded_combined_diffs.remove(&key);
            self.combined_diff_outcomes
                .insert(key, (diff_key, DiffOutcome::Failed { message }));
            return;
        }
        match diff {
            Some(file_diff) if matches_entry(&file_diff) => {
                self.combined_diff_outcomes.remove(&key);
                self.loaded_combined_diffs
                    .insert(key, (diff_key, file_diff));
            }
            _ => {
                self.loaded_combined_diffs.remove(&key);
                self.combined_diff_outcomes.insert(
                    key,
                    (diff_key, DiffOutcome::Unavailable { reason: None }),
                );
            }
        }
    }

    pub fn on_move_failed(&mut self, request: Option<&str>, message: String) {
        if !self
            .pending_move
            .as_ref()
            .is_some_and(|pending| pending.request.as_deref() == request)
        {
            return;
        }
        if let Some(pending) = self.pending_move.take() {
            self.move_feedback = Some(MoveFeedback::Failed {
                target_run: pending.target_run,
                message,
            });
        }
    }

    pub fn on_extracted_run(
        &mut self,
        run: &RunId,
        title: &str,
        request: Option<&str>,
    ) -> bool {
        let Some(pending) = &self.pending_extract else {
            return false;
        };
        let matches = match (pending.request.as_deref(), request) {
            (Some(expected), Some(actual)) => expected == actual,
            _ => false,
        };
        if !matches {
            return false;
        }
        let pending = self.pending_extract.take().expect("checked");
        let resolved_title = if !title.trim().is_empty() {
            title.trim().to_owned()
        } else if !pending.title.trim().is_empty() {
            pending.title
        } else {
            run.0.to_string()
        };
        self.extract_outcome = Some(ExtractOutcome::Created {
            run: run.clone(),
            title: resolved_title,
            file_count: pending.file_count,
        });
        true
    }

    pub fn on_extract_failed(
        &mut self,
        request: Option<&str>,
        message: String,
    ) {
        if !self
            .pending_extract
            .as_ref()
            .is_some_and(|pending| pending.request.as_deref() == request)
        {
            return;
        }
        if self.pending_extract.take().is_some() {
            self.extract_outcome = Some(ExtractOutcome::Failed { message });
        }
    }

    pub fn begin_move_to_run(
        &mut self,
        snap: &ProjectWorkspaceSnapshot,
        target_run: RunId,
        title: String,
    ) -> WorkspaceEvent {
        let request = Some(uuid::Uuid::new_v4().to_string());
        self.had_dirty_or_queued = true;
        self.confirming_discard = None;
        self.local_notice = None;
        self.pending_move = Some(PendingMove {
            request: request.clone(),
            target_run: target_run.clone(),
            submitted_revision: snap.revision,
        });
        self.move_feedback = Some(MoveFeedback::Pending {
            target_run: target_run.clone(),
        });
        WorkspaceEvent::MoveWorkspaceToRun {
            project: snap.project.clone(),
            target_run,
            title,
            request,
        }
    }

    pub fn begin_extract(
        &mut self,
        snap: &ProjectWorkspaceSnapshot,
        model: ModelChoice,
        request: Option<String>,
    ) -> WorkspaceEvent {
        let request =
            Some(request.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()));
        let title = self.commit_title.trim().to_owned();
        self.had_dirty_or_queued = true;
        self.confirming_discard = None;
        self.local_notice = None;
        self.pending_extract = Some(PendingExtract {
            request: request.clone(),
            title: title.clone(),
            file_count: snap.dirty_files.len(),
            submitted_revision: snap.revision,
        });
        self.extract_outcome = Some(ExtractOutcome::Pending);
        WorkspaceEvent::StartRunFromWorkspace {
            project: snap.project.clone(),
            title,
            model,
            request,
        }
    }
}

fn has_invalid_repo_name(repo_names: &[String]) -> bool {
    repo_names.iter().any(|name| {
        name.trim().is_empty()
            || name.len() > 1024
            || name.chars().any(char::is_control)
    })
}

/// Captures the client repository filter view for `workspace` + local `ui`.
pub(crate) fn client_repository_filter(
    workspace: &HeadlessWorkspace,
    ui: &BTreeMap<ProjectId, WorkspaceUiState>,
) -> Option<heiko_ui_client::workspace_filter::View> {
    if !matches!(workspace.route(), Route::Workspace) {
        return None;
    }
    let project = workspace.active_project_id()?;
    let snapshot = workspace.project_workspace(&project)?;
    if snapshot.surface() != ProjectWorkspaceSurface::CombinedDiff
        || !(2..=128).contains(&snapshot.repo_names.len())
        || has_invalid_repo_name(&snapshot.repo_names)
    {
        return None;
    }
    let selected = ui
        .get(&project)
        .and_then(|view| view.repo_filter.as_ref())
        .filter(|filter| snapshot.repo_names.contains(filter))
        .cloned();
    Some(heiko_ui_client::workspace_filter::View {
        project: project.0,
        revision: snapshot.revision.to_string(),
        repositories: snapshot.repo_names.clone(),
        selected,
    })
}

pub(crate) fn accepts_client_repository_filter(
    workspace: &HeadlessWorkspace,
    ui: &BTreeMap<ProjectId, WorkspaceUiState>,
    action: &heiko_ui_client::workspace_filter::SelectRepository,
) -> bool {
    client_repository_filter(workspace, ui)
        .and_then(|view| view.select(action.repository.clone()))
        .as_ref()
        == Some(action)
}

/// Captures the client workspace terminal view for `workspace` + local `ui`.
pub(crate) fn client_workspace_terminal(
    workspace: &HeadlessWorkspace,
    ui: &BTreeMap<ProjectId, WorkspaceUiState>,
) -> Option<heiko_ui_client::workspace_terminal::View> {
    if !matches!(workspace.route(), Route::Workspace) {
        return None;
    }
    let project = workspace.active_project_id()?;
    let snapshot = workspace.project_workspace(&project)?;
    if !matches!(
        snapshot.surface(),
        ProjectWorkspaceSurface::CombinedDiff
            | ProjectWorkspaceSurface::YourChanges
    ) || snapshot.repo_names.is_empty()
        || snapshot.repo_names.len() > 128
        || has_invalid_repo_name(&snapshot.repo_names)
    {
        return None;
    }
    let picker_open = snapshot.repo_names.len() > 1
        && ui
            .get(&project)
            .is_some_and(|view| view.terminal_picker_open);
    Some(heiko_ui_client::workspace_terminal::View {
        project: project.0,
        revision: snapshot.revision.to_string(),
        repositories: snapshot.repo_names.clone(),
        picker_open,
    })
}

pub(crate) fn accepts_client_workspace_terminal(
    workspace: &HeadlessWorkspace,
    ui: &BTreeMap<ProjectId, WorkspaceUiState>,
    terminal: &heiko_ui_client::workspace_terminal::Terminal,
) -> bool {
    client_workspace_terminal(workspace, ui)
        .and_then(|view| view.bind(terminal.action.clone()))
        .as_ref()
        == Some(terminal)
}

impl RuneShellState {
    pub(crate) fn workspace_ui_for(
        &self,
        project: &ProjectId,
    ) -> Option<&WorkspaceUiState> {
        self.workspace_ui.get(project)
    }

    pub(crate) fn workspace_ui_mut(
        &mut self,
        project: ProjectId,
    ) -> &mut WorkspaceUiState {
        self.workspace_ui.entry(project).or_default()
    }

    /// Selects a file on the active project's Workspace screen and queues a
    /// combined-diff fetch when on `CombinedDiff`.
    pub fn select_workspace_file(
        &mut self,
        selection: Option<(String, String)>,
    ) {
        let Some((project, snap)) = self.with_workspace(|ws| {
            let project = crate::state::resolve_workspace_project_id(ws)?;
            let snap = ws.project_workspace(&project)?.clone();
            Some((project, snap))
        }) else {
            return;
        };
        let ui = self.workspace_ui.entry(project).or_default();
        ui.sanitize(Some(&snap));
        match selection {
            None => ui.selected_file = None,
            Some((repo, path)) => {
                if file_exists_on_surface(
                    &snap,
                    ui.repo_filter.as_deref(),
                    ui.run_filter.as_ref(),
                    &repo,
                    &path,
                ) {
                    ui.selected_file = Some((repo.clone(), path.clone()));
                    if snap.surface() == ProjectWorkspaceSurface::CombinedDiff
                        && let Some(ev) =
                            ui.request_combined_diff(&snap, (repo, path))
                    {
                        self.pending_workspace_events.push(ev);
                    }
                }
            }
        }
    }

    /// Picks the target run for `Move to run` on the active project's Workspace screen.
    pub fn pick_workspace_target_run(&mut self, run: RunId) {
        let Some((project, snap)) = self.with_workspace(|ws| {
            let project = crate::state::resolve_workspace_project_id(ws)?;
            let snap = ws.project_workspace(&project)?.clone();
            Some((project, snap))
        }) else {
            return;
        };
        let ui = self.workspace_ui.entry(project).or_default();
        ui.sanitize(Some(&snap));
        if snap
            .runs
            .iter()
            .any(|e| e.run == run && !ui.effective_excluded(&snap, &e.run))
        {
            ui.target_run = Some(run);
        }
    }

    /// Sets the workspace commit title on the active project's Workspace screen.
    pub fn set_workspace_commit_title(&mut self, title: String) {
        let Some(project) =
            self.with_workspace(crate::state::resolve_workspace_project_id)
        else {
            return;
        };
        let clean = sanitize_single_line(&title);
        self.workspace_ui.entry(project).or_default().commit_title =
            clean.clone();
        self.edit_buffers
            .synced_mut(crate::SyncedField::WorkspaceCommitTitle)
            .pull_from_workspace(clean);
    }

    /// Returns `(repo_filter, run_filter, selected_file)` for `project`,
    /// sanitized against its live snapshot.
    pub fn workspace_selection_for(
        &self,
        project: &ProjectId,
    ) -> (Option<String>, Option<RunId>, Option<(String, String)>) {
        let snap =
            self.with_workspace(|ws| ws.project_workspace(project).cloned());
        let Some(snap) = snap else {
            return (None, None, None);
        };
        let default = WorkspaceUiState::default();
        let ui = self.workspace_ui.get(project).unwrap_or(&default);
        let repo_filter = ui.sanitized_repo_filter(&snap);
        let run_filter = ui.sanitized_run_filter(&snap);
        let selected_file = ui.sanitized_selected_file(
            &snap,
            repo_filter.as_deref(),
            run_filter.as_ref(),
        );
        (repo_filter, run_filter, selected_file)
    }

    pub(crate) fn dispatch_client_workspace_terminal(
        &mut self,
        terminal: &heiko_ui_client::workspace_terminal::Terminal,
    ) -> bool {
        use heiko_ui_client::workspace_terminal::Action;

        let Some((view, snap)) = self.with_workspace(|ws| {
            let view = client_workspace_terminal(ws, &self.workspace_ui)?;
            if view.bind(terminal.action.clone()).as_ref() != Some(terminal) {
                return None;
            }
            let project = ProjectId(terminal.project.clone());
            let snap = ws.project_workspace(&project)?.clone();
            Some((view, snap))
        }) else {
            return false;
        };
        let project = ProjectId(terminal.project.clone());
        let ui = self.workspace_ui.entry(project.clone()).or_default();
        match &terminal.action {
            Action::Open {} if view.repositories.len() > 1 => {
                ui.terminal_picker_open = !ui.terminal_picker_open;
            }
            Action::Open {} => {
                ui.terminal_picker_open = false;
                self.pending_workspace_events.push(
                    WorkspaceEvent::OpenProjectTerminal {
                        project,
                        repo: None,
                    },
                );
            }
            Action::Cancel {} => {
                ui.terminal_picker_open = false;
            }
            Action::Launch { repository } => {
                ui.terminal_picker_open = false;
                if repository
                    .as_ref()
                    .is_none_or(|name| snap.repo_names.contains(name))
                {
                    self.pending_workspace_events.push(
                        WorkspaceEvent::OpenProjectTerminal {
                            project,
                            repo: repository.clone(),
                        },
                    );
                }
            }
        }
        true
    }
}
