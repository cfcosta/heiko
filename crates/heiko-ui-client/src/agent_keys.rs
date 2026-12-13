//! Bounded read model and actions for the Agent Keys page and inspector
//! preview through trusted native secret controls (#364).
//!
//! Secret values NEVER appear in [`View`], [`SecretRow`], or [`Action`].
//! All secret text entry and removal confirmation are performed inside the
//! host-owned [`SECRET_ENTRY_SLOT`] native child slot.

use serde::{Deserialize, Serialize};

pub const PLUGIN_NAME: &str = "heiko-agents";
pub const OVERVIEW_PAGE: &str = "agents";
pub const SECTION_KEY: &str = "section";
pub const KEYS_SECTION: &str = "keys";
pub const SECRET_ENTRY_SLOT: &str = "native/agent-keys-entry";
pub const MAX_SECRETS: usize = 64;

pub const LUAU_TYPES: &str = concat!(
    "export type AgentKeysPlacement = \"inspector_preview\" | \"full_page\"\n",
    "export type AgentKeyEntryPhase = \"offered\" | \"editing\" | \"retry\" | \"saved\" | \"rejected\" | \"cancelled\"\n",
    "export type AgentKeyActiveEntry = {\n",
    "    read target: string,\n",
    "    read phase: AgentKeyEntryPhase,\n",
    "}\n",
    "export type AgentSecretRow = {\n",
    "    read agent: string,\n",
    "    read name: string,\n",
    "    read revision: string,\n",
    "    read is_set: boolean,\n",
    "    read pending: boolean,\n",
    "}\n",
    "export type AgentKeys = {\n",
    "    read revision: string,\n",
    "    read placement: AgentKeysPlacement,\n",
    "    read agent: string,\n",
    "    read project_id: string,\n",
    "    read can_manage: boolean,\n",
    "    read offline_reason: string?,\n",
    "    read secrets: { read [number]: AgentSecretRow },\n",
    "    read active_entry: AgentKeyActiveEntry?,\n",
    "    read has_entry_slot: boolean,\n",
    "}\n",
    "export type AgentKeysAction =\n",
    "    | { read kind: \"open_full\", read project_id: string }\n",
    "    | { read kind: \"back\" }\n",
    "    | { read kind: \"begin_set\", read agent: string, read name: string? }\n",
    "    | { read kind: \"cancel_entry\" }\n",
    "    | { read kind: \"request_remove\", read agent: string, read name: string }\n",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    InspectorPreview,
    FullPage,
}

/// Public phase of the active native secret entry control (mirrors
/// `crate::secret_entry::Phase` with `Deserialize` for [`ClientSlice::View`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryPhase {
    Offered,
    Editing,
    Retry,
    Saved,
    Rejected,
    Cancelled,
}

/// Public status of the active native secret entry control (mirrors
/// `crate::secret_entry::View`; never carries secret text).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActiveEntry {
    pub target: String,
    pub phase: EntryPhase,
}

