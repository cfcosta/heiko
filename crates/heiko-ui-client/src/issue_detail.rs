//! Bounded Issue detail snapshot and action contract for one project issue.

use serde::{Deserialize, Serialize};

use crate::common::{bind_revision, impl_revision_view};

pub const LUAU_TYPES: &str = concat!(
    "export type IssueDetailLaunchState = \"idle\" | \"pending\" | \"failed\"\n",
    "export type IssueDetailRun = {\n",
    "    read id: string,\n",
    "    read title: string,\n",
    "    read kind: string,\n",
    "}\n",
    "export type IssueDetailDep = {\n",
    "    read id: string,\n",
    "    read title: string,\n",
    "}\n",
    "export type IssueDetailPr = {\n",
    "    read repo: string,\n",
    "    read number: number,\n",
    "    read state: string,\n",
    "}\n",
    "export type IssueDetail = {\n",
    "    read revision: string,\n",
    "    read project: string,\n",
    "    read issue: string,\n",
    "    read found: boolean,\n",
    "    read title: string,\n",
    "    read description: string,\n",
    "    read column: string,\n",
    "    read priority: string,\n",
    "    read show_priority_pill: boolean,\n",
    "    read tags: { read [number]: string },\n",
    "    read runs: { read [number]: IssueDetailRun },\n",
    "    read waits_on: { read [number]: IssueDetailDep },\n",
    "    read blocks: { read [number]: IssueDetailDep },\n",
    "    read prs: { read [number]: IssueDetailPr },\n",
    "    read launch_state: IssueDetailLaunchState,\n",
    "    read launch_error: string?,\n",
    "    read can_launch: boolean,\n",
    "    read can_edit: boolean,\n",
    "    read has_triage: boolean,\n",
    "    read has_moves: boolean,\n",
    "}\n",
    "export type IssueDetailAction =\n",
    "    | { read kind: \"back\" }\n",
    "    | { read kind: \"start_run\", read project: string, read issue: string }\n",
    "    | { read kind: \"open_dep\", read project: string, read issue: string }\n",
    "    | { read kind: \"open_run\", read run: string }\n",
    "    | { read kind: \"open_edit\", read project: string, read issue: string }\n",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchPhase {
    Idle,
    Pending,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkedRun {
    pub id: String,
    pub title: String,
    pub kind: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DepLink {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrLink {
    pub repo: String,
    pub number: u64,
    pub state: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub project: String,
    pub issue: String,
    pub found: bool,
    pub title: String,
    pub description: String,
    pub column: String,
    pub priority: String,
    pub show_priority_pill: bool,
    pub tags: Vec<String>,
    pub runs: Vec<LinkedRun>,
    pub waits_on: Vec<DepLink>,
    pub blocks: Vec<DepLink>,
    pub prs: Vec<PrLink>,
    pub launch_state: LaunchPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_error: Option<String>,
    pub can_launch: bool,
    pub can_edit: bool,
    pub has_triage: bool,
    pub has_moves: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Back {},
    StartRun { project: String, issue: String },
    OpenDep { project: String, issue: String },
    OpenRun { run: String },
    OpenEdit { project: String, issue: String },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let allowed = match &action {
            Action::Back {} => true,
            Action::StartRun { project, issue } => {
                self.found
                    && self.can_launch
                    && !project.is_empty()
                    && *project == self.project
                    && *issue == self.issue
            }
            Action::OpenDep { project, issue } => {
                !project.is_empty()
                    && *project == self.project
                    && (self.waits_on.iter().any(|dep| dep.id == *issue)
                        || self.blocks.iter().any(|dep| dep.id == *issue))
            }
            Action::OpenRun { run } => {
                self.runs.iter().any(|entry| entry.id == *run)
            }
            Action::OpenEdit { project, issue } => {
                self.found
                    && self.can_edit
                    && !project.is_empty()
                    && *project == self.project
                    && *issue == self.issue
            }
        };
        bind_revision(allowed, &self.revision, action)
    }
}

impl_revision_view!(View, Action);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_kit::assert_bind_admits_and_rejects_stale;

    fn sample_view() -> View {
        View {
            revision: "rev-1".into(),
            project: "alpha".into(),
            issue: "B".into(),
            found: true,
            title: "Beta issue B".into(),
            description: "Detailed body".into(),
            column: "In progress".into(),
            priority: "P1".into(),
            show_priority_pill: false,
            tags: vec!["bugs".into()],
            runs: vec![LinkedRun {
                id: "run-1".into(),
                title: "Fix retry loop".into(),
                kind: "working".into(),
            }],
            waits_on: vec![DepLink {
                id: "A".into(),
                title: "Alpha issue A".into(),
            }],
            blocks: vec![DepLink {
                id: "C".into(),
                title: "Gamma issue C".into(),
            }],
            prs: vec![PrLink {
                repo: "acme/app".into(),
                number: 42,
                state: "open".into(),
            }],
            launch_state: LaunchPhase::Idle,
            launch_error: None,
            can_launch: true,
            can_edit: true,
            has_triage: true,
            has_moves: false,
        }
    }

    #[test]
    fn issue_detail_binds_valid_actions_and_rejects_stale_or_cross_project_targets()
     {
        let view = sample_view();
        assert_bind_admits_and_rejects_stale(&view, Action::Back {}, "rev-1");
        let start = assert_bind_admits_and_rejects_stale(
            &view,
            Action::StartRun {
                project: "alpha".into(),
                issue: "B".into(),
            },
            "rev-1",
        );
        let dep_waits = assert_bind_admits_and_rejects_stale(
            &view,
            Action::OpenDep {
                project: "alpha".into(),
                issue: "A".into(),
            },
            "rev-1",
        );
        assert_bind_admits_and_rejects_stale(
            &view,
            Action::OpenDep {
                project: "alpha".into(),
                issue: "C".into(),
            },
            "rev-1",
        );
        assert_bind_admits_and_rejects_stale(
            &view,
            Action::OpenRun {
                run: "run-1".into(),
            },
            "rev-1",
        );
        let open_edit = assert_bind_admits_and_rejects_stale(
            &view,
            Action::OpenEdit {
                project: "alpha".into(),
                issue: "B".into(),
            },
            "rev-1",
        );

        // Cross-project or wrong-issue targets are rejected.
        assert!(
            view.bind(Action::StartRun {
                project: "beta".into(),
                issue: "B".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::StartRun {
                project: "alpha".into(),
                issue: "A".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::OpenDep {
                project: "beta".into(),
                issue: "A".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::OpenDep {
                project: "alpha".into(),
                issue: "missing".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::OpenRun {
                run: "missing".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::OpenEdit {
                project: "beta".into(),
                issue: "B".into(),
            })
            .is_none()
        );

        // Removed issue rejects launch and edit, but still allows Back.
        let mut removed = view.clone();
        removed.revision = "rev-2".into();
        removed.found = false;
        removed.can_launch = false;
        removed.can_edit = false;
        assert!(!removed.admits(&start));
        assert!(!removed.admits(&open_edit));
        assert!(removed.bind(Action::Back {}).is_some());

        // Project switch with the same issue ID rejects the old binding.
        let mut switched = view.clone();
        switched.project = "beta".into();
        switched.revision = "rev-3".into();
        assert!(!switched.admits(&start));
        assert!(!switched.admits(&dep_waits));
        assert!(!switched.admits(&open_edit));

        // Pending launch disables start_run.
        let mut pending = view;
        pending.launch_state = LaunchPhase::Pending;
        pending.can_launch = false;
        pending.revision = "rev-4".into();
        assert!(!pending.admits(&start));
    }
}
