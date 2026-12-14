//! Bounded Plugin directory inventory and the actions each row can offer.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub count: usize,
    pub start: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor_index: Option<usize>,
    pub rows: Vec<Row>,
    pub can_write: bool,
    #[serde(default)]
    pub built_in_count: usize,
    #[serde(default)]
    pub user_count: usize,
    #[serde(default)]
    pub compact: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub id: String,
    pub item: Item,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Item {
    Heading {
        label: String,
    },
    Message {
        text: String,
    },
    Package {
        name: String,
        description: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        status: Option<String>,
        enabled: bool,
        can_open: bool,
        can_toggle: bool,
        #[serde(default)]
        selected: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<String>,
        revision: String,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Open { package: String },
    SetEnabled { package: String, enabled: bool },
    ChooseRole { slot: String, candidate: String },
    ChooseTitlePolicy { package: String },
    ResetTitlePolicy,
    Write,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub action: Action,
    pub revision: Option<String>,
}

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if action == Action::Write {
            return self.can_write.then_some(Binding {
                action,
                revision: None,
            });
        }
        let row = self.rows.iter().find(|row| match (&row.item, &action) {
            (Item::Package { can_open, .. }, Action::Open { package }) => {
                *can_open && row.id == *package
            }
            (
                Item::Package {
                    can_toggle,
                    enabled,
                    ..
                },
                Action::SetEnabled {
                    package,
                    enabled: desired,
                },
            ) => *can_toggle && enabled != desired && row.id == *package,
            (
                Item::RoleChoice {
                    slot, candidate, ..
                },
                Action::ChooseRole {
                    slot: requested,
                    candidate: choice,
                },
            ) => slot == requested && candidate == choice,
            (
                Item::TitleChoice { package, .. },
                Action::ChooseTitlePolicy { package: choice },
            ) => package == choice,
            (Item::TitleReset, Action::ResetTitlePolicy) => true,
            _ => false,
        })?;
        let revision = match &row.item {
            Item::Package { revision, .. } => Some(revision.clone()),
            _ => None,
        };
        Some(Binding { action, revision })
    }
}
