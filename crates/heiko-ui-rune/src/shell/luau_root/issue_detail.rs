//! Issue detail adapter composing the shared editor and scoped run launch.

use heiko_ui_client::issue_detail::{
    Action,
    Binding,
    DepLink,
    LaunchPhase,
    LinkedRun,
    PrLink,
    View,
};
use heiko_ui_plugin::points::{self, AtProject, IssueHead, ProposedMove};
use heiko_ui_state::{launch::LaunchState, route::Route};

use super::{canonical_digest as digest, display_capped as display};
use crate::{RuneShellState, plugins::contributions_by};

pub(super) const TRIAGE_SLOT: &str = "native/issue-detail-triage";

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
pub(super) struct IssueDetail {
    pub(super) view: View,
    project: String,
    issue_id: String,
    found_title: String,
    keeper: Option<(&'static str, Option<String>)>,
    found_issue: Option<IssueHead>,
    matching_moves: Vec<(&'static str, ProposedMove)>,
}

impl IssueDetail {
    pub(super) fn capture(state: &RuneShellState) -> Option<Self> {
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

        let waits_on: Vec<DepLink> = found_issue
            .as_ref()
            .map(|issue| {
                issue
                    .waits_on
                    .iter()
                    .map(|dep| DepLink {
                        id: dep.id.clone(),
                        title: if dep.title.is_empty() {
                            dep.id.clone()
                        } else {
                            display(&dep.title, 180)
                        },
                    })
                    .collect()
            })
            .unwrap_or_default();

        let blocks: Vec<DepLink> = found_issue
            .as_ref()
            .map(|issue| {
                issue
                    .blocks
                    .iter()
                    .map(|dep| DepLink {
                        id: dep.id.clone(),
                        title: if dep.title.is_empty() {
                            dep.id.clone()
                        } else {
                            display(&dep.title, 180)
                        },
                    })
                    .collect()
            })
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

    pub(super) fn draw_triage(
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
            stack = stack.child(crate::issues_screen::issue_triage_bar(
                plugin,
                edit_action.as_deref(),
                &self.project,
                issue,
                theme,
            ));
            has_any = true;
        }
        for (plugin, proposed) in &self.matching_moves {
            stack = stack.child(crate::issues_screen::proposed_moves_view(
                plugin,
                &self.project,
                std::slice::from_ref(proposed),
                theme,
            ));
            has_any = true;
        }
        has_any.then_some(stack)
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        match &binding.action {
            Action::Back {} => {
                state.update_workspace(|ws| ((), ws.return_to_issues()));
            }
            Action::StartRun { project, issue } => {
                if *project != self.project || *issue != self.issue_id {
                    return;
                }
                let mut model = state.with_workspace(|ws| {
                    let agent = if ws.synced.catalog.agent.is_empty() {
                        "coder"
                    } else {
                        ws.synced.catalog.agent.as_str()
                    };
                    let mut choice =
                        ws.synced.catalog.models.default_for(agent);
                    if choice.model.is_empty()
                        && let Some(first) =
                            ws.synced.catalog.models.options.first()
                    {
                        choice.model = first.id.clone();
                    }
                    choice
                });
                model.effort = state.selected_effort;
                model.speed = state.selected_speed;
                let now = heiko_ui_state::class_a::now_nanos();
                let start_issue_id = self.issue_id;
                let start_prompt = self.found_title;
                state.update_workspace(|ws| {
                    (
                        (),
                        ws.launch_issue(
                            start_issue_id,
                            start_prompt,
                            model,
                            now,
                        ),
                    )
                });
            }
            Action::OpenDep { project, issue } => {
                if *project != self.project {
                    return;
                }
                state.navigate_workspace(Route::issue(issue.clone()));
            }
            Action::OpenRun { run } => {
                state.apply(crate::ShellAction::Navigate(
                    crate::ShellRoute::Run(run.clone()),
                ));
            }
            Action::OpenEdit { project, issue } => {
                if *project != self.project || *issue != self.issue_id {
                    return;
                }
                if let (Some((plugin, edit_action)), Some(head)) =
                    (self.keeper, self.found_issue)
                {
                    let bundled_editor = plugin == "heiko-luau-plugins"
                        && edit_action.as_deref()
                            == Some("luau-project/heiko-issues/edit");
                    if bundled_editor
                        && state.open_client_issue_form(project, issue)
                    {
                        return;
                    }
                    crate::issues_screen::open_issue_edit(state, plugin, &head);
                }
            }
        }
    }
}
