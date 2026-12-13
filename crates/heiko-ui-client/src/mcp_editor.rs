//! Bounded read model, redacted validation, and correlated Save contract
//! for the scoped MCP server editor (#310).
//!
//! Raw server JSON/config and credentials stay in trusted native editor
//! controls (`native/mcp-editor-name`, `native/mcp-editor-entry`) and are
//! never replicated in [`View`] JSON or shared CRDT state.

use serde::{Deserialize, Serialize};

pub const NAME_SLOT: &str = "native/mcp-editor-name";
pub const ENTRY_SLOT: &str = "native/mcp-editor-entry";
pub const MAX_EDITABLE_SERVERS: usize = 128;
pub const MAX_ERROR_BYTES: usize = 240;

pub const LUAU_TYPES: &str = concat!(
    "export type McpEditorScope =\n",
    "    | { read kind: \"global\" }\n",
    "    | { read kind: \"project\", read project: string }\n",
    "export type McpEditorMode =\n",
    "    | { read kind: \"add\" }\n",
    "    | { read kind: \"edit\", read name: string }\n",
    "export type McpEditorSavePhase =\n",
    "    | { read kind: \"idle\" }\n",
    "    | { read kind: \"confirming\" }\n",
    "    | { read kind: \"saving\", read request_id: string, read submitted_version: number }\n",
    "    | { read kind: \"rejected\", read message: string }\n",
    "    | { read kind: \"saved\" }\n",
    "export type McpEditorValidationState =\n",
    "    | { read kind: \"unchecked\" }\n",
    "    | { read kind: \"valid\" }\n",
    "    | { read kind: \"invalid\", read message: string }\n",
    "export type McpEditor = {\n",
    "    read window_id: string,\n",
    "    read scope: McpEditorScope,\n",
    "    read revision: string,\n",
    "    read mode: McpEditorMode?,\n",
    "    read draft_version: number,\n",
    "    read dirty: boolean,\n",
    "    read offline: boolean,\n",
    "    read validation: McpEditorValidationState,\n",
    "    read validation_error: string?,\n",
    "    read phase: McpEditorSavePhase,\n",
    "    read request_token: string?,\n",
    "    read native_editor_slot: string?,\n",
    "    read editable_servers: { read [number]: string },\n",
    "}\n",
    "export type McpEditorAction =\n",
    "    | { read kind: \"open_add\", read scope: McpEditorScope, read revision: string }\n",
    "    | { read kind: \"open_edit\", read scope: McpEditorScope, read name: string, read revision: string }\n",
    "    | { read kind: \"request_save\", read scope: McpEditorScope, read draft_version: number, read revision: string }\n",
    "    | { read kind: \"confirm_save\", read scope: McpEditorScope, read request_token: string, read draft_version: number, read revision: string }\n",
    "    | { read kind: \"retry_save\", read scope: McpEditorScope, read draft_version: number, read revision: string }\n",
    "    | { read kind: \"cancel\", read scope: McpEditorScope, read revision: string }\n",
);

#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Scope {
    Global,
    Project { project: String },
}

impl Scope {
    /// Stable suffix matching `heiko-mcp`'s `scope_key` convention
    /// (`global` or `project.<project>`).
    pub fn key_suffix(&self) -> String {
        match self {
            Self::Global => "global".to_owned(),
            Self::Project { project } => format!("project.{project}"),
        }
    }

