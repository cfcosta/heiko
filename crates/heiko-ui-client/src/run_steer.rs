//! Typed active-run steering, cancel, pending-message recovery, and ended-run
//! bar contract for a selected run (issue #345).

use serde::{Deserialize, Serialize};

pub const LUAU_TYPES: &str = concat!(
    "export type PendingSteerStatus =\n",
    "    | { read kind: \"sending\" }\n",
    "    | { read kind: \"queued\" }\n",
    "    | { read kind: \"cancelled\" }\n",
    "    | { read kind: \"failed\", read error: string }\n",
    "export type PendingSteerRow = {\n",
    "    read id: number,\n",
    "    read request: string,\n",
    "    read text: string,\n",
    "    read image_labels: { read [number]: string },\n",
    "    read status: PendingSteerStatus,\n",
    "    read recoverable: boolean,\n",
    "}\n",
    "export type EndedBar = {\n",
    "    read headline: string,\n",
    "    read parent_run: string?,\n",
    "}\n",
    "export type RunSteer = {\n",
    "    read run: string,\n",
    "    read project: string,\n",
    "    read revision: string,\n",
    "    read offline: boolean,\n",
    "    read can_cancel: boolean,\n",
    "    read cancelling: boolean,\n",
    "    read pending: { read [number]: PendingSteerRow },\n",
    "    read ended: EndedBar?,\n",
    "}\n",
    "export type RunSteerAction =\n",
    "    | { read kind: \"cancel_run\", read run: string, read revision: string }\n",
    "    | { read kind: \"recover_steer\", read run: string, read steer_id: number, read revision: string }\n",
    "    | { read kind: \"dismiss_steer\", read run: string, read steer_id: number, read revision: string }\n",
    "    | { read kind: \"open_parent_run\", read run: string, read revision: string }\n",
    "    | { read kind: \"start_new_run\", read revision: string }\n",
);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PendingSteerStatus {
    Sending,
    Queued,
    Cancelled,
    Failed { error: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingSteerRow {
    pub id: u64,
    pub request: String,
    pub text: String,
    pub image_labels: Vec<String>,
    pub status: PendingSteerStatus,
    pub recoverable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndedBar {
    pub headline: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_run: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub run: String,
    pub project: String,
    pub revision: String,
    pub offline: bool,
    pub can_cancel: bool,
    pub cancelling: bool,
    pub pending: Vec<PendingSteerRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<EndedBar>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    CancelRun {
        run: String,
        revision: String,
    },
    RecoverSteer {
        run: String,
        steer_id: u64,
        revision: String,
    },
    DismissSteer {
        run: String,
        steer_id: u64,
        revision: String,
    },
    OpenParentRun {
        run: String,
        revision: String,
    },
    StartNewRun {
        revision: String,
    },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let allowed = match &action {
            Action::CancelRun { run, revision } => {
                *revision == self.revision
                    && *run == self.run
                    && !self.offline
                    && self.can_cancel
                    && !self.cancelling
                    && self.ended.is_none()
            }
            Action::RecoverSteer {
                run,
                steer_id,
                revision,
            }
            | Action::DismissSteer {
                run,
                steer_id,
                revision,
            } => {
                *revision == self.revision
                    && *run == self.run
                    && self
                        .pending
                        .iter()
                        .any(|row| row.id == *steer_id && row.recoverable)
            }
            Action::OpenParentRun { run, revision } => {
                *revision == self.revision
                    && self
                        .ended
                        .as_ref()
                        .and_then(|ended| ended.parent_run.as_deref())
                        == Some(run.as_str())
            }
            Action::StartNewRun { revision } => {
                *revision == self.revision && self.ended.is_some()
            }
        };
        allowed.then(|| Binding {
            action,
            revision: self.revision.clone(),
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        binding.revision == self.revision
            && self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_live_view() -> View {
        View {
            run: "run-alpha".into(),
            project: "work".into(),
            revision: "rev-1".into(),
            offline: false,
            can_cancel: true,
            cancelling: false,
            pending: vec![
                PendingSteerRow {
                    id: 1,
                    request: "req-1".into(),
                    text: "still sending".into(),
                    image_labels: Vec::new(),
                    status: PendingSteerStatus::Sending,
                    recoverable: false,
                },
                PendingSteerRow {
                    id: 2,
                    request: "req-2".into(),
                    text: "queued steer".into(),
                    image_labels: vec!["shot.png".into()],
                    status: PendingSteerStatus::Queued,
                    recoverable: false,
                },
                PendingSteerRow {
                    id: 3,
                    request: "req-3".into(),
                    text: "failed steer".into(),
                    image_labels: Vec::new(),
                    status: PendingSteerStatus::Failed {
                        error: "denied".into(),
                    },
                    recoverable: true,
                },
                PendingSteerRow {
                    id: 4,
                    request: "req-4".into(),
                    text: "cancelled steer".into(),
                    image_labels: Vec::new(),
                    status: PendingSteerStatus::Cancelled,
                    recoverable: true,
                },
            ],
            ended: None,
        }
    }

    #[test]
    fn run_steer_binds_valid_actions_and_rejects_stale_offline_or_mismatched_targets()
     {
        let view = sample_live_view();

        let cancel = view
            .bind(Action::CancelRun {
                run: "run-alpha".into(),
                revision: "rev-1".into(),
            })
            .unwrap();
        let recover = view
            .bind(Action::RecoverSteer {
                run: "run-alpha".into(),
                steer_id: 3,
                revision: "rev-1".into(),
            })
            .unwrap();
        let dismiss = view
            .bind(Action::DismissSteer {
                run: "run-alpha".into(),
                steer_id: 4,
                revision: "rev-1".into(),
            })
            .unwrap();

        assert!(view.admits(&cancel));
        assert!(view.admits(&recover));
        assert!(view.admits(&dismiss));

        // Non-recoverable rows (Sending / Queued) cannot be recovered or dismissed.
        assert!(
            view.bind(Action::RecoverSteer {
                run: "run-alpha".into(),
                steer_id: 1,
                revision: "rev-1".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::DismissSteer {
                run: "run-alpha".into(),
                steer_id: 2,
                revision: "rev-1".into(),
            })
            .is_none()
        );

        // Wrong run or stale revision is rejected.
        assert!(
            view.bind(Action::CancelRun {
                run: "run-beta".into(),
                revision: "rev-1".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::CancelRun {
                run: "run-alpha".into(),
                revision: "rev-stale".into(),
            })
            .is_none()
        );

        // Ended-only actions are rejected while live.
        assert!(
            view.bind(Action::StartNewRun {
                revision: "rev-1".into(),
            })
            .is_none()
        );

        // Offline blocks cancel while keeping local steer recovery/dismiss available.
        let mut offline = view.clone();
        offline.offline = true;
        offline.revision = "rev-2".into();
        assert!(!offline.admits(&cancel));
        assert!(
            offline
                .bind(Action::CancelRun {
                    run: "run-alpha".into(),
                    revision: "rev-2".into(),
                })
                .is_none()
        );
        assert!(
            offline
                .bind(Action::RecoverSteer {
                    run: "run-alpha".into(),
                    steer_id: 3,
                    revision: "rev-2".into(),
                })
                .is_some()
        );

        // Cancelling in-flight blocks double-cancel.
        let mut cancelling = view.clone();
        cancelling.cancelling = true;
        cancelling.revision = "rev-3".into();
        assert!(!cancelling.admits(&cancel));
        assert!(
            cancelling
                .bind(Action::CancelRun {
                    run: "run-alpha".into(),
                    revision: "rev-3".into(),
                })
                .is_none()
        );

        // Ended run admits OpenParentRun (when parent exists) and StartNewRun, rejects CancelRun.
        let ended = View {
            run: "run-child".into(),
            project: "work".into(),
            revision: "rev-4".into(),
            offline: false,
            can_cancel: false,
            cancelling: false,
            pending: Vec::new(),
            ended: Some(EndedBar {
                headline:
                    "Landed on its parent. This run takes no more messages."
                        .into(),
                parent_run: Some("run-parent".into()),
            }),
        };
        let open_parent = ended
            .bind(Action::OpenParentRun {
                run: "run-parent".into(),
                revision: "rev-4".into(),
            })
            .unwrap();
        let start_new = ended
            .bind(Action::StartNewRun {
                revision: "rev-4".into(),
            })
            .unwrap();
        assert!(ended.admits(&open_parent));
        assert!(ended.admits(&start_new));
        assert!(
            ended
                .bind(Action::OpenParentRun {
                    run: "run-other".into(),
                    revision: "rev-4".into(),
                })
                .is_none()
        );
        assert!(
            ended
                .bind(Action::CancelRun {
                    run: "run-child".into(),
                    revision: "rev-4".into(),
                })
                .is_none()
        );
    }

    #[test]
    fn run_steer_action_rejects_unknown_fields() {
        let bad = serde_json::json!({
            "kind": "cancel_run",
            "run": "run-alpha",
            "revision": "rev-1",
            "force": true,
        });
        assert!(serde_json::from_value::<Action>(bad).is_err());
    }
}
