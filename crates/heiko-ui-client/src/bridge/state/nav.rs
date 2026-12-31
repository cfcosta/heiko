//! Typed bridge state structs for Nav, Lists & Discovery screens:
//! `active_work`, `conversations`, `sidebar`, `phone_drawer`, `phone_navigation`,
//! `more`, and `plugin_directory`.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ActiveWorkRow {
    pub run: String,
    pub title: String,
    pub context: String,
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unread_label: Option<String>,
    pub control: super::run::RunControls,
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
pub struct ConversationRow {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ConversationsState {
    pub revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor_index: Option<usize>,
    pub rows: Vec<ConversationRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SidebarRowKind {
    /// An app, and the agent that made it.
    App {
        agent: String,
        working: bool,
    },
    Agent {
        working: bool,
    },
    Link {
        icon: &'static str,
    },
    Run {
        status: &'static str,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SidebarRow {
    pub id: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub selected: bool,
    /// A change to this app waits.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub proposed: bool,
    pub kind: SidebarRowKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SidebarPageState {
    pub revision: String,
    /// Each group stands apart from the next.
    pub groups: Vec<Vec<SidebarRow>>,
    /// Places that are not part of the day's work.
    pub footer: Vec<SidebarRow>,
}

/// How much of a tab shows (ADR 0093): the thing it is about, the session
/// that works on it, or both beside each other.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum TabSize {
    Thing,
    #[default]
    Both,
    Session,
}

impl TabSize {
    pub const ALL: [Self; 3] = [Self::Thing, Self::Both, Self::Session];
    /// A narrow window has room for one half.
    pub const ONE_HALF: [Self; 2] = [Self::Thing, Self::Session];
}

/// The size of the tab on show, and those it can take in this window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct TabSizes {
    pub now: TabSize,
    pub all: &'static [TabSize],
}

/// An open tab (ADR 0093): an app or a run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TabState {
    pub id: String,
    /// The row of the sidebar that leads to the same thing.
    pub row: String,
    pub title: String,
    pub selected: bool,
    pub kind: SidebarRowKind,
    /// Only the tab on show has sizes, and only when it has two halves.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<TabSizes>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PhoneNavigationState {
    pub revision: String,
    pub title: String,
    pub tab: crate::route::Tab,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub back: bool,
    pub drawer_open: bool,
    pub attention: usize,
    pub unsent: usize,
    pub details: bool,
    pub has_run_banners: bool,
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
    pub built_in_count: usize,
    pub user_count: usize,
    pub compact: bool,
}
