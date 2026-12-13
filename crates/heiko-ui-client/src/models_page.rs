//! Bounded model catalog and exact default-model selection for the Models page.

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
    pub has_accounts: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub id: String,
    pub revision: String,
    pub model: String,
    pub label: String,
    pub provider: String,
    pub context: String,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Select { row: String },
    Refresh {},
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub action: Action,
    pub revision: String,
}

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let revision = match &action {
            Action::Select { row } => {
                &self.rows.iter().find(|entry| &entry.id == row)?.revision
            }
            Action::Refresh {} => &self.revision,
        };
        Some(Binding {
            action,
            revision: revision.clone(),
        })
    }
}
