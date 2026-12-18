//! Typed bridge state structs for Nav, Lists & Discovery screens:
//! `active_work`, `history`, `sidebar`, `phone_drawer`, `phone_navigation`,
//! `phone_list`, `inbox_list`, `inbox_preview`, `plugin_chats`, and
//! `plugin_directory`.

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ActiveWorkRow {
    pub run: String,
    pub revision: String,
    pub project: String,
    pub title: String,
    pub context: String,
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unread_label: Option<String>,
    pub live: bool,
    pub cancelling: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ActiveWorkLane {
    pub key: &'static str,
    pub title: &'static str,
    pub count: usize,
    pub accent: bool,
    pub rows: Vec<ActiveWorkRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ActiveWorkState {
    pub revision: String,
    pub title: &'static str,
    pub empty_message: &'static str,
    pub lanes: Vec<ActiveWorkLane>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HistoryRow {
    pub id: String,
    pub project: String,
    pub title: String,
    pub subtitle: String,
    pub tokens: String,
    pub status: &'static str,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HistoryState {
    pub revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub count: usize,
    pub start: usize,
    pub rows: Vec<HistoryRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SidebarRowKind {
    Heading,
    Link,
    Run {
        status: &'static str,
        child: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        collapsed: Option<bool>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SidebarRow {
    pub id: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub selected: bool,
    pub kind: SidebarRowKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SidebarPageState {
    pub revision: String,
    pub count: usize,
    pub start: usize,
    pub rows: Vec<SidebarRow>,
    pub footer_rows: Vec<SidebarRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PhoneNavigationState {
    pub revision: String,
    pub title: String,
    pub tab: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub back: bool,
    pub drawer_open: bool,
    pub attention: usize,
    pub unsent: usize,
    pub details: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancellation: Option<&'static str>,
    pub has_run_banners: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PhoneListState {
    pub kind: &'static str,
    pub page: SidebarPageState,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InboxListRow {
    pub id: String,
    pub revision: String,
    pub title: String,
    pub caption: String,
    pub selected: bool,
    pub selectable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InboxListState {
    pub revision: String,
    pub controls_revision: String,
    pub waiting: usize,
    pub done: usize,
    pub showing_done: bool,
    pub loaded: bool,
    pub preview: bool,
    pub has_plugin_rows: bool,
    pub count: usize,
    pub start: usize,
    pub rows: Vec<InboxListRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InboxPreviewAnswer {
    pub id: String,
    pub label: String,
    pub primary: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InboxPreviewState {
    pub revision: String,
    pub title: String,
    pub caption: String,
    pub can_open_run: bool,
    pub has_reply: bool,
    pub can_send: bool,
    pub answers: Vec<InboxPreviewAnswer>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PluginChatScope {
    pub id: String,
    pub label: String,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PluginChatRow {
    pub run_id: String,
    pub revision: String,
    pub title: String,
    pub live: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PluginChatsState {
    pub revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    pub selected_scope: String,
    pub scopes: Vec<PluginChatScope>,
    pub chats: Vec<PluginChatRow>,
    pub can_write_plugin: bool,
    pub workspace_available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginDirectoryItem {
    Heading {
        label: String,
    },
    Package {
        name: String,
        description: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        status: Option<String>,
        enabled: bool,
        can_open: bool,
        can_toggle: bool,
        selected: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        group: Option<String>,
        revision: String,
    },
    Message {
        text: String,
    },
    RoleChoice {
        slot: String,
        candidate: String,
        preferred: bool,
    },
    TitleChoice {
        package: String,
        preferred: bool,
    },
    TitleReset,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PluginDirectoryRow {
    pub id: String,
    pub item: PluginDirectoryItem,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PluginDirectoryState {
    pub revision: String,
    pub count: usize,
    pub start: usize,
    pub rows: Vec<PluginDirectoryRow>,
    pub can_write: bool,
    pub built_in_count: usize,
    pub user_count: usize,
    pub compact: bool,
}
