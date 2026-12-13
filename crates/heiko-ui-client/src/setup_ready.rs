//! Projection and typed actions for the first task and its prerequisites.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub clone_revision: String,
    pub count: usize,
    pub start: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor_index: Option<usize>,
    pub clones: Vec<CloneRow>,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting: Option<String>,
    pub can_start: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloneRow {
    pub id: String,
    pub revision: String,
    pub name: String,
    pub state: CloneState,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CloneState {
    Ready,
    Progress { detail: String, percent: u8 },
    Failed { message: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Retry { row: String },
    Start {},
    Skip {},
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub action: Action,
    pub revision: String,
}

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let revision = match &action {
            Action::Retry { row } => {
                &self
                    .clones
                    .iter()
                    .find(|clone| {
                        &clone.id == row
                            && matches!(clone.state, CloneState::Failed { .. })
                    })?
                    .revision
            }
            Action::Start {} | Action::Skip {} => &self.revision,
        };
        Some(Binding {
            action,
            revision: revision.clone(),
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        (self.can_start || !matches!(binding.action, Action::Start {}))
            && self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}
