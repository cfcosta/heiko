//! Bounded Inbox summaries and selection bindings for one project and tab.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor_index: Option<usize>,
    pub rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub id: String,
    pub revision: String,
    pub title: String,
    pub caption: String,
    pub selected: bool,
    pub selectable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Tab { done: bool },
    Select { row: String },
    Preview { row: String },
    NewRun {},
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let revision = match &action {
            Action::Tab { .. } | Action::NewRun {} => &self.controls_revision,
            Action::Preview { row } => {
                &self.rows.iter().find(|entry| entry.id == *row)?.revision
            }
            Action::Select { row } => {
                &self
                    .rows
                    .iter()
                    .find(|entry| entry.id == *row && entry.selectable)?
                    .revision
            }
        };
        Some(Binding {
            action,
            revision: revision.clone(),
        })
    }
}
