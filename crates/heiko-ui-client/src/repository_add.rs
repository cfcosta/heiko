//! The repository entry's destination and permitted actions.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub can_choose_folder: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clones: Option<Progress>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Choosing,
    Adding,
    Added,
    DestinationGone,
    AccessRevoked,
    ChooserFailed,
    ImportFailed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Progress {
    pub revision: String,
    pub count: usize,
    pub start: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor_index: Option<usize>,
    pub destination_available: bool,
    pub rows: Vec<CloneRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloneRow {
    pub id: String,
    pub revision: String,
    pub name: String,
    pub percent: u8,
    pub state: CloneStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloneStatus {
    Cloning,
    Ready,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Clone {},
    ChooseFolder {},
    RetryClone { row: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub action: Action,
    pub revision: String,
}

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let revision = match &action {
            Action::Clone {} if self.clones.is_none() => &self.revision,
            Action::ChooseFolder {} if self.can_choose_folder => &self.revision,
            Action::RetryClone { row } => {
                let progress = self
                    .clones
                    .as_ref()
                    .filter(|progress| progress.destination_available)?;
                &progress
                    .rows
                    .iter()
                    .find(|choice| {
                        &choice.id == row && choice.state == CloneStatus::Failed
                    })?
                    .revision
            }
            _ => return None,
        };
        Some(Binding {
            revision: revision.clone(),
            action,
        })
    }
}
