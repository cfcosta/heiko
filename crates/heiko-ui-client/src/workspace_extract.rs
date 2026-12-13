//! Bounded Workspace `Start new run from changes` read model and correlated
//! action contract (#352).

use serde::{Deserialize, Serialize};

pub const LUAU_TYPES: &str = concat!(
    "export type WorkspaceExtractPhase = \"idle\" | \"pending\" | \"created\" | \"failed\"\n",
    "export type WorkspaceExtractModelRef = {\n",
    "    read model: string,\n",
    "    read effort: string,\n",
    "    read speed: string,\n",
    "}\n",
    "export type WorkspaceExtract = {\n",
    "    read project: string,\n",
    "    read snapshot_revision: number,\n",
    "    read revision: string,\n",
    "    read can_start: boolean,\n",
    "    read phase: WorkspaceExtractPhase,\n",
    "    read model: WorkspaceExtractModelRef?,\n",
    "    read request_id: string?,\n",
    "    read created_run: string?,\n",
    "    read created_title: string?,\n",
    "    read file_count: number,\n",
    "    read error: string?,\n",
    "}\n",
    "export type WorkspaceExtractAction =\n",
    "    | { read kind: \"start\", read project: string, read snapshot_revision: number }\n",
    "    | { read kind: \"open_created_run\", read project: string, read run: string, read request_id: string? }\n",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtractPhase {
    Idle,
    Pending,
    Created,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelRef {
    pub model: String,
    pub effort: String,
    pub speed: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub project: String,
    pub snapshot_revision: u64,
    pub revision: String,
    pub can_start: bool,
    pub phase: ExtractPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_title: Option<String>,
    pub file_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Start {
        project: String,
        snapshot_revision: u64,
    },
    OpenCreatedRun {
        project: String,
        run: String,
        #[serde(default)]
        request_id: Option<String>,
    },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.project.is_empty() || self.revision.is_empty() {
            return None;
        }
        let allowed = match &action {
            Action::Start {
                project,
                snapshot_revision,
            } => {
                self.can_start
                    && self.phase != ExtractPhase::Pending
                    && project == &self.project
                    && *snapshot_revision == self.snapshot_revision
            }
            Action::OpenCreatedRun {
                project,
                run,
                request_id,
            } => {
                self.phase == ExtractPhase::Created
                    && project == &self.project
                    && !run.is_empty()
                    && self.created_run.as_deref() == Some(run.as_str())
                    && request_id == &self.request_id
            }
        };
        allowed.then(|| Binding {
            action,
            revision: self.revision.clone(),
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idle_view() -> View {
        View {
            project: "work".into(),
            snapshot_revision: 7,
            revision: "rev-1".into(),
            can_start: true,
            phase: ExtractPhase::Idle,
            model: Some(ModelRef {
                model: "gpt-5".into(),
                effort: "medium".into(),
                speed: "standard".into(),
            }),
            request_id: None,
            created_run: None,
            created_title: None,
            file_count: 2,
            error: None,
        }
    }

    #[test]
    fn workspace_extract_binds_start_and_rejects_pending_or_stale_snapshots() {
        let view = idle_view();
        let start = view
            .bind(Action::Start {
                project: "work".into(),
                snapshot_revision: 7,
            })
            .unwrap();
        assert!(view.admits(&start));

        // Wrong project or snapshot revision cannot bind.
        assert!(
            view.bind(Action::Start {
                project: "home".into(),
                snapshot_revision: 7,
            })
            .is_none()
        );
        assert!(
            view.bind(Action::Start {
                project: "work".into(),
                snapshot_revision: 8,
            })
            .is_none()
        );
        assert!(
            view.bind(Action::OpenCreatedRun {
                project: "work".into(),
                run: "ours".into(),
                request_id: None,
            })
            .is_none()
        );

        // Pending phase or unavailable control rejects Start and invalidates prior binding.
        let mut pending = view.clone();
        pending.phase = ExtractPhase::Pending;
        pending.can_start = false;
        pending.request_id = Some("req-1".into());
        pending.revision = "rev-2".into();
        assert!(!pending.admits(&start));
        assert!(
            pending
                .bind(Action::Start {
                    project: "work".into(),
                    snapshot_revision: 7,
                })
                .is_none()
        );

        // Failed phase re-enables Start when can_start is true.
        let mut failed = view;
        failed.phase = ExtractPhase::Failed;
        failed.request_id = Some("req-1".into());
        failed.error = Some("offline".into());
        failed.revision = "rev-3".into();
        assert!(!failed.admits(&start));
        let retry = failed
            .bind(Action::Start {
                project: "work".into(),
                snapshot_revision: 7,
            })
            .unwrap();
        assert!(failed.admits(&retry));
    }

    #[test]
    fn workspace_extract_binds_open_created_run_only_for_matching_request() {
        let mut view = idle_view();
        view.phase = ExtractPhase::Created;
        view.can_start = false;
        view.request_id = Some("req-42".into());
        view.created_run = Some("run-ours".into());
        view.created_title = Some("Clamp retry-after".into());
        view.revision = "rev-created".into();

        let open = view
            .bind(Action::OpenCreatedRun {
                project: "work".into(),
                run: "run-ours".into(),
                request_id: Some("req-42".into()),
            })
            .unwrap();
        assert!(view.admits(&open));

        // Wrong run, wrong project, or mismatched request_id are rejected.
        assert!(
            view.bind(Action::OpenCreatedRun {
                project: "work".into(),
                run: "run-peer".into(),
                request_id: Some("req-42".into()),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::OpenCreatedRun {
                project: "home".into(),
                run: "run-ours".into(),
                request_id: Some("req-42".into()),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::OpenCreatedRun {
                project: "work".into(),
                run: "run-ours".into(),
                request_id: Some("req-old".into()),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::OpenCreatedRun {
                project: "work".into(),
                run: "run-ours".into(),
                request_id: None,
            })
            .is_none()
        );
    }
}
