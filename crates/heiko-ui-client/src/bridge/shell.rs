//! Native shell overlay DTOs shared between Rust and Luau.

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
