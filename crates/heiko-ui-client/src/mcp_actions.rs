//! Bounded read model and actions for MCP server row removal and
//! authorization controls (#311).

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MAX_SERVERS: usize = 128;
pub const ENTRY_HASH_LEN: usize = 64;

pub const LUAU_TYPES: &str = concat!(
    "export type McpActionsScope =\n",
    "    | { read kind: \"global\" }\n",
    "    | { read kind: \"project\", read project: string }\n",
    "export type McpRowCapabilities = {\n",
    "    read server_id: string,\n",
    "    read name: string,\n",
    "    read scope: McpActionsScope,\n",
    "    read entry_hash: string,\n",
    "    read enabled: boolean,\n",
    "    read signed_in: boolean,\n",
    "    read can_remove: boolean,\n",
    "    read can_toggle: boolean,\n",
    "    read can_connect: boolean,\n",
    "    read can_authorize: boolean,\n",
    "}\n",
    "export type McpPendingRemoval = {\n",
    "    read server_id: string,\n",
    "    read name: string,\n",
    "    read scope: McpActionsScope,\n",
    "    read entry_hash: string,\n",
    "    read revision: string,\n",
    "}\n",
    "export type McpActions = {\n",
    "    read scope: McpActionsScope,\n",
    "    read revision: string,\n",
    "    read offline: boolean,\n",
    "    read rows: { read [number]: McpRowCapabilities },\n",
    "    read pending_removal: McpPendingRemoval?,\n",
    "}\n",
    "export type McpActionsAction =\n",
    "    | {\n",
    "        read kind: \"arm_remove\",\n",
    "        read server_id: string,\n",
    "        read scope: McpActionsScope,\n",
    "        read revision: string,\n",
    "    }\n",
    "    | {\n",
    "        read kind: \"confirm_remove\",\n",
    "        read server_id: string,\n",
    "        read name: string,\n",
    "        read scope: McpActionsScope,\n",
    "        read entry_hash: string,\n",
    "        read revision: string,\n",
    "    }\n",
    "    | {\n",
    "        read kind: \"cancel_remove\",\n",
    "        read scope: McpActionsScope,\n",
    "        read revision: string,\n",
    "    }\n",
    "    | {\n",
    "        read kind: \"connect\",\n",
    "        read server_id: string,\n",
    "        read scope: McpActionsScope,\n",
    "        read revision: string,\n",
    "    }\n",
    "    | {\n",
    "        read kind: \"authorize\",\n",
    "        read server_id: string,\n",
    "        read scope: McpActionsScope,\n",
    "        read revision: string,\n",
    "    }\n",
    "    | {\n",
    "        read kind: \"toggle_enable\",\n",
    "        read server_id: string,\n",
    "        read scope: McpActionsScope,\n",
    "        read enabled: boolean,\n",
    "        read revision: string,\n",
    "    }\n",
);

