//! Bounded repository status, details and exact repository commands.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub count: usize,
    pub start: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor_index: Option<usize>,
    pub rows: Vec<Row>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected: Option<Row>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destinations: Option<Destinations>,
    pub can_move: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub id: String,
    pub revision: String,
    pub name: String,
    pub branch: String,
    pub project: String,
    pub open_prs: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Destinations {
    pub revision: String,
    pub count: usize,
    pub start: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor_index: Option<usize>,
    pub projects: Vec<Project>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Toggle { repository: String },
    Update { repository: String },
    OpenPicker { repository: String },
    ClosePicker { repository: String },
    Move { repository: String, project: String },
    Remove { repository: String },
}

impl Action {
    pub fn repository(&self) -> &str {
        match self {
            Self::Toggle { repository }
            | Self::Update { repository }
            | Self::OpenPicker { repository }
            | Self::ClosePicker { repository }
            | Self::Move { repository, .. }
            | Self::Remove { repository } => repository,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub action: Action,
    pub revision: String,
}

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let repository = action.repository();
        let row = if matches!(action, Action::Toggle { .. }) {
            self.rows.iter().find(|row| row.id == repository)?
        } else {
            self.selected.as_ref().filter(|row| row.id == repository)?
        };
        let allowed = match &action {
            Action::Toggle { .. } => self.destinations.is_none(),
            Action::Update { .. } | Action::Remove { .. } => {
                row.pending.is_none() && self.destinations.is_none()
            }
            Action::OpenPicker { .. } => {
                row.pending.is_none()
                    && self.can_move
                    && self.destinations.is_none()
            }
            Action::ClosePicker { .. } => self.destinations.is_some(),
            Action::Move { project, .. } => {
                row.pending.is_none()
                    && self.destinations.as_ref().is_some_and(|destinations| {
                        destinations
                            .projects
                            .iter()
                            .any(|entry| entry.id == *project)
                    })
            }
        };
        allowed.then(|| Binding {
            action,
            revision: row.revision.clone(),
        })
    }
}
