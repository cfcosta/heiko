//! Typed turn checkpoints and fork failure recovery contract for a selected run.

use serde::{Deserialize, Serialize};

pub const LUAU_TYPES: &str = r#"
export type TurnCheckpoint = {
    read id: string,
    read turn: number,
    read can_fork: boolean,
    read label: string,
}
export type FailedForkBanner = {
    read request: string,
    read turn: number?,
    read error: string,
    read prompt: string,
    read can_edit: boolean,
}
export type RunFork = {
    read run: string,
    read revision: string,
    read status_label: string?,
    read pending_request: string?,
    read checkpoints: { read [number]: TurnCheckpoint },
    read failure: FailedForkBanner?,
}
export type RunForkAction =
    | { read kind: "fork_at", read item: string, read turn: number }
    | { read kind: "retry", read request: string }
    | { read kind: "edit_draft", read request: string }
    | { read kind: "dismiss", read request: string }
"#;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnCheckpoint {
    pub id: String,
    pub turn: u32,
    pub can_fork: bool,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FailedForkBanner {
    pub request: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<u32>,
    pub error: String,
    pub prompt: String,
    pub can_edit: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub run: String,
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_request: Option<String>,
    pub checkpoints: Vec<TurnCheckpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<FailedForkBanner>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    ForkAt { item: String, turn: u32 },
    Retry { request: String },
    EditDraft { request: String },
    Dismiss { request: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub run: String,
    pub revision: String,
    pub action: Action,
}

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let allowed = match &action {
            Action::ForkAt { item, turn } => {
                self.pending_request.is_none()
                    && self.failure.is_none()
                    && self.checkpoints.iter().any(|checkpoint| {
                        checkpoint.id == *item
                            && checkpoint.turn == *turn
                            && checkpoint.can_fork
                    })
            }
            Action::Retry { request } | Action::Dismiss { request } => self
                .failure
                .as_ref()
                .is_some_and(|failure| failure.request == *request),
            Action::EditDraft { request } => {
                self.failure.as_ref().is_some_and(|failure| {
                    failure.request == *request && failure.can_edit
                })
            }
        };
        allowed.then(|| Binding {
            run: self.run.clone(),
            revision: self.revision.clone(),
            action,
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        binding.run == self.run
            && binding.revision == self.revision
            && self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idle_view() -> View {
        View {
            run: "run-a".into(),
            revision: "rev-1".into(),
            status_label: None,
            pending_request: None,
            checkpoints: vec![
                TurnCheckpoint {
                    id: "item:turn-1".into(),
                    turn: 1,
                    can_fork: true,
                    label: "Fork here".into(),
                },
                TurnCheckpoint {
                    id: "item:turn-2".into(),
                    turn: 2,
                    can_fork: true,
                    label: "Fork here".into(),
                },
            ],
            failure: None,
        }
    }

    #[test]
    fn run_fork_binds_and_rejects_stale_pending_and_mismatched_actions() {
        let idle = idle_view();

        let fork_t1 = idle
            .bind(Action::ForkAt {
                item: "item:turn-1".into(),
                turn: 1,
            })
            .expect("idle checkpoint binds");
        assert!(idle.admits(&fork_t1));

        // Mismatched turn or item ID is rejected.
        assert!(
            idle.bind(Action::ForkAt {
                item: "item:turn-1".into(),
                turn: 2,
            })
            .is_none()
        );
        assert!(
            idle.bind(Action::ForkAt {
                item: "item:missing".into(),
                turn: 1,
            })
            .is_none()
        );

        // Retry/edit/dismiss require an active failure.
        assert!(
            idle.bind(Action::Retry {
                request: "req-1".into(),
            })
            .is_none()
        );
        assert!(
            idle.bind(Action::EditDraft {
                request: "req-1".into(),
            })
            .is_none()
        );
        assert!(
            idle.bind(Action::Dismiss {
                request: "req-1".into(),
            })
            .is_none()
        );

        // Switching run or revision invalidates prior bindings.
        let mut other_run = idle.clone();
        other_run.run = "run-b".into();
        assert!(!other_run.admits(&fork_t1));

        let mut reordered = idle.clone();
        reordered.revision = "rev-2".into();
        reordered.checkpoints.swap(0, 1);
        assert!(!reordered.admits(&fork_t1));

        // Pending fork blocks ForkAt.
        let mut pending = idle.clone();
        pending.status_label = Some("Forking…".into());
        pending.pending_request = Some("req-1".into());
        assert!(
            pending
                .bind(Action::ForkAt {
                    item: "item:turn-1".into(),
                    turn: 1,
                })
                .is_none()
        );
        assert!(!pending.admits(&fork_t1));

        // Failed fork admits matching Retry/EditDraft/Dismiss and blocks ForkAt.
        let mut failed = idle;
        failed.revision = "rev-3".into();
        failed.status_label = Some("Fork failed".into());
        failed.failure = Some(FailedForkBanner {
            request: "req-1".into(),
            turn: Some(1),
            error: "offline".into(),
            prompt: "inspect index".into(),
            can_edit: true,
        });
        assert!(
            failed
                .bind(Action::ForkAt {
                    item: "item:turn-1".into(),
                    turn: 1,
                })
                .is_none()
        );
        let retry = failed
            .bind(Action::Retry {
                request: "req-1".into(),
            })
            .expect("retry binds");
        let edit = failed
            .bind(Action::EditDraft {
                request: "req-1".into(),
            })
            .expect("edit binds");
        let dismiss = failed
            .bind(Action::Dismiss {
                request: "req-1".into(),
            })
            .expect("dismiss binds");
        assert!(failed.admits(&retry));
        assert!(failed.admits(&edit));
        assert!(failed.admits(&dismiss));

        // Wrong request ID is rejected.
        assert!(
            failed
                .bind(Action::Retry {
                    request: "req-stale".into(),
                })
                .is_none()
        );
        assert!(
            failed
                .bind(Action::Dismiss {
                    request: "req-stale".into(),
                })
                .is_none()
        );

        // EditDraft requires can_edit == true.
        let mut uneditable = failed;
        uneditable.failure.as_mut().unwrap().can_edit = false;
        assert!(
            uneditable
                .bind(Action::EditDraft {
                    request: "req-1".into(),
                })
                .is_none()
        );
        assert!(
            uneditable
                .bind(Action::Retry {
                    request: "req-1".into(),
                })
                .is_some()
        );
        assert!(
            uneditable
                .bind(Action::Dismiss {
                    request: "req-1".into(),
                })
                .is_some()
        );
    }
}
