#![allow(dead_code, unused_imports)]
pub(crate) mod types {
    // Bounded Issue detail snapshot and action contract for one project issue.

    use heiko_ui_client::common::bind_revision;
    use serde::{Deserialize, Serialize};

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
}
use heiko_ui_plugin::points::{self, AtProject, IssueHead, ProposedMove};
use heiko_ui_state::{launch::LaunchState, route::Route};
pub(crate) use types::*;

// Issue detail adapter composing the shared editor and scoped run launch.
pub(crate) use self::types::{DepLink, LaunchPhase, LinkedRun, PrLink, View};
use crate::{
    RuneShellState,
    plugins::contributions_by,
    shell::luau_root::{canonical_digest as digest, display_capped as display},
};

pub(crate) const TRIAGE_SLOT: &str = "native/issue-detail-triage";

fn multiline_capped(text: &str, limit: usize) -> String {
    let mut cleaned: String = text
        .chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .take(limit)
        .collect();
    cleaned.truncate(cleaned.floor_char_boundary(limit));
    cleaned
}

#[derive(PartialEq)]
pub(crate) struct IssueDetail {
    pub(crate) view: View,
    project: String,
    issue_id: String,
    found_title: String,
    keeper: Option<(&'static str, Option<String>)>,
    found_issue: Option<IssueHead>,
    matching_moves: Vec<(&'static str, ProposedMove)>,
}

impl IssueDetail {
    pub(crate) fn capture(state: &RuneShellState) -> Option<Self> {
        let (issue_id, project, launch_state_raw) =
            state.with_workspace(|workspace| {
                let Route::Issue { issue } = workspace.route() else {
                    return None;
                };
                Some((
                    issue.clone(),
                    workspace
                        .active_project_id()
                        .map(|id| id.0)
                        .unwrap_or_default(),
                    workspace
                        .issue_launch(issue)
                        .map(|launch| launch.state.clone()),
                ))
            })?;

        let mut found_issue: Option<IssueHead> = None;
        let mut found_column = String::new();
        let mut matching_moves: Vec<(&'static str, ProposedMove)> = Vec::new();
        let mut keeper: Option<(&'static str, Option<String>)> = None;

        if !project.is_empty() {
            let at = AtProject::new(project.clone());
            for (plugin, book) in contributions_by(state, points::ISSUES, &at) {
                if let Some(issue) = book.issue(&issue_id) {
                    found_column = book
                        .columns
                        .iter()
                        .find(|c| c.id == issue.column)
                        .map(|c| {
                            if c.title.is_empty() {
                                c.id.clone()
                            } else {
                                c.title.clone()
                            }
                        })
                        .unwrap_or_else(|| issue.column.clone());
                    for proposed in &book.moves {
                        if proposed.issue == issue_id {
                            matching_moves.push((plugin, proposed.clone()));
                        }
                    }
                    found_issue = Some(issue.clone());
                    keeper = Some((plugin, book.edit.clone()));
                    break;
                }
            }
        }

        let found = found_issue.is_some();
        let found_title = found_issue
            .as_ref()
            .map(|i| i.title.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| issue_id.clone());
        let title = display(&found_title, 240);
        let description = found_issue
            .as_ref()
            .map(|i| multiline_capped(&i.description, 16_384))
            .unwrap_or_default();
        let column = display(&found_column, 80);
        let priority = found_issue
            .as_ref()
            .map(|i| display(&i.priority, 32))
            .unwrap_or_default();
        let show_priority_pill = !priority.is_empty() && keeper.is_none();
        let tags: Vec<String> = found_issue
            .as_ref()
            .map(|i| i.tags.iter().map(|tag| display(tag, 64)).collect())
            .unwrap_or_default();

        let mut runs: Vec<LinkedRun> = Vec::new();
        if let Some(issue) = &found_issue {
            let mut raw_runs: Vec<(String, &'static str)> = Vec::new();
            for rid in &issue.runs {
                raw_runs.push((rid.0.to_string(), "working"));
            }
            if let Some(made_in) = &issue.made_in {
                let id_str = made_in.0.to_string();
                if !raw_runs.iter().any(|(r, _)| r == &id_str) {
                    raw_runs.push((id_str, "created in"));
                }
            }
            for (rid, kind) in raw_runs {
                let run_title = state
                    .runs
                    .iter()
                    .find(|r| r.id == rid)
                    .map(|r| display(&r.title, 180))
                    .unwrap_or_else(|| rid.clone());
                runs.push(LinkedRun {
                    id: rid,
                    title: run_title,
                    kind: kind.to_owned(),
                });
            }
        }

        let map_deps =
            |deps: &[heiko_ui_plugin::points::IssueRef]| -> Vec<DepLink> {
                deps.iter()
                    .map(|dep| DepLink {
                        id: dep.id.clone(),
                        title: if dep.title.is_empty() {
                            dep.id.clone()
                        } else {
                            display(&dep.title, 180)
                        },
                    })
                    .collect()
            };
        let waits_on = found_issue
            .as_ref()
            .map(|issue| map_deps(&issue.waits_on))
            .unwrap_or_default();
        let blocks = found_issue
            .as_ref()
            .map(|issue| map_deps(&issue.blocks))
            .unwrap_or_default();

        let prs: Vec<PrLink> = found_issue
            .as_ref()
            .map(|issue| {
                issue
                    .prs
                    .iter()
                    .map(|pr| PrLink {
                        repo: display(&pr.repo, 120),
                        number: pr.number,
                        state: display(&pr.state, 32),
                    })
                    .collect()
            })
            .unwrap_or_default();

        let (launch_state, launch_error) = match launch_state_raw {
            Some(LaunchState::Pending) => (LaunchPhase::Pending, None),
            Some(LaunchState::Failed(error)) => {
                (LaunchPhase::Failed, Some(display(&error, 240)))
            }
            None => (LaunchPhase::Idle, None),
        };

        let can_launch = found
            && !project.is_empty()
            && launch_state != LaunchPhase::Pending;
        let can_edit = found
            && !project.is_empty()
            && keeper
                .as_ref()
                .is_some_and(|(_, edit_action)| edit_action.is_some());
        let has_triage = found && !project.is_empty() && keeper.is_some();
        let has_moves = !matching_moves.is_empty() && !project.is_empty();

        let waits_ids: Vec<&str> =
            waits_on.iter().map(|dep| dep.id.as_str()).collect();
        let blocks_ids: Vec<&str> =
            blocks.iter().map(|dep| dep.id.as_str()).collect();
        let run_ids: Vec<&str> = runs.iter().map(|r| r.id.as_str()).collect();
        let revision = digest((
            &project,
            &issue_id,
            found,
            &title,
            &column,
            launch_state,
            can_launch,
            can_edit,
            &waits_ids,
            &blocks_ids,
            &run_ids,
        ));

        Some(Self {
            view: View {
                revision,
                project: project.clone(),
                issue: issue_id.clone(),
                found,
                title,
                description,
                column,
                priority,
                show_priority_pill,
                tags,
                runs,
                waits_on,
                blocks,
                prs,
                launch_state,
                launch_error,
                can_launch,
                can_edit,
                has_triage,
                has_moves,
            },
            project,
            issue_id,
            found_title,
            keeper,
            found_issue,
            matching_moves,
        })
    }

    pub(crate) fn draw_triage(
        &self,
        theme: &heiko_ui_kit_rune::theme::Theme,
    ) -> Option<rune::El> {
        if self.project.is_empty() {
            return None;
        }
        let mut stack = rune::col()
            .w_full()
            .min_w(0.0)
            .gap(heiko_ui_kit_rune::theme::sp(2.5));
        let mut has_any = false;
        if let (Some((plugin, edit_action)), Some(issue)) =
            (&self.keeper, &self.found_issue)
        {
            stack = stack.child(crate::issue_controls::issue_triage_bar(
                plugin,
                edit_action.as_deref(),
                &self.project,
                issue,
                theme,
            ));
            has_any = true;
        }
        for (plugin, proposed) in &self.matching_moves {
            stack = stack.child(crate::issue_controls::proposed_moves_view(
                plugin,
                &self.project,
                std::slice::from_ref(proposed),
                theme,
            ));
            has_any = true;
        }
        has_any.then_some(stack)
    }
}
