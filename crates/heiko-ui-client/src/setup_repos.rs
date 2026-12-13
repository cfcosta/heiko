//! The repository picker data and the actions available on its current rows.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub form_revision: String,
    pub count: usize,
    pub start: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor_index: Option<usize>,
    pub rows: Vec<Row>,
    pub total_repositories: usize,
    pub selected: usize,
    pub unavailable_selected: usize,
    pub title: String,
    pub show_project_name: bool,
    pub state: FetchState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub more: Option<String>,
    pub submit: String,
    pub can_submit: bool,
    pub can_skip: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub id: String,
    pub revision: String,
    pub name: String,
    pub description: String,
    pub branch: String,
    pub selected: bool,
    pub available: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FetchState {
    Idle,
    Loading,
    Empty,
    Ready,
    Failed { message: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Toggle { row: String },
    Retry {},
    More {},
    Submit {},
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
            Action::Toggle { row } => {
                &self.rows.iter().find(|entry| &entry.id == row)?.revision
            }
            Action::Retry {}
                if matches!(
                    self.state,
                    FetchState::Empty | FetchState::Failed { .. }
                ) =>
            {
                &self.form_revision
            }
            Action::More {} if self.more.is_some() => &self.form_revision,
            Action::Submit {} => &self.form_revision,
            Action::Skip {} if self.can_skip => &self.form_revision,
            _ => return None,
        };
        Some(Binding {
            action,
            revision: revision.clone(),
        })
    }
}
