//! Bounded read model and revision-bound actions for plugin workspace links,
//! scope switching, plugin chats, and the Write a plugin workflow (#372).

use serde::{Deserialize, Serialize};

pub const MAX_SCOPES: usize = 128;
pub const MAX_CHATS: usize = 128;

pub const LUAU_TYPES: &str = concat!(
    "export type PluginChatScopeOption = {\n",
    "    read id: string,\n",
    "    read label: string,\n",
    "    read selected: boolean,\n",
    "}\n",
    "export type PluginChatRow = {\n",
    "    read run_id: string,\n",
    "    read revision: string,\n",
    "    read title: string,\n",
    "    read live: boolean,\n",
    "}\n",
    "export type PluginChats = {\n",
    "    read revision: string,\n",
    "    read entry: string?,\n",
    "    read selected_scope: string,\n",
    "    read scopes: { read [number]: PluginChatScopeOption },\n",
    "    read chats: { read [number]: PluginChatRow },\n",
    "    read can_write_plugin: boolean,\n",
    "    read workspace_available: boolean,\n",
    "    read notice: string?,\n",
    "}\n",
    "export type PluginChatsAction =\n",
    "    | { read kind: \"select_scope\", read entry: string, read project_id: string }\n",
    "    | { read kind: \"open_chat\", read run_id: string }\n",
    "    | { read kind: \"write_plugin\" }\n",
);

/// One scope target for a plugin's settings (`""` = `Everywhere`).
/// The host omits its own plugins repository project from this list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScopeOption {
    pub id: String,
    pub label: String,
    pub selected: bool,
}

/// One existing chat run in the host-resolved plugins workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatRow {
    pub run_id: String,
    pub revision: String,
    pub title: String,
    pub live: bool,
}

/// Bounded projection of plugin workspace chats, scope switcher, and
/// Write a plugin eligibility. Private workspace paths and agent configuration
/// remain host-only and never appear here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    pub selected_scope: String,
    #[serde(default)]
    pub scopes: Vec<ScopeOption>,
    #[serde(default)]
    pub chats: Vec<ChatRow>,
    pub can_write_plugin: bool,
    pub workspace_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    SelectScope { entry: String, project_id: String },
    OpenChat { run_id: String },
    WritePlugin {},
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.revision.is_empty() {
            return None;
        }
        let revision = match &action {
            Action::SelectScope { entry, project_id } => {
                if entry.is_empty()
                    || self.entry.as_deref() != Some(entry.as_str())
                {
                    return None;
                }
                self.scopes.iter().find(|scope| scope.id == *project_id)?;
                self.revision.clone()
            }
            Action::OpenChat { run_id } => {
                if !self.workspace_available {
                    return None;
                }
                let chat = self.chats.iter().find(|chat| {
                    chat.run_id == *run_id && !chat.revision.is_empty()
                })?;
                chat.revision.clone()
            }
            Action::WritePlugin {} => {
                if !self.can_write_plugin || !self.workspace_available {
                    return None;
                }
                self.revision.clone()
            }
        };
        Some(Binding { action, revision })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_overview() -> View {
        View {
            revision: "rev-overview-1".into(),
            entry: None,
            selected_scope: String::new(),
            scopes: Vec::new(),
            chats: vec![ChatRow {
                run_id: "run-plugin-1".into(),
                revision: "chat-rev-1".into(),
                title: "Build todo plugin".into(),
                live: false,
            }],
            can_write_plugin: true,
            workspace_available: true,
            notice: None,
        }
    }

    fn sample_detail() -> View {
        View {
            revision: "rev-detail-1".into(),
            entry: Some("todo-helper".into()),
            selected_scope: String::new(),
            scopes: vec![
                ScopeOption {
                    id: String::new(),
                    label: "Everywhere".into(),
                    selected: true,
                },
                ScopeOption {
                    id: "acme-app".into(),
                    label: "Acme".into(),
                    selected: false,
                },
                ScopeOption {
                    id: "acme-api".into(),
                    label: "Acme API".into(),
                    selected: false,
                },
            ],
            chats: Vec::new(),
            can_write_plugin: true,
            workspace_available: true,
            notice: None,
        }
    }

    #[test]
    fn select_scope_binds_only_listed_scope_for_active_entry() {
        let detail = sample_detail();
        let everywhere = detail
            .bind(Action::SelectScope {
                entry: "todo-helper".into(),
                project_id: String::new(),
            })
            .expect("Everywhere binds");
        assert!(detail.admits(&everywhere));

        let acme_api = detail
            .bind(Action::SelectScope {
                entry: "todo-helper".into(),
                project_id: "acme-api".into(),
            })
            .expect("listed project binds");
        assert!(detail.admits(&acme_api));

        // Unlisted project (including omitted own_project) MUST NOT bind.
        assert!(
            detail
                .bind(Action::SelectScope {
                    entry: "todo-helper".into(),
                    project_id: "plugins-ws".into(),
                })
                .is_none()
        );

        // Wrong entry MUST NOT bind.
        assert!(
            detail
                .bind(Action::SelectScope {
                    entry: "other-plugin".into(),
                    project_id: "acme-api".into(),
                })
                .is_none()
        );

        // Overview (no entry) MUST NOT bind SelectScope.
        assert!(
            sample_overview()
                .bind(Action::SelectScope {
                    entry: "todo-helper".into(),
                    project_id: String::new(),
                })
                .is_none()
        );

        let mut stale = detail.clone();
        stale.revision = "rev-detail-2".into();
        assert!(!stale.admits(&acme_api));
    }

    #[test]
    fn open_chat_and_write_plugin_enforce_availability_and_revisions() {
        let view = sample_overview();
        let open = view
            .bind(Action::OpenChat {
                run_id: "run-plugin-1".into(),
            })
            .expect("listed chat binds");
        assert!(view.admits(&open));
        assert_eq!(open.revision, "chat-rev-1");

        assert!(
            view.bind(Action::OpenChat {
                run_id: "unknown-run".into(),
            })
            .is_none()
        );

        let write = view
            .bind(Action::WritePlugin {})
            .expect("write binds when eligible and workspace available");
        assert!(view.admits(&write));

        // Workspace unavailable blocks both WritePlugin and OpenChat.
        let mut no_ws = view.clone();
        no_ws.workspace_available = false;
        assert!(no_ws.bind(Action::WritePlugin {}).is_none());
        assert!(
            no_ws
                .bind(Action::OpenChat {
                    run_id: "run-plugin-1".into(),
                })
                .is_none()
        );
        assert!(!no_ws.admits(&write));
        assert!(!no_ws.admits(&open));

        // Access revoked blocks WritePlugin.
        let mut no_access = view.clone();
        no_access.can_write_plugin = false;
        assert!(no_access.bind(Action::WritePlugin {}).is_none());
        assert!(!no_access.admits(&write));

        // Stale chat revision rejects old OpenChat binding.
        let mut stale_chat = view;
        stale_chat.chats[0].revision = "chat-rev-2".into();
        assert!(!stale_chat.admits(&open));
    }
}
