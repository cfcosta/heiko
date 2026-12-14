//! Bounded repository status, details and exact repository commands.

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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected: Option<Row>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destinations: Option<Destinations>,
    pub can_move: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepoRun {
    pub title: String,
    pub status: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub id: String,
    pub revision: String,
    pub name: String,
    pub branch: String,
    pub project: String,
    pub open_prs: u32,
    #[serde(default)]
    pub runs: Vec<RepoRun>,
    #[serde(default)]
    pub unpushed: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Destinations {
    pub revision: String,
    pub count: usize,
    pub start: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor_index: Option<usize>,
    pub projects: Vec<Project>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Toggle { repository: String },
    Update { repository: String },
    OpenPicker { repository: String },
    ClosePicker { repository: String },
    Move { repository: String, project: String },
    Remove { repository: String },
}

impl Action {
    pub fn repository(&self) -> &str {
        match self {
            Self::Toggle { repository }
            | Self::Update { repository }
            | Self::OpenPicker { repository }
            | Self::ClosePicker { repository }
            | Self::Move { repository, .. }
            | Self::Remove { repository } => repository,
        }
    }
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let repository = action.repository();
        let row = if matches!(action, Action::Toggle { .. }) {
            self.rows.iter().find(|row| row.id == repository)?
        } else {
            self.selected.as_ref().filter(|row| row.id == repository)?
        };
        let allowed = match &action {
            Action::Toggle { .. } => self.destinations.is_none(),
            Action::Update { .. } | Action::Remove { .. } => {
                row.pending.is_none() && self.destinations.is_none()
            }
            Action::OpenPicker { .. } => {
                row.pending.is_none()
                    && self.can_move
                    && self.destinations.is_none()
            }
            Action::ClosePicker { .. } => self.destinations.is_some(),
            Action::Move { project, .. } => {
                row.pending.is_none()
                    && self.destinations.as_ref().is_some_and(|destinations| {
                        destinations
                            .projects
                            .iter()
                            .any(|entry| entry.id == *project)
                    })
            }
        };
        crate::common::bind_revision(allowed, &row.revision, action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_rows_row_defaults_runs_and_unpushed() {
        let json = serde_json::json!({
            "id": "heiko-agent",
            "revision": "rev-1",
            "name": "heiko-agent",
            "branch": "main",
            "project": "heiko-agent",
            "open_prs": 2
        });
        let row: Row = serde_json::from_value(json).unwrap();
        assert!(row.runs.is_empty());
        assert_eq!(row.unpushed, 0);
    }

    #[test]
    fn repository_rows_row_roundtrips_runs_and_unpushed() {
        let row = Row {
            id: "heiko-agent".into(),
            revision: "rev-1".into(),
            name: "heiko-agent".into(),
            branch: "main".into(),
            project: "heiko-agent".into(),
            open_prs: 2,
            runs: vec![
                RepoRun {
                    title: "retry-after".into(),
                    status: "running".into(),
                },
                RepoRun {
                    title: "rotation-jitter".into(),
                    status: "ready".into(),
                },
            ],
            unpushed: 3,
            pending: None,
            error: None,
        };
        let encoded = serde_json::to_value(&row).unwrap();
        let decoded: Row = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, row);
    }
}
