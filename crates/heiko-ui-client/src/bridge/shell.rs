//! Native shell overlay DTOs shared between Rust and Luau.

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