/// Safe metadata for one named agent secret. Never includes raw secret values.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretRow {
    pub agent: String,
    pub name: String,
    pub revision: String,
    pub is_set: bool,
    pub pending: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub placement: Placement,
    pub agent: String,
    pub project_id: String,
    pub can_manage: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offline_reason: Option<String>,
    pub secrets: Vec<SecretRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_entry: Option<ActiveEntry>,
    pub has_entry_slot: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    OpenFull {
        project_id: String,
    },
    Back {},
    BeginSet {
        agent: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    CancelEntry {},
    RequestRemove {
        agent: String,
        name: String,
    },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.revision.is_empty() || self.agent.is_empty() {
            return None;
        }
        let revision = match &action {
            Action::OpenFull { project_id } => (self.placement
                == Placement::InspectorPreview
                && !self.project_id.is_empty()
                && project_id == &self.project_id)
                .then(|| self.revision.clone()),
            Action::Back {} => (self.placement == Placement::FullPage)
                .then(|| self.revision.clone()),
            Action::BeginSet { agent, name } => {
                if !self.can_manage || agent != &self.agent {
                    None
                } else if let Some(target_name) = name {
                    self.secrets
                        .iter()
                        .find(|row| {
                            row.agent == *agent
                                && row.name == *target_name
                                && !row.pending
                                && !row.revision.is_empty()
                        })
                        .map(|row| row.revision.clone())
                } else {
                    Some(self.revision.clone())
                }
            }
            Action::CancelEntry {} => (self.active_entry.is_some()
                || self.has_entry_slot)
                .then(|| self.revision.clone()),
            Action::RequestRemove { agent, name } => {
                if !self.can_manage || agent != &self.agent {
                    None
                } else {
                    self.secrets
                        .iter()
                        .find(|row| {
                            row.agent == *agent
                                && row.name == *name
                                && row.is_set
                                && !row.pending
                                && !row.revision.is_empty()
                        })
                        .map(|row| row.revision.clone())
                }
            }
        }?;
        Some(Binding { revision, action })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_view(placement: Placement, can_manage: bool) -> View {
        View {
            revision: "rev-keys-1".into(),
            placement,
            agent: "triage-bot".into(),
            project_id: "proj-triage".into(),
            can_manage,
            offline_reason: (!can_manage)
                .then(|| "Connect to the host to manage agent keys.".into()),
            secrets: vec![
                SecretRow {
                    agent: "triage-bot".into(),
                    name: "github".into(),
                    revision: "row-rev-github-1".into(),
                    is_set: true,
                    pending: false,
                },
                SecretRow {
                    agent: "triage-bot".into(),
                    name: "linear".into(),
                    revision: "row-rev-linear-1".into(),
                    is_set: false,
                    pending: false,
                },
                SecretRow {
                    agent: "triage-bot".into(),
                    name: "slack".into(),
                    revision: "row-rev-slack-1".into(),
                    is_set: true,
                    pending: true,
                },
            ],
            active_entry: None,
            has_entry_slot: false,
        }
    }

    #[test]
    fn bind_and_admits_enforce_agent_secret_identity_revision_and_capability() {
        let preview = sample_view(Placement::InspectorPreview, true);
        let open_full = preview
            .bind(Action::OpenFull {
                project_id: "proj-triage".into(),
            })
            .expect("preview opens full page");
        assert!(preview.admits(&open_full));
        assert!(
            preview
                .bind(Action::OpenFull {
                    project_id: "proj-other".into(),
                })
                .is_none()
        );
        assert!(preview.bind(Action::Back {}).is_none());

        let full = sample_view(Placement::FullPage, true);
        let back = full.bind(Action::Back {}).expect("full page goes back");
        assert!(full.admits(&back));
        assert!(
            full.bind(Action::OpenFull {
                project_id: "proj-triage".into(),
            })
            .is_none()
        );

        // BeginSet for new key pins view revision.
        let add_new = full
            .bind(Action::BeginSet {
                agent: "triage-bot".into(),
                name: None,
            })
            .expect("can begin adding new key");
        assert_eq!(add_new.revision, "rev-keys-1");
        assert!(full.admits(&add_new));

        // BeginSet for existing key pins row revision.
        let replace_github = full
            .bind(Action::BeginSet {
                agent: "triage-bot".into(),
                name: Some("github".into()),
            })
            .expect("can replace existing key");
        assert_eq!(replace_github.revision, "row-rev-github-1");
        assert!(full.admits(&replace_github));

        // RequestRemove only binds set, non-pending rows for the exact agent.
        let remove_github = full
            .bind(Action::RequestRemove {
                agent: "triage-bot".into(),
                name: "github".into(),
            })
            .expect("can remove set key");
        assert_eq!(remove_github.revision, "row-rev-github-1");
        assert!(full.admits(&remove_github));

        // Unset, pending, unknown, or cross-agent secrets MUST NOT bind.
        assert!(
            full.bind(Action::RequestRemove {
                agent: "triage-bot".into(),
                name: "linear".into(),
            })
            .is_none()
        );
        assert!(
            full.bind(Action::RequestRemove {
                agent: "triage-bot".into(),
                name: "slack".into(),
            })
            .is_none()
        );
        assert!(
            full.bind(Action::BeginSet {
                agent: "triage-bot".into(),
                name: Some("slack".into()),
            })
            .is_none()
        );
        assert!(
            full.bind(Action::BeginSet {
                agent: "release-bot".into(),
                name: Some("github".into()),
            })
            .is_none()
        );
        assert!(
            full.bind(Action::RequestRemove {
                agent: "release-bot".into(),
                name: "github".into(),
            })
            .is_none()
        );

        // Stale row revision rejects prior binding.
        let mut refreshed = full.clone();
        refreshed.secrets[0].revision = "row-rev-github-2".into();
        assert!(!refreshed.admits(&remove_github));
        assert!(!refreshed.admits(&replace_github));
    }

    #[test]
    fn offline_or_unmanageable_view_rejects_all_secret_mutations() {
        let offline = sample_view(Placement::FullPage, false);
        assert!(
            offline
                .bind(Action::BeginSet {
                    agent: "triage-bot".into(),
                    name: None,
                })
                .is_none()
        );
        assert!(
            offline
                .bind(Action::BeginSet {
                    agent: "triage-bot".into(),
                    name: Some("github".into()),
                })
                .is_none()
        );
        assert!(
            offline
                .bind(Action::RequestRemove {
                    agent: "triage-bot".into(),
                    name: "github".into(),
                })
                .is_none()
        );
        // Navigation back still works when offline.
        assert!(offline.bind(Action::Back {}).is_some());
    }

    #[test]
    fn cancel_entry_only_binds_when_entry_is_active() {
        let mut view = sample_view(Placement::FullPage, true);
        assert!(view.bind(Action::CancelEntry {}).is_none());

        view.active_entry = Some(ActiveEntry {
            target: "github".into(),
            phase: EntryPhase::Editing,
        });
        view.has_entry_slot = true;
        let cancel = view
            .bind(Action::CancelEntry {})
            .expect("cancel binds when active");
        assert!(view.admits(&cancel));
    }

    #[test]
    fn serde_round_trip_and_deny_unknown_secret_fields() {
        let view = sample_view(Placement::FullPage, true);
        let json = serde_json::to_value(&view).expect("serialize view");
        let parsed: View = serde_json::from_value(json).expect("parse view");
        assert_eq!(parsed, view);

        // SecretRow MUST reject any raw secret value field.
        assert!(
            serde_json::from_value::<SecretRow>(serde_json::json!({
                "agent": "triage-bot",
                "name": "github",
                "revision": "r1",
                "is_set": true,
                "pending": false,
                "value": "raw-secret-must-fail"
            }))
            .is_err()
        );

        // Action MUST reject any raw secret value field.
        assert!(
            serde_json::from_value::<Action>(serde_json::json!({
                "kind": "begin_set",
                "agent": "triage-bot",
                "name": "github",
                "value": "raw-secret-must-fail"
            }))
            .is_err()
        );
    }
}
