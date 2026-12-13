//! Bounded Workspace header, run rail, banners, empty state, and native launch
//! controls for one project.

use serde::{Deserialize, Serialize};

pub const LUAU_TYPES: &str = concat!(
    "export type WorkspaceRailSurface = \"empty_no_repos\" | \"conflicts\" | \"your_changes\" | \"combined_diff\"\n",
    "export type WorkspaceRailPrimaryAction = \"resolve_conflicts\" | \"move_to_run\" | \"open_terminal\"\n",
    "export type WorkspaceRailRunStatus = \"in_progress\" | \"in_review\"\n",
    "export type WorkspaceRailQueuedRoute = {\n",
    "    read target_run: string,\n",
    "    read commit_title: string,\n",
    "    read file_count: number,\n",
    "}\n",
    "export type WorkspaceRailRunRow = {\n",
    "    read id: string,\n",
    "    read revision: string,\n",
    "    read title: string,\n",
    "    read status: WorkspaceRailRunStatus,\n",
    "    read running: boolean,\n",
    "    read excluded: boolean,\n",
    "    read optimistic_pending: boolean,\n",
    "    read touched_repos: { read [number]: string },\n",
    "    read conflicted: boolean,\n",
    "    read needs_rebase: boolean,\n",
    "    read main_conflict_paths: { read [number]: string },\n",
    "    read queued_route: WorkspaceRailQueuedRoute?,\n",
    "}\n",
    "export type WorkspaceRailOmittedFile = {\n",
    "    read repo: string,\n",
    "    read path: string,\n",
    "    read size: number,\n",
    "    read max_size: number,\n",
    "}\n",
    "export type WorkspaceRailRepoError = {\n",
    "    read repo: string,\n",
    "    read message: string,\n",
    "}\n",
    "export type WorkspaceRailOriginSync = {\n",
    "    read up_to_date: boolean,\n",
    "    read behind_commits: number,\n",
    "}\n",
    "export type WorkspaceRailMoveFeedback =\n",
    "    | { read kind: \"pending\", read target_run: string, read target_title: string }\n",
    "    | { read kind: \"queued\", read target_run: string, read target_title: string, read file_count: number }\n",
    "    | { read kind: \"applied\", read target_run: string, read target_title: string }\n",
    "    | { read kind: \"failed\", read target_run: string, read target_title: string, read message: string }\n",
    "export type WorkspaceRailExtractOutcome =\n",
    "    | { read kind: \"pending\" }\n",
    "    | { read kind: \"created\", read run: string, read title: string, read file_count: number }\n",
    "    | { read kind: \"failed\", read message: string }\n",
    "export type WorkspaceRail = {\n",
    "    read revision: string,\n",
    "    read controls_revision: string,\n",
    "    read picker_revision: string,\n",
    "    read project: string,\n",
    "    read snapshot_loaded: boolean,\n",
    "    read surface: WorkspaceRailSurface,\n",
    "    read primary_action: WorkspaceRailPrimaryAction?,\n",
    "    read can_open_terminal: boolean,\n",
    "    read can_open_editor: boolean,\n",
    "    read resolving_with_agent: boolean,\n",
    "    read terminal_picker_open: boolean,\n",
    "    read has_dirty: boolean,\n",
    "    read dirty_added: number,\n",
    "    read dirty_removed: number,\n",
    "    read user_commits_above_megamerge: number,\n",
    "    read repo_names: { read [number]: string },\n",
    "    read included_run_count: number,\n",
    "    read runs: { read [number]: WorkspaceRailRunRow },\n",
    "    read origin_sync: WorkspaceRailOriginSync,\n",
    "    read last_notice: string?,\n",
    "    read repo_errors: { read [number]: WorkspaceRailRepoError },\n",
    "    read omitted_large_files: { read [number]: WorkspaceRailOmittedFile },\n",
    "    read move_feedback: WorkspaceRailMoveFeedback?,\n",
    "    read extract_outcome: WorkspaceRailExtractOutcome?,\n",
    "    read has_surface: boolean,\n",
    "}\n",
    "export type WorkspaceRailAction =\n",
    "    | { read kind: \"toggle_exclude\", read run: string }\n",
    "    | { read kind: \"open_run\", read run: string }\n",
    "    | { read kind: \"rebase_run\", read run: string }\n",
    "    | { read kind: \"cancel_queued_route\" }\n",
    "    | { read kind: \"retry_refresh\" }\n",
    "    | { read kind: \"update_from_main\" }\n",
    "    | { read kind: \"resolve_with_agent\" }\n",
    "    | { read kind: \"open_terminal\" }\n",
    "    | { read kind: \"launch_terminal\", read repo: string? }\n",
    "    | { read kind: \"close_terminal_picker\" }\n",
    "    | { read kind: \"open_editor\" }\n",
    "    | { read kind: \"add_repositories\" }\n",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Surface {
    EmptyNoRepos,
    Conflicts,
    YourChanges,
    CombinedDiff,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrimaryAction {
    ResolveConflicts,
    MoveToRun,
    OpenTerminal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    InProgress,
    InReview,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueuedRoute {
    pub target_run: String,
    pub commit_title: String,
    pub file_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunRow {
    pub id: String,
    pub revision: String,
    pub title: String,
    pub status: RunStatus,
    pub running: bool,
    pub excluded: bool,
    pub optimistic_pending: bool,
    pub touched_repos: Vec<String>,
    pub conflicted: bool,
    pub needs_rebase: bool,
    pub main_conflict_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_route: Option<QueuedRoute>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OmittedFile {
    pub repo: String,
    pub path: String,
    pub size: u64,
    pub max_size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepoError {
    pub repo: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OriginSync {
    pub up_to_date: bool,
    pub behind_commits: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MoveFeedback {
    Pending {
        target_run: String,
        target_title: String,
    },
    Queued {
        target_run: String,
        target_title: String,
        file_count: usize,
    },
    Applied {
        target_run: String,
        target_title: String,
    },
    Failed {
        target_run: String,
        target_title: String,
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExtractOutcome {
    Pending {},
    Created {
        run: String,
        title: String,
        file_count: usize,
    },
    Failed {
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub controls_revision: String,
    pub picker_revision: String,
    pub project: String,
    pub snapshot_loaded: bool,
    pub surface: Surface,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_action: Option<PrimaryAction>,
    pub can_open_terminal: bool,
    pub can_open_editor: bool,
    pub resolving_with_agent: bool,
    pub terminal_picker_open: bool,
    pub has_dirty: bool,
    pub dirty_added: usize,
    pub dirty_removed: usize,
    pub user_commits_above_megamerge: usize,
    pub repo_names: Vec<String>,
    pub included_run_count: usize,
    pub runs: Vec<RunRow>,
    pub origin_sync: OriginSync,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_notice: Option<String>,
    pub repo_errors: Vec<RepoError>,
    pub omitted_large_files: Vec<OmittedFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub move_feedback: Option<MoveFeedback>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extract_outcome: Option<ExtractOutcome>,
    pub has_surface: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    ToggleExclude {
        run: String,
    },
    OpenRun {
        run: String,
    },
    RebaseRun {
        run: String,
    },
    CancelQueuedRoute {},
    RetryRefresh {},
    UpdateFromMain {},
    ResolveWithAgent {},
    OpenTerminal {},
    LaunchTerminal {
        #[serde(default)]
        repo: Option<String>,
    },
    CloseTerminalPicker {},
    OpenEditor {},
    AddRepositories {},
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let revision = match &action {
            Action::ToggleExclude { run } => {
                &self.runs.iter().find(|row| row.id == *run)?.revision
            }
            Action::OpenRun { run } => {
                if let Some(row) = self.runs.iter().find(|row| row.id == *run) {
                    &row.revision
                } else {
                    let from_move = matches!(
                        &self.move_feedback,
                        Some(MoveFeedback::Applied { target_run, .. })
                            if target_run == run
                    );
                    let from_extract = matches!(
                        &self.extract_outcome,
                        Some(ExtractOutcome::Created { run: created, .. })
                            if created == run
                    );
                    if !from_move && !from_extract {
                        return None;
                    }
                    &self.controls_revision
                }
            }
            Action::RebaseRun { run } => {
                let row = self.runs.iter().find(|row| row.id == *run)?;
                if row.excluded || row.main_conflict_paths.is_empty() {
                    return None;
                }
                &row.revision
            }
            Action::CancelQueuedRoute {} => {
                if !self.runs.iter().any(|row| row.queued_route.is_some()) {
                    return None;
                }
                &self.controls_revision
            }
            Action::RetryRefresh {} => {
                if self.repo_errors.is_empty() {
                    return None;
                }
                &self.controls_revision
            }
            Action::UpdateFromMain {} => {
                if !self.snapshot_loaded
                    || self.surface == Surface::EmptyNoRepos
                {
                    return None;
                }
                &self.controls_revision
            }
            Action::ResolveWithAgent {} => {
                if self.surface != Surface::Conflicts
                    || self.resolving_with_agent
                {
                    return None;
                }
                &self.controls_revision
            }
            Action::OpenTerminal {} => {
                if !self.can_open_terminal
                    || !self.snapshot_loaded
                    || self.surface == Surface::EmptyNoRepos
                {
                    return None;
                }
                &self.picker_revision
            }
            Action::LaunchTerminal { repo } => {
                if !self.can_open_terminal || !self.terminal_picker_open {
                    return None;
                }
                if let Some(name) = repo
                    && !self.repo_names.iter().any(|entry| entry == name)
                {
                    return None;
                }
                &self.picker_revision
            }
            Action::CloseTerminalPicker {} => {
                if !self.terminal_picker_open {
                    return None;
                }
                &self.picker_revision
            }
            Action::OpenEditor {} => {
                if !self.can_open_editor
                    || !self.snapshot_loaded
                    || self.surface == Surface::EmptyNoRepos
                    || self.surface == Surface::Conflicts
                {
                    return None;
                }
                &self.picker_revision
            }
            Action::AddRepositories {} => {
                if self.surface != Surface::EmptyNoRepos {
                    return None;
                }
                &self.controls_revision
            }
        };
        Some(Binding {
            action,
            revision: revision.clone(),
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_view() -> View {
        View {
            revision: "rev-1".into(),
            controls_revision: "ctrl-1".into(),
            picker_revision: "pick-1".into(),
            project: "work".into(),
            snapshot_loaded: true,
            surface: Surface::CombinedDiff,
            primary_action: Some(PrimaryAction::OpenTerminal),
            can_open_terminal: true,
            can_open_editor: true,
            resolving_with_agent: false,
            terminal_picker_open: true,
            has_dirty: false,
            dirty_added: 0,
            dirty_removed: 0,
            user_commits_above_megamerge: 0,
            repo_names: vec!["api".into(), "web".into()],
            included_run_count: 1,
            runs: vec![RunRow {
                id: "run-1".into(),
                revision: "row-1".into(),
                title: "Add backoff".into(),
                status: RunStatus::InProgress,
                running: true,
                excluded: false,
                optimistic_pending: false,
                touched_repos: vec!["api".into()],
                conflicted: false,
                needs_rebase: false,
                main_conflict_paths: vec!["src/lib.rs".into()],
                queued_route: Some(QueuedRoute {
                    target_run: "run-1".into(),
                    commit_title: "Fix".into(),
                    file_count: 2,
                }),
            }],
            origin_sync: OriginSync {
                up_to_date: true,
                behind_commits: 0,
            },
            last_notice: None,
            repo_errors: vec![RepoError {
                repo: "web".into(),
                message: "offline".into(),
            }],
            omitted_large_files: Vec::new(),
            move_feedback: None,
            extract_outcome: None,
            has_surface: true,
        }
    }

    #[test]
    fn workspace_rail_binds_valid_actions_and_rejects_stale_or_invalid_targets()
    {
        let view = sample_view();
        let toggle = view
            .bind(Action::ToggleExclude {
                run: "run-1".into(),
            })
            .unwrap();
        let open = view
            .bind(Action::OpenRun {
                run: "run-1".into(),
            })
            .unwrap();
        let rebase = view
            .bind(Action::RebaseRun {
                run: "run-1".into(),
            })
            .unwrap();
        let cancel_q = view.bind(Action::CancelQueuedRoute {}).unwrap();
        let retry = view.bind(Action::RetryRefresh {}).unwrap();
        let update = view.bind(Action::UpdateFromMain {}).unwrap();
        let open_term = view.bind(Action::OpenTerminal {}).unwrap();
        let launch_web = view
            .bind(Action::LaunchTerminal {
                repo: Some("web".into()),
            })
            .unwrap();
        let launch_root =
            view.bind(Action::LaunchTerminal { repo: None }).unwrap();
        let close_picker = view.bind(Action::CloseTerminalPicker {}).unwrap();
        let open_editor = view.bind(Action::OpenEditor {}).unwrap();

        assert!(view.admits(&toggle));
        assert!(view.admits(&open));
        assert!(view.admits(&rebase));
        assert!(view.admits(&cancel_q));
        assert!(view.admits(&retry));
        assert!(view.admits(&update));
        assert!(view.admits(&open_term));
        assert!(view.admits(&launch_web));
        assert!(view.admits(&launch_root));
        assert!(view.admits(&close_picker));
        assert!(view.admits(&open_editor));

        assert!(view.bind(Action::ResolveWithAgent {}).is_none());
        assert!(view.bind(Action::AddRepositories {}).is_none());
        assert!(
            view.bind(Action::LaunchTerminal {
                repo: Some("missing".into()),
            })
            .is_none()
        );

        let mut reordered = view.clone();
        reordered.picker_revision = "pick-2".into();
        reordered.repo_names = vec!["web".into(), "api".into()];
        assert!(!reordered.admits(&launch_web));
        assert!(!reordered.admits(&open_editor));

        let mut excluded = view;
        excluded.runs[0].excluded = true;
        excluded.runs[0].revision = "row-2".into();
        assert!(!excluded.admits(&toggle));
        assert!(
            excluded
                .bind(Action::RebaseRun {
                    run: "run-1".into(),
                })
                .is_none()
        );
    }
}
