//! Desktop navigation rows and authority-free action names.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sidebar {
    pub revision: String,
    pub count: usize,
    pub start: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor_index: Option<usize>,
    pub rows: Vec<Row>,
    #[serde(default)]
    pub footer_rows: Vec<Row>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub id: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub selected: bool,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Kind {
    Heading,
    Link,
    Run {
        status: String,
        child: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        collapsed: Option<bool>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Open { row: String },
    ToggleGroup { row: String },
}

pub type Binding = crate::RevisionBinding<Action>;

impl Sidebar {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let mut all_rows = self.rows.iter().chain(self.footer_rows.iter());
        let valid = match &action {
            Action::Open { row } => all_rows.any(|candidate| {
                candidate.id == *row && candidate.kind != Kind::Heading
            }),
            Action::ToggleGroup { row } => all_rows.any(|candidate| {
                candidate.id == *row
                    && matches!(
                        candidate.kind,
                        Kind::Run {
                            collapsed: Some(_),
                            ..
                        }
                    )
            }),
        };
        valid.then(|| Binding {
            revision: self.revision.clone(),
            action,
        })
    }
}