/// Computes the 64-character lowercase hex SHA-256 fingerprint of a settings
/// server entry, matching `heiko_mcp::config::entry_hash`.
pub fn entry_hash(entry: &serde_json::Value) -> String {
    Sha256::digest(entry.to_string().as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Returns true only when `hash` is a 64-character lowercase hexadecimal
/// SHA-256 digest.
pub fn is_valid_entry_hash(hash: &str) -> bool {
    hash.len() == ENTRY_HASH_LEN
        && hash
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Scope {
    Global,
    Project { project: String },
}

impl Scope {
    pub fn project(&self) -> Option<&str> {
        match self {
            Self::Global => None,
            Self::Project { project } => Some(project.as_str()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RowCapabilities {
    pub server_id: String,
    pub name: String,
    pub scope: Scope,
    pub entry_hash: String,
    pub enabled: bool,
    pub signed_in: bool,
    pub can_remove: bool,
    pub can_toggle: bool,
    pub can_connect: bool,
    pub can_authorize: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingRemoval {
    pub server_id: String,
    pub name: String,
    pub scope: Scope,
    pub entry_hash: String,
    pub revision: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub scope: Scope,
    pub revision: String,
    pub offline: bool,
    pub rows: Vec<RowCapabilities>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_removal: Option<PendingRemoval>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    ArmRemove {
        server_id: String,
        scope: Scope,
        revision: String,
    },
    ConfirmRemove {
        server_id: String,
        name: String,
        scope: Scope,
        entry_hash: String,
        revision: String,
    },
    CancelRemove {
        scope: Scope,
        revision: String,
    },
    Connect {
        server_id: String,
        scope: Scope,
        revision: String,
    },
    Authorize {
        server_id: String,
        scope: Scope,
        revision: String,
    },
    ToggleEnable {
        server_id: String,
        scope: Scope,
        enabled: bool,
        revision: String,
    },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    fn row(&self, server_id: &str) -> Option<&RowCapabilities> {
        self.rows
            .iter()
            .find(|row| row.server_id == server_id && row.scope == self.scope)
    }

    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.revision.is_empty() {
            return None;
        }
        let allowed = match &action {
            Action::ArmRemove {
                server_id,
                scope,
                revision,
            } => {
                !self.offline
                    && scope == &self.scope
                    && revision == &self.revision
                    && self.row(server_id).is_some_and(|row| {
                        row.can_remove && is_valid_entry_hash(&row.entry_hash)
                    })
            }
            Action::ConfirmRemove {
                server_id,
                name,
                scope,
                entry_hash,
                revision,
            } => {
                !self.offline
                    && scope == &self.scope
                    && revision == &self.revision
                    && is_valid_entry_hash(entry_hash)
                    && self.pending_removal.as_ref().is_some_and(|pending| {
                        pending.server_id == *server_id
                            && pending.name == *name
                            && pending.scope == self.scope
                            && pending.entry_hash == *entry_hash
                    })
                    && self.row(server_id).is_some_and(|row| {
                        row.name == *name
                            && row.can_remove
                            && row.entry_hash == *entry_hash
                    })
            }
            Action::CancelRemove { scope, revision } => {
                scope == &self.scope
                    && revision == &self.revision
                    && self
                        .pending_removal
                        .as_ref()
                        .is_some_and(|pending| pending.scope == self.scope)
            }
            Action::Connect {
                server_id,
                scope,
                revision,
            } => {
                !self.offline
                    && scope == &self.scope
                    && revision == &self.revision
                    && self.row(server_id).is_some_and(|row| row.can_connect)
            }
            Action::Authorize {
                server_id,
                scope,
                revision,
            } => {
                !self.offline
                    && scope == &self.scope
                    && revision == &self.revision
                    && self.row(server_id).is_some_and(|row| row.can_authorize)
            }
            Action::ToggleEnable {
                server_id,
                scope,
                enabled,
                revision,
            } => {
                !self.offline
                    && scope == &self.scope
                    && revision == &self.revision
                    && self.row(server_id).is_some_and(|row| {
                        row.can_toggle && row.enabled != *enabled
                    })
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
    use serde_json::json;

    use super::*;

    fn sample_hash(tag: &str) -> String {
        entry_hash(&json!({ "url": format!("https://example.invalid/{tag}") }))
    }

    fn sample_rows() -> Vec<RowCapabilities> {
        vec![
            RowCapabilities {
                server_id: "configured/git".into(),
                name: "git".into(),
                scope: Scope::Global,
                entry_hash: sample_hash("git-v1"),
                enabled: true,
                signed_in: false,
                can_remove: true,
                can_toggle: true,
                can_connect: true,
                can_authorize: false,
            },
            RowCapabilities {
                server_id: "configured/oauth".into(),
                name: "oauth".into(),
                scope: Scope::Global,
                entry_hash: String::new(),
                enabled: true,
                signed_in: false,
                can_remove: false,
                can_toggle: true,
                can_connect: true,
                can_authorize: true,
            },
        ]
    }

    fn base_view() -> View {
        View {
            scope: Scope::Global,
            revision: "rev-1".into(),
            offline: false,
            rows: sample_rows(),
            pending_removal: None,
        }
    }

    #[test]
    fn entry_hash_produces_64_lowercase_hex_chars() {
        let digest = sample_hash("git-v1");
        assert_eq!(digest.len(), ENTRY_HASH_LEN);
        assert!(is_valid_entry_hash(&digest));
        assert!(!is_valid_entry_hash(&digest[..8]));
        assert!(!is_valid_entry_hash(&digest.to_uppercase()));
    }

    #[test]
    fn arm_confirm_cancel_connect_authorize_and_toggle_bind_strictly() {
        let view = base_view();
        let hash = sample_hash("git-v1");

        // ConfirmRemove is rejected before removal is armed.
        assert!(
            view.bind(Action::ConfirmRemove {
                server_id: "configured/git".into(),
                name: "git".into(),
                scope: Scope::Global,
                entry_hash: hash.clone(),
                revision: "rev-1".into(),
            })
            .is_none()
        );

        // ArmRemove binds for removable settings row, rejected for read-only row.
        let arm = view
            .bind(Action::ArmRemove {
                server_id: "configured/git".into(),
                scope: Scope::Global,
                revision: "rev-1".into(),
            })
            .expect("removable row arms");
        assert!(view.admits(&arm));
        assert!(
            view.bind(Action::ArmRemove {
                server_id: "configured/oauth".into(),
                scope: Scope::Global,
                revision: "rev-1".into(),
            })
            .is_none()
        );

        // Once armed, ConfirmRemove and CancelRemove both bind.
        let mut armed = view.clone();
        armed.revision = "rev-2".into();
        armed.pending_removal = Some(PendingRemoval {
            server_id: "configured/git".into(),
            name: "git".into(),
            scope: Scope::Global,
            entry_hash: hash.clone(),
            revision: "rev-1".into(),
        });
        let confirm = armed
            .bind(Action::ConfirmRemove {
                server_id: "configured/git".into(),
                name: "git".into(),
                scope: Scope::Global,
                entry_hash: hash.clone(),
                revision: "rev-2".into(),
            })
            .expect("armed confirm binds");
        assert!(armed.admits(&confirm));
        assert!(
            armed
                .bind(Action::CancelRemove {
                    scope: Scope::Global,
                    revision: "rev-2".into(),
                })
                .is_some()
        );

        // Record replacement (entry_hash changed) invalidates prior ConfirmRemove.
        let mut replaced = armed.clone();
        replaced.rows[0].entry_hash = sample_hash("git-v2");
        assert!(!replaced.admits(&confirm));

        // Scope switch invalidates prior ConfirmRemove.
        let mut switched = armed.clone();
        switched.scope = Scope::Project {
            project: "work".into(),
        };
        assert!(!switched.admits(&confirm));

        // Connect, Authorize, and ToggleEnable respect exact capabilities.
        assert!(
            view.bind(Action::Connect {
                server_id: "configured/git".into(),
                scope: Scope::Global,
                revision: "rev-1".into(),
            })
            .is_some()
        );
        assert!(
            view.bind(Action::Authorize {
                server_id: "configured/oauth".into(),
                scope: Scope::Global,
                revision: "rev-1".into(),
            })
            .is_some()
        );
        assert!(
            view.bind(Action::Authorize {
                server_id: "configured/git".into(),
                scope: Scope::Global,
                revision: "rev-1".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::ToggleEnable {
                server_id: "configured/git".into(),
                scope: Scope::Global,
                enabled: false,
                revision: "rev-1".into(),
            })
            .is_some()
        );
        // No-op toggle (already enabled) is rejected.
        assert!(
            view.bind(Action::ToggleEnable {
                server_id: "configured/git".into(),
                scope: Scope::Global,
                enabled: true,
                revision: "rev-1".into(),
            })
            .is_none()
        );

        // Offline blocks all mutating/network actions but still permits CancelRemove.
        let mut offline = armed;
        offline.offline = true;
        assert!(!offline.admits(&confirm));
        assert!(
            offline
                .bind(Action::Connect {
                    server_id: "configured/git".into(),
                    scope: Scope::Global,
                    revision: "rev-2".into(),
                })
                .is_none()
        );
        assert!(
            offline
                .bind(Action::CancelRemove {
                    scope: Scope::Global,
                    revision: "rev-2".into(),
                })
                .is_some()
        );
    }
}
