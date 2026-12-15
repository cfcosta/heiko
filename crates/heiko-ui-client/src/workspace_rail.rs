//! Bounded Workspace header, run rail, banners, empty state, and native launch
//! controls for one project.

use serde::{Deserialize, Serialize};

pub const LUAU_TYPES: &str = include_str!("../luau_types/workspace_rail.luau");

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
        Some(Binding::new(revision, action))
    }
}

crate::common::impl_bound_slice!(View, Action);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_kit::assert_bind_admits_and_rejects_stale;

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
        for (action, rev) in [
            (
                Action::OpenRun {
                    run: "run-1".into(),
                },
                "row-1",
            ),
            (
                Action::RebaseRun {
                    run: "run-1".into(),
                },
                "row-1",
            ),
            (Action::CancelQueuedRoute {}, "ctrl-1"),
            (Action::RetryRefresh {}, "ctrl-1"),
            (Action::UpdateFromMain {}, "ctrl-1"),
            (Action::OpenTerminal {}, "pick-1"),
            (Action::LaunchTerminal { repo: None }, "pick-1"),
            (Action::CloseTerminalPicker {}, "pick-1"),
        ] {
            assert_bind_admits_and_rejects_stale(&view, action, rev);
        }
        let toggle = assert_bind_admits_and_rejects_stale(
            &view,
            Action::ToggleExclude {
                run: "run-1".into(),
            },
            "row-1",
        );
        let launch_web = assert_bind_admits_and_rejects_stale(
            &view,
            Action::LaunchTerminal {
                repo: Some("web".into()),
            },
            "pick-1",
        );
        let open_editor = assert_bind_admits_and_rejects_stale(
            &view,
            Action::OpenEditor {},
            "pick-1",
        );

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
