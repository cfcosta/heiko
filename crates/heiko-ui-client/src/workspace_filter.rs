//! The repository filter in the native combined workspace view.

use serde::{Deserialize, Serialize};

/// The snapshot and local selection shown when the button was created.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub project: String,
    pub revision: String,
    pub repositories: Vec<String>,
    pub selected: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectRepository {
    pub project: String,
    pub revision: String,
    pub selected: Option<String>,
    /// None selects the "All repos" filter.
    pub repository: Option<String>,
}

impl View {
    pub fn select(
        &self,
        repository: Option<String>,
    ) -> Option<SelectRepository> {
        if let Some(repository) = &repository
            && !self.repositories.contains(repository)
        {
            return None;
        }
        Some(SelectRepository {
            project: self.project.clone(),
            revision: self.revision.clone(),
            selected: self.selected.clone(),
            repository,
        })
    }
}