    pub fn project(&self) -> Option<&str> {
        match self {
            Self::Global => None,
            Self::Project { project } => Some(project.as_str()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Mode {
    Add,
    Edit { name: String },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SavePhase {
    #[default]
    Idle,
    Confirming,
    Saving {
        request_id: String,
        submitted_version: u64,
    },
    Rejected {
        message: String,
    },
    Saved,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ValidationState {
    #[default]
    Unchecked,
    Valid,
    Invalid {
        message: String,
    },
}

/// Four-part outcome correlation key `(window_id, scope, request_id,
/// submitted_version)`. A save reply only settles/clears the draft when all
/// four match.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorrelationKey {
    pub window_id: String,
    pub scope: Scope,
    pub request_id: String,
    pub submitted_version: u64,
}

impl CorrelationKey {
    pub fn matches(
        &self,
        window_id: &str,
        scope: &Scope,
        request_id: &str,
        current_draft_version: u64,
    ) -> bool {
        !self.window_id.is_empty()
            && !self.request_id.is_empty()
            && self.window_id == window_id
            && &self.scope == scope
            && self.request_id == request_id
            && self.submitted_version == current_draft_version
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub window_id: String,
    pub scope: Scope,
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<Mode>,
    pub draft_version: u64,
    pub dirty: bool,
    pub offline: bool,
    pub validation: ValidationState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_error: Option<String>,
    pub phase: SavePhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_editor_slot: Option<String>,
    #[serde(default)]
    pub editable_servers: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    OpenAdd {
        scope: Scope,
        revision: String,
    },
    OpenEdit {
        scope: Scope,
        name: String,
        revision: String,
    },
    RequestSave {
        scope: Scope,
        draft_version: u64,
        revision: String,
    },
    ConfirmSave {
        scope: Scope,
        request_token: String,
        draft_version: u64,
        revision: String,
    },
    RetrySave {
        scope: Scope,
        draft_version: u64,
        revision: String,
    },
    Cancel {
        scope: Scope,
        revision: String,
    },
}

pub type Binding = crate::RevisionBinding<Action>;

/// Scrubs control characters and refuses to echo credential/secret values
/// into client-visible validation or save error messages.
pub fn redact_validation_error(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return "Invalid server configuration.".to_owned();
    }
    let lower = trimmed.to_ascii_lowercase();
    const SENSITIVE_MARKERS: [&str; 12] = [
        "authorization",
        "bearer ",
        "x-api-key",
        "api_key",
        "apikey",
        "secret",
        "password",
        "token",
        "sk-",
        "ghp_",
        "xoxb-",
        "private_key",
    ];
    if SENSITIVE_MARKERS
        .iter()
        .any(|marker| lower.contains(marker))
    {
        return "Server configuration error (credential details redacted)."
            .to_owned();
    }
    let mut out = trimmed.to_owned();
    if out.len() > MAX_ERROR_BYTES {
        out.truncate(out.floor_char_boundary(MAX_ERROR_BYTES));
    }
    out
}

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.window_id.is_empty() || self.revision.is_empty() {
            return None;
        }
        let allowed = match &action {
            Action::OpenAdd { scope, revision } => {
                self.mode.is_none()
                    && scope == &self.scope
                    && revision == &self.revision
            }
            Action::OpenEdit {
                scope,
                name,
                revision,
            } => {
                self.mode.is_none()
                    && scope == &self.scope
                    && revision == &self.revision
                    && crate::contract::valid_server_name(name)
                    && self
                        .editable_servers
                        .iter()
                        .any(|candidate| candidate == name)
            }
            Action::RequestSave {
                scope,
                draft_version,
                revision,
            } => {
                self.mode.is_some()
                    && !self.offline
                    && scope == &self.scope
                    && revision == &self.revision
                    && *draft_version == self.draft_version
                    && matches!(
                        self.phase,
                        SavePhase::Idle | SavePhase::Rejected { .. }
                    )
            }
            Action::ConfirmSave {
                scope,
                request_token,
                draft_version,
                revision,
            } => {
                self.mode.is_some()
                    && !self.offline
                    && scope == &self.scope
                    && revision == &self.revision
                    && *draft_version == self.draft_version
                    && matches!(self.phase, SavePhase::Confirming)
                    && !request_token.is_empty()
                    && self.request_token.as_deref()
                        == Some(request_token.as_str())
            }
            Action::RetrySave {
                scope,
                draft_version,
                revision,
            } => {
                self.mode.is_some()
                    && !self.offline
                    && scope == &self.scope
                    && revision == &self.revision
                    && *draft_version == self.draft_version
                    && matches!(self.phase, SavePhase::Rejected { .. })
            }
            Action::Cancel { scope, revision } => {
                self.mode.is_some()
                    && scope == &self.scope
                    && revision == &self.revision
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

    fn closed_view() -> View {
        View {
            window_id: "win-1".into(),
            scope: Scope::Project {
                project: "alpha".into(),
            },
            revision: "rev-1".into(),
            mode: None,
            draft_version: 0,
            dirty: false,
            offline: false,
            validation: ValidationState::Unchecked,
            validation_error: None,
            phase: SavePhase::Idle,
            request_token: None,
            native_editor_slot: None,
            editable_servers: vec!["git".into()],
        }
    }

    #[test]
    fn open_save_confirm_retry_and_cancel_bind_only_on_exact_state() {
        let closed = closed_view();
        let add = closed
            .bind(Action::OpenAdd {
                scope: closed.scope.clone(),
                revision: "rev-1".into(),
            })
            .expect("open add binds when closed");
        assert!(closed.admits(&add));

        let edit = closed
            .bind(Action::OpenEdit {
                scope: closed.scope.clone(),
                name: "git".into(),
                revision: "rev-1".into(),
            })
            .expect("open edit binds for listed settings server");
        assert!(closed.admits(&edit));

        // Unlisted server or wrong scope MUST NOT bind.
        assert!(
            closed
                .bind(Action::OpenEdit {
                    scope: closed.scope.clone(),
                    name: "unknown".into(),
                    revision: "rev-1".into(),
                })
                .is_none()
        );
        assert!(
            closed
                .bind(Action::OpenAdd {
                    scope: Scope::Global,
                    revision: "rev-1".into(),
                })
                .is_none()
        );

        let mut open = closed.clone();
        open.mode = Some(Mode::Add);
        open.draft_version = 2;
        open.dirty = true;
        open.native_editor_slot = Some(ENTRY_SLOT.into());

        // Stale draft_version or offline MUST NOT bind RequestSave.
        assert!(
            open.bind(Action::RequestSave {
                scope: open.scope.clone(),
                draft_version: 1,
                revision: "rev-1".into(),
            })
            .is_none()
        );
        let req = open
            .bind(Action::RequestSave {
                scope: open.scope.clone(),
                draft_version: 2,
                revision: "rev-1".into(),
            })
            .expect("exact draft_version binds");
        assert!(open.admits(&req));

        let mut offline = open.clone();
        offline.offline = true;
        assert!(!offline.admits(&req));

        // ConfirmSave requires exact request_token in Confirming phase.
        let mut confirming = open.clone();
        confirming.phase = SavePhase::Confirming;
        confirming.request_token = Some("tok-1".into());
        assert!(
            confirming
                .bind(Action::ConfirmSave {
                    scope: confirming.scope.clone(),
                    request_token: "tok-wrong".into(),
                    draft_version: 2,
                    revision: "rev-1".into(),
                })
                .is_none()
        );
        let confirm = confirming
            .bind(Action::ConfirmSave {
                scope: confirming.scope.clone(),
                request_token: "tok-1".into(),
                draft_version: 2,
                revision: "rev-1".into(),
            })
            .expect("confirm binds with matching token");
        assert!(confirming.admits(&confirm));

        // Saving blocks duplicate RequestSave, ConfirmSave, and RetrySave,
        // while still allowing Cancel.
        let mut saving = open.clone();
        saving.phase = SavePhase::Saving {
            request_id: "req-1".into(),
            submitted_version: 2,
        };
        assert!(!saving.admits(&req));
        assert!(!saving.admits(&confirm));
        assert!(
            saving
                .bind(Action::Cancel {
                    scope: saving.scope.clone(),
                    revision: "rev-1".into(),
                })
                .is_some()
        );

        // Rejected allows RetrySave with exact draft_version.
        let mut rejected = open.clone();
        rejected.phase = SavePhase::Rejected {
            message: "Could not save settings".into(),
        };
        let retry = rejected
            .bind(Action::RetrySave {
                scope: rejected.scope.clone(),
                draft_version: 2,
                revision: "rev-1".into(),
            })
            .expect("retry binds when rejected");
        assert!(rejected.admits(&retry));
    }

    #[test]
    fn correlation_key_requires_all_four_fields_and_redaction_hides_secrets() {
        let key = CorrelationKey {
            window_id: "win-a".into(),
            scope: Scope::Project {
                project: "alpha".into(),
            },
            request_id: "req-7".into(),
            submitted_version: 3,
        };
        assert!(key.matches("win-a", &key.scope, "req-7", 3));
        assert!(!key.matches("win-b", &key.scope, "req-7", 3));
        assert!(!key.matches("win-a", &Scope::Global, "req-7", 3));
        assert!(!key.matches("win-a", &key.scope, "req-8", 3));
        assert!(!key.matches("win-a", &key.scope, "req-7", 4));

        let redacted = redact_validation_error(
            "bad header Authorization: Bearer super-secret-value-999",
        );
        assert!(!redacted.contains("super-secret-value-999"));
        assert!(!redacted.contains("Bearer"));

        let safe = redact_validation_error("The entry is not valid JSON.");
        assert_eq!(safe, "The entry is not valid JSON.");
    }
}
