//! Desktop workspace terminal choices backed by the native picker.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub project: String,
    pub revision: String,
    pub repositories: Vec<String>,
    pub picker_open: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Open {},
    Cancel {},
    Launch { repository: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Terminal {
    pub project: String,
    pub revision: String,
    pub picker_open: bool,
    pub action: Action,
}

impl View {
    pub fn bind(&self, action: Action) -> Option<Terminal> {
        let valid = match &action {
            Action::Open {} => !self.repositories.is_empty(),
            Action::Cancel {} => self.picker_open,
            Action::Launch { repository } => {
                self.picker_open
                    && repository
                        .as_ref()
                        .is_none_or(|repo| self.repositories.contains(repo))
            }
        };
        valid.then(|| Terminal {
            project: self.project.clone(),
            revision: self.revision.clone(),
            picker_open: self.picker_open,
            action,
        })
    }
}
