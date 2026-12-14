//! Bounded Issues board, list, filters, counts, and contributed view switcher
//! for one project.

use serde::{Deserialize, Serialize};

pub const LUAU_TYPES: &str = concat!(
    "export type IssuesBoardMode = \"board\" | \"list\"\n",
    "export type IssuesBoardColumn = {\n",
    "    read id: string,\n",
    "    read title: string,\n",
    "    read count: number,\n",
    "    read selected: boolean,\n",
    "}\n",
    "export type IssuesBoardFilter = {\n",
    "    read id: string,\n",
    "    read label: string,\n",
    "    read active: boolean,\n",
    "}\n",
    "export type IssuesBoardView = {\n",
    "    read id: string,\n",
    "    read label: string,\n",
    "    read selected: boolean,\n",
    "}\n",
    "export type IssuesBoardItem = {\n",
    "    read id: string,\n",
    "    read revision: string,\n",
    "    read title: string,\n",
    "    read column: string,\n",
    "    read column_title: string,\n",
    "    read priority: string,\n",
    "    read runs: number,\n",
    "    read run_title: string?,\n",
    "    read run_status: string?,\n",
    "    read blocked_by: string?,\n",
    "    read can_start_run: boolean,\n",
    "}\n",
    "export type IssuesBoard = {\n",
    "    read revision: string,\n",
    "    read controls_revision: string,\n",
    "    read project: string,\n",
    "    read mode: IssuesBoardMode,\n",
    "    read has_book: boolean,\n",
    "    read has_moves: boolean,\n",
    "    read can_create_issue: boolean,\n",
    "    read total_count: number,\n",
    "    read filtered_count: number,\n",
    "    read selected_column: string?,\n",
    "    read columns: { read [number]: IssuesBoardColumn },\n",
    "    read filters: { read [number]: IssuesBoardFilter },\n",
    "    read views: { read [number]: IssuesBoardView },\n",
    "    read issues: { read [number]: IssuesBoardItem },\n",
    "}\n",
    "export type IssuesBoardAction =\n",
    "    | { read kind: \"mode\", read mode: IssuesBoardMode }\n",
    "    | { read kind: \"column\", read column: string }\n",
    "    | { read kind: \"filter\", read filter: string }\n",
    "    | { read kind: \"open_view\", read view: string }\n",
    "    | { read kind: \"open_issue\", read issue: string }\n",
    "    | { read kind: \"start_run\", read id: string }\n",
    "    | { read kind: \"new_issue\" }\n",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Board,
    List,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Column {
    pub id: String,
    pub title: String,
    pub count: usize,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    pub id: String,
    pub label: String,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContributedView {
    pub id: String,
    pub label: String,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IssueItem {
    pub id: String,
    pub revision: String,
    pub title: String,
    pub column: String,
    pub column_title: String,
    pub priority: String,
    pub runs: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_by: Option<String>,
    #[serde(default)]
    pub can_start_run: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub controls_revision: String,
    pub project: String,
    pub mode: Mode,
    pub has_book: bool,
    pub has_moves: bool,
    #[serde(default)]
    pub can_create_issue: bool,
    pub total_count: usize,
    pub filtered_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_column: Option<String>,
    pub columns: Vec<Column>,
    pub filters: Vec<Filter>,
    pub views: Vec<ContributedView>,
    pub issues: Vec<IssueItem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Mode { mode: Mode },
    Column { column: String },
    Filter { filter: String },
    OpenView { view: String },
    OpenIssue { issue: String },
    StartRun { id: String },
    NewIssue,
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let revision = match &action {
            Action::Mode { .. } => &self.controls_revision,
            Action::Column { column } => {
                self.columns.iter().find(|entry| entry.id == *column)?;
                &self.controls_revision
            }
            Action::Filter { filter } => {
                self.filters.iter().find(|entry| entry.id == *filter)?;
                &self.controls_revision
            }
            Action::OpenView { view } => {
                self.views.iter().find(|entry| entry.id == *view)?;
                &self.controls_revision
            }
            Action::OpenIssue { issue } => {
                &self
                    .issues
                    .iter()
                    .find(|entry| entry.id == *issue)?
                    .revision
            }
            Action::StartRun { id } => {
                let entry = self.issues.iter().find(|entry| entry.id == *id)?;
                if !entry.can_start_run {
                    return None;
                }
                &entry.revision
            }
            Action::NewIssue => {
                if !self.can_create_issue {
                    return None;
                }
                &self.controls_revision
            }
        };
        Some(Binding {
            action,
            revision: revision.clone(),
        })
    }
}

crate::common::impl_revision_view!(View, Action);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_kit::assert_bind_admits_and_rejects_stale;

    fn sample_view() -> View {
        View {
            revision: "rev-1".into(),
            controls_revision: "ctrl-1".into(),
            project: "work".into(),
            mode: Mode::Board,
            has_book: true,
            has_moves: false,
            can_create_issue: true,
            total_count: 2,
            filtered_count: 2,
            selected_column: Some("ready".into()),
            columns: vec![
                Column {
                    id: "ready".into(),
                    title: "Ready".into(),
                    count: 1,
                    selected: true,
                },
                Column {
                    id: "in_progress".into(),
                    title: "In progress".into(),
                    count: 1,
                    selected: false,
                },
            ],
            filters: vec![Filter {
                id: "p0".into(),
                label: "P0".into(),
                active: false,
            }],
            views: vec![ContributedView {
                id: "graph".into(),
                label: "Graph".into(),
                selected: false,
            }],
            issues: vec![
                IssueItem {
                    id: "is-1".into(),
                    revision: "item-1".into(),
                    title: "First issue".into(),
                    column: "ready".into(),
                    column_title: "Ready".into(),
                    priority: "P0".into(),
                    runs: 0,
                    run_title: None,
                    run_status: None,
                    blocked_by: None,
                    can_start_run: true,
                },
                IssueItem {
                    id: "is-2".into(),
                    revision: "item-2".into(),
                    title: "Active issue".into(),
                    column: "in_progress".into(),
                    column_title: "In progress".into(),
                    priority: "P1".into(),
                    runs: 1,
                    run_title: Some("backoff, fork".into()),
                    run_status: Some("done".into()),
                    blocked_by: None,
                    can_start_run: false,
                },
            ],
        }
    }

    #[test]
    fn issues_board_binds_valid_actions_and_rejects_stale_or_missing_targets() {
        let view = sample_view();
        let mode = assert_bind_admits_and_rejects_stale(
            &view,
            Action::Mode { mode: Mode::List },
            "ctrl-1",
        );
        assert_bind_admits_and_rejects_stale(
            &view,
            Action::Column {
                column: "in_progress".into(),
            },
            "ctrl-1",
        );
        assert_bind_admits_and_rejects_stale(
            &view,
            Action::Filter {
                filter: "p0".into(),
            },
            "ctrl-1",
        );
        let contrib = assert_bind_admits_and_rejects_stale(
            &view,
            Action::OpenView {
                view: "graph".into(),
            },
            "ctrl-1",
        );
        let issue = assert_bind_admits_and_rejects_stale(
            &view,
            Action::OpenIssue {
                issue: "is-1".into(),
            },
            "item-1",
        );
        let start_run = assert_bind_admits_and_rejects_stale(
            &view,
            Action::StartRun { id: "is-1".into() },
            "item-1",
        );
        let new_issue = assert_bind_admits_and_rejects_stale(
            &view,
            Action::NewIssue,
            "ctrl-1",
        );

        assert!(
            view.bind(Action::Column {
                column: "missing".into()
            })
            .is_none()
        );
        assert!(
            view.bind(Action::Filter {
                filter: "missing".into()
            })
            .is_none()
        );
        assert!(
            view.bind(Action::OpenView {
                view: "missing".into()
            })
            .is_none()
        );
        assert!(
            view.bind(Action::OpenIssue {
                issue: "missing".into()
            })
            .is_none()
        );
        assert!(
            view.bind(Action::StartRun { id: "is-2".into() }).is_none(),
            "StartRun rejected when can_start_run is false"
        );
        assert!(
            view.bind(Action::StartRun {
                id: "missing".into()
            })
            .is_none()
        );

        let mut withdrawn = view.clone();
        withdrawn.controls_revision = "ctrl-2".into();
        withdrawn.views.clear();
        withdrawn.can_create_issue = false;
        assert!(!withdrawn.admits(&contrib));
        assert!(!withdrawn.admits(&mode));
        assert!(!withdrawn.admits(&new_issue));
        assert!(withdrawn.bind(Action::NewIssue).is_none());

        let mut changed_issue = view;
        changed_issue.issues[0].revision = "item-1b".into();
        changed_issue.issues[0].can_start_run = false;
        assert!(!changed_issue.admits(&issue));
        assert!(!changed_issue.admits(&start_run));
        assert!(
            changed_issue
                .bind(Action::StartRun { id: "is-1".into() })
                .is_none()
        );
    }
}
