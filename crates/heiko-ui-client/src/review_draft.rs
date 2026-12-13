//! Bounded read model and actions for pull request writing and per-repository
//! draft editing on the Review & ship screen (issue #357).

use serde::{Deserialize, Serialize};

pub const MAX_REPOS: usize = 32;

pub const LUAU_TYPES: &str = concat!(
    "export type ReviewDraftWriteState =\n",
    "    | { read kind: \"unavailable\" }\n",
    "    | { read kind: \"ready\" }\n",
    "    | { read kind: \"writing\" }\n",
    "    | { read kind: \"failed\", read message: string }\n",
    "export type ReviewDraftRepo = {\n",
    "    read repo: string,\n",
    "    read name: string,\n",
    "    read head_branch: string,\n",
    "    read base_branch: string,\n",
    "    read draft_revision: string,\n",
    "    read editable: boolean,\n",
    "    read title_slot: string,\n",
    "    read body_slot: string,\n",
    "    read title: string,\n",
    "    read body: string,\n",
    "    read state_label: string?,\n",
    "}\n",
    "export type ReviewDraft = {\n",
    "    read run: string,\n",
    "    read revision: string,\n",
    "    read draft_revision: string,\n",
    "    read write_state: ReviewDraftWriteState,\n",
    "    read can_write: boolean,\n",
    "    read write_label: string,\n",
    "    read error: string?,\n",
    "    read repos: { read [number]: ReviewDraftRepo },\n",
    "}\n",
    "export type ReviewDraftAction =\n",
    "    | { read kind: \"write\", read run: string, read revision: string, read draft_revision: string }\n",
);

/// Canonical native title input slot name scoped to `(run, repo)`.
pub fn title_slot_name(run: &str, repo: &str) -> String {
    format!("native/pr-title/{run}/{repo}")
}

/// Canonical native body input slot name scoped to `(run, repo)`.
pub fn body_slot_name(run: &str, repo: &str) -> String {
    format!("native/pr-body/{run}/{repo}")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WriteState {
    Unavailable {},
    Ready {},
    Writing {},
    Failed { message: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepoDraft {
    /// Canonical `owner/name` repository identifier.
    pub repo: String,
    /// Display repository name.
    pub name: String,
    pub head_branch: String,
    pub base_branch: String,
    pub draft_revision: String,
    pub editable: bool,
    pub title_slot: String,
    pub body_slot: String,
    pub title: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub run: String,
    pub revision: String,
    pub draft_revision: String,
    pub write_state: WriteState,
    pub can_write: bool,
    pub write_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub repos: Vec<RepoDraft>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Write {
        run: String,
        revision: String,
        draft_revision: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub run: String,
    pub revision: String,
    pub draft_revision: String,
    pub action: Action,
}

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.run.is_empty() {
            return None;
        }
        let allowed = match &action {
            Action::Write {
                run,
                revision,
                draft_revision,
            } => {
                self.can_write
                    && !matches!(
                        self.write_state,
                        WriteState::Writing {} | WriteState::Unavailable {}
                    )
                    && run == &self.run
                    && revision == &self.revision
                    && draft_revision == &self.draft_revision
            }
        };
        allowed.then(|| Binding {
            run: self.run.clone(),
            revision: self.revision.clone(),
            draft_revision: self.draft_revision.clone(),
            action,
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
            run: "retry-after".into(),
            revision: "rev-1".into(),
            draft_revision: "draft-1".into(),
            write_state: WriteState::Ready {},
            can_write: true,
            write_label: "Write again".into(),
            error: None,
            repos: vec![
                RepoDraft {
                    repo: "cfcosta/heiko-agent".into(),
                    name: "heiko-agent".into(),
                    head_branch: "heiko/retry-after".into(),
                    base_branch: "main".into(),
                    draft_revision: "repo-draft-a".into(),
                    editable: true,
                    title_slot: title_slot_name(
                        "retry-after",
                        "cfcosta/heiko-agent",
                    ),
                    body_slot: body_slot_name(
                        "retry-after",
                        "cfcosta/heiko-agent",
                    ),
                    title: "Honor retry-after".into(),
                    body: "Respect retry-after headers.".into(),
                    state_label: Some("Draft".into()),
                },
                RepoDraft {
                    repo: "cfcosta/heiko-plugins".into(),
                    name: "heiko-plugins".into(),
                    head_branch: "heiko/retry-after".into(),
                    base_branch: "main".into(),
                    draft_revision: "repo-draft-b".into(),
                    editable: true,
                    title_slot: title_slot_name(
                        "retry-after",
                        "cfcosta/heiko-plugins",
                    ),
                    body_slot: body_slot_name(
                        "retry-after",
                        "cfcosta/heiko-plugins",
                    ),
                    title: "Update plugin retries".into(),
                    body: "Align plugin retries.".into(),
                    state_label: Some("Draft".into()),
                },
            ],
        }
    }

    #[test]
    fn write_binding_enforces_revision_draft_revision_and_in_flight_guard() {
        let view = sample_view();
        let write = view
            .bind(Action::Write {
                run: "retry-after".into(),
                revision: "rev-1".into(),
                draft_revision: "draft-1".into(),
            })
            .expect("matching Write action binds");
        assert!(view.admits(&write));

        // Mismatched run, revision, or draft_revision MUST NOT bind.
        assert!(
            view.bind(Action::Write {
                run: "other-run".into(),
                revision: "rev-1".into(),
                draft_revision: "draft-1".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::Write {
                run: "retry-after".into(),
                revision: "rev-stale".into(),
                draft_revision: "draft-1".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::Write {
                run: "retry-after".into(),
                revision: "rev-1".into(),
                draft_revision: "draft-stale".into(),
            })
            .is_none()
        );

        // In-flight Writing or Unavailable rejects Write.
        let mut writing = view.clone();
        writing.write_state = WriteState::Writing {};
        assert!(!writing.admits(&write));

        let mut unavailable = view.clone();
        unavailable.write_state = WriteState::Unavailable {};
        assert!(!unavailable.admits(&write));

        let mut disabled = view.clone();
        disabled.can_write = false;
        assert!(!disabled.admits(&write));

        // Failed with can_write allows retry.
        let mut failed = view.clone();
        failed.write_state = WriteState::Failed {
            message: "rate limited".into(),
        };
        failed.error = Some("rate limited".into());
        assert!(failed.admits(&write));
    }

    #[test]
    fn slot_names_and_wire_json_roundtrip() {
        let view = sample_view();
        assert_eq!(
            view.repos[0].title_slot,
            "native/pr-title/retry-after/cfcosta/heiko-agent"
        );
        assert_eq!(
            view.repos[0].body_slot,
            "native/pr-body/retry-after/cfcosta/heiko-agent"
        );

        let encoded = serde_json::to_value(&view).expect("serialize View");
        let decoded: View =
            serde_json::from_value(encoded).expect("deserialize View");
        assert_eq!(decoded, view);

        let action: Action = serde_json::from_value(serde_json::json!({
            "kind": "write",
            "run": "retry-after",
            "revision": "rev-1",
            "draft_revision": "draft-1",
        }))
        .expect("deserialize Action::Write");
        assert!(view.bind(action).is_some());
    }
}
