//! Native shell overlay and workspace-control DTOs shared between Rust and Luau.

pub mod project_picker {
    use serde::{Deserialize, Serialize};

    pub const OVERLAY: &str = "project-create";
    pub const NAME_EDITOR_SLOT: &str = "native/project-create-name";

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum Phase {
        Editing,
        Saving,
        Rejected,
        Offline,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct View {
        pub revision: String,
        pub open: bool,
        pub phase: Phase,
        pub valid_name: bool,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum Action {
        Cancel,
        Submit,
    }

    pub type Binding = crate::RevisionBinding<Action>;

    impl View {
        pub fn bind(&self, action: Action) -> Binding {
            Binding {
                revision: self.revision.clone(),
                action,
            }
        }

        pub fn admits(&self, binding: &Binding) -> bool {
            self.open
                && self.revision == binding.revision
                && match binding.action {
                    Action::Cancel => self.phase != Phase::Saving,
                    Action::Submit => {
                        self.valid_name
                            && matches!(
                                self.phase,
                                Phase::Editing | Phase::Rejected
                            )
                    }
                }
        }
    }
}

pub mod search {
    use serde::{Deserialize, Serialize};

    pub const MAX_RESULTS: usize = 100;
    pub const QUERY_FIELD: &str = "search-query";

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct View {
        pub revision: String,
        pub query: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub selected: Option<String>,
        pub rows: Vec<Row>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Row {
        pub id: String,
        pub label: String,
        pub detail: String,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
    pub enum Action {
        Open { row: String },
        Close,
    }

    pub type Binding = crate::RevisionBinding<Action>;

    impl View {
        pub fn contains(&self, id: &str) -> bool {
            self.rows.iter().any(|row| row.id == id)
        }

        pub fn bind(&self, action: Action) -> Option<Binding> {
            if let Action::Open { row } = &action
                && !self.contains(row)
            {
                return None;
            }
            Some(Binding::new(&self.revision, action))
        }

        pub fn admits(&self, binding: &Binding) -> bool {
            self.bind(binding.action.clone()).as_ref() == Some(binding)
        }
    }
}

pub mod workspace_filter {
    use serde::{Deserialize, Serialize};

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
}

pub mod workspace_terminal {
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
}
