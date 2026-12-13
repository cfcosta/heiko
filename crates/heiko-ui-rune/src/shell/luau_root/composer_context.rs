//! Host state projection, action validation, sealed plugin child mounts, and
//! answer routing for the composer issue picker and contributed composer bands.

use std::rc::Rc;

use heiko_agent::tool::RunId;
use heiko_ui_client::{
    composer::Mode,
    composer_context::{
        Action,
        Answer,
        Binding,
        Hint,
        IssueOption,
        MountSlot,
        View,
    },
};
use heiko_ui_plugin::{
    points::{self, AtProject, AtRun, ComposerAnswer},
    tree::Node,
};
use heiko_ui_state::{plugins::Origin, route::Route, view::RunView};
use rune::{El, col};

use super::{
    ActiveRoot,
    canonical_digest as digest,
    display_capped as display,
    scoped_plugin,
};
use crate::{
    RuneShellState,
    ShellAction,
    machines::ComposerPopover,
    plugins::{
        TreeScope,
        contributions_by,
        dispatch_plugin_action,
        plugin_tree,
        plugin_tree_scoped,
    },
};

pub(crate) const BAND_SLOT_PREFIX: &str = "plugin/composer-band/";
pub(crate) const REPLACEMENT_SLOT: &str = "plugin/composer-replacement";
pub(crate) const FETCH_PREFIX: &str = "heiko-composer-context/";

const MAX_ISSUES_PER_BOOK: usize = 16;

/// Result of checking whether a composer submission should route to an active
/// `COMPOSER_ANSWER` plugin target rather than plain `Say` / `NewRun`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnswerDispatch {
    /// Routed to the plugin's `COMPOSER_ANSWER` action via `PluginAct`.
    Dispatched,
    /// Rejected because the captured answer prompt was already resolved,
    /// changed, or the active run switched before submission.
    RejectedStale,
    /// No `COMPOSER_ANSWER` was active; normal `SubmitPrompt` handling applies.
    NotAnAnswer,
}

#[derive(Clone, PartialEq)]
struct BandMount {
    slot: String,
    owner: &'static str,
    node: Node,
}

#[derive(Clone, PartialEq)]
struct AnswerTarget {
    run_id: RunId,
    owner: &'static str,
    answer: ComposerAnswer,
}

#[derive(Clone, PartialEq)]
pub(crate) struct ComposerContext {
    pub(crate) view: View,
    mode: Mode,
    scope: scoped_plugin::Scope,
    target_run: Option<RunId>,
    hint_prompt: Option<String>,
    band_mounts: Vec<BandMount>,
    replacement_nodes: Vec<(&'static str, Node)>,
    answer_target: Option<AnswerTarget>,
}

impl ComposerContext {
    /// Captures the current project-scoped issues/hint (for `NewRun`) or
    /// run-scoped bands/replacement/answer (for `Run` and `Preview`).
    pub(crate) fn capture(state: &RuneShellState, mode: Mode) -> Self {
        let (route, project, picked_issue, target_run) =
            state.with_workspace(|workspace| {
                let route = workspace.route().clone();
                let project = workspace.active_project_id();
                let picked = workspace.new_run_issue().map(str::to_owned);
                let run = resolve_target_run(workspace, mode);
                (route, project, picked, run)
            });
        let project_name = project.as_ref().map(|id| id.0.clone());
        let scope = scoped_plugin::Scope::new(
            state,
            route.clone(),
            project_name.as_deref(),
        );

        let show_issue_picker = mode == Mode::NewRun;
        let issue_picker_open = show_issue_picker
            && state.composer_popover.is(ComposerPopover::Issue);
        let selected_issue_label = if show_issue_picker {
            picked_issue
                .clone()
                .unwrap_or_else(|| "no issue".to_owned())
        } else {
            "no issue".to_owned()
        };

        let mut issues = Vec::new();
        let mut hint = None;
        let mut hint_prompt = None;
        if show_issue_picker && let Some(project_id) = project.clone() {
            let at_project = AtProject {
                project: project_id,
            };
            for (_, book) in
                contributions_by(state, points::ISSUES, &at_project)
            {
                for issue in book.issues.iter().take(MAX_ISSUES_PER_BOOK) {
                    let active =
                        picked_issue.as_deref() == Some(issue.id.as_str());
                    issues.push(IssueOption {
                        id: issue.id.clone(),
                        title: display(&issue.title, 156),
                        active,
                    });
                }
            }
            if let Some((_, contributed)) =
                contributions_by(state, points::COMPOSER_HINT, &at_project)
                    .into_iter()
                    .next()
            {
                let has_prompt = !contributed.prompt.trim().is_empty();
                if has_prompt {
                    hint_prompt = Some(contributed.prompt);
                }
                hint = Some(Hint {
                    placeholder: display(&contributed.placeholder, 156),
                    has_prompt,
                });
            }
        }

        let mut bands = Vec::new();
        let mut band_mounts = Vec::new();
        let mut replacement = None;
        let mut replacement_nodes = Vec::new();
        let mut answer = None;
        let mut answer_target = None;

        if !show_issue_picker && let Some(run) = target_run.as_ref() {
            let at_run = AtRun { run: run.info() };
            for (index, (owner, node)) in
                contributions_by(state, points::COMPOSER_BAND, &at_run)
                    .into_iter()
                    .enumerate()
            {
                let mount = format!("{BAND_SLOT_PREFIX}{index}/{owner}");
                bands.push(MountSlot {
                    mount: mount.clone(),
                    owner: owner.to_owned(),
                });
                band_mounts.push(BandMount {
                    slot: mount,
                    owner,
                    node,
                });
            }
            if run.ending.is_none() {
                let replaced =
                    contributions_by(state, points::COMPOSER, &at_run);
                if let Some((first_owner, _)) = replaced.first() {
                    replacement = Some(MountSlot {
                        mount: REPLACEMENT_SLOT.to_owned(),
                        owner: (*first_owner).to_owned(),
                    });
                    replacement_nodes = replaced;
                }
                if let Some((owner, contributed)) =
                    contributions_by(state, points::COMPOSER_ANSWER, &at_run)
                        .into_iter()
                        .next()
                {
                    answer = Some(Answer {
                        placeholder: display(&contributed.placeholder, 156),
                        owner: owner.to_owned(),
                        action: contributed.action.clone(),
                    });
                    answer_target = Some(AnswerTarget {
                        run_id: run.id.clone(),
                        owner,
                        answer: contributed,
                    });
                }
            }
        }

        let target_run_id = target_run.as_ref().map(|run| run.id.clone());
        let revision = digest((
            mode,
            route_key(&route),
            &project_name,
            target_run_id.as_ref().map(|id| id.0.as_ref()),
            &picked_issue,
            show_issue_picker,
            issue_picker_open,
            &issues,
            &bands,
            &replacement,
            &hint,
            &answer,
            answer_target.as_ref().map(|target| &target.answer.args),
        ));

        Self {
            view: View {
                revision,
                project: project_name,
                show_issue_picker,
                issue_picker_open,
                selected_issue_label,
                issues,
                bands,
                replacement,
                hint,
                answer,
            },
            mode,
            scope,
            target_run: target_run_id,
            hint_prompt,
            band_mounts,
            replacement_nodes,
            answer_target,
        }
    }

    /// Returns `true` when `binding` is valid for this captured snapshot.
    pub(crate) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    /// Validates `binding` against live host state and applies it only if the
    /// exact revision, scope, and target remain current.
    pub(crate) fn apply(
        self,
        state: &mut RuneShellState,
        binding: &Binding,
    ) -> bool {
        if !self.scope.active(state) {
            return false;
        }
        let live = Self::capture(state, self.mode);
        if live.view.revision != self.view.revision || !live.admits(binding) {
            return false;
        }
        match &binding.action {
            Action::ToggleIssuePicker {} => {
                state.apply(ShellAction::ToggleComposerPopover(
                    ComposerPopover::Issue,
                ));
                true
            }
            Action::SelectIssue { id } => {
                state.apply(ShellAction::SelectIssue(id.clone()));
                true
            }
            Action::ApplyHint {} => {
                let Some(prompt) = live.hint_prompt else {
                    return false;
                };
                if !state.composer_text().trim().is_empty() {
                    return false;
                }
                state.set_composer_text(prompt);
                true
            }
        }
    }

    /// Routes composer submission to the active `COMPOSER_ANSWER` plugin action
    /// when current, or rejects stale submissions if the prompt resolved or the
    /// run changed since `self` was captured.
    pub(crate) fn dispatch_answer_if_current(
        &self,
        state: &mut RuneShellState,
        prompt: &str,
    ) -> AnswerDispatch {
        let live = Self::capture(state, self.mode);
        match (&self.answer_target, &live.answer_target) {
            (Some(captured), Some(current)) => {
                if !self.scope.active(state)
                    || self.target_run != live.target_run
                    || captured != current
                {
                    return AnswerDispatch::RejectedStale;
                }
                let mut args = match current.answer.args.clone() {
                    serde_json::Value::Object(map) => map,
                    _ => serde_json::Map::new(),
                };
                args.insert(
                    "text".to_owned(),
                    serde_json::Value::String(prompt.to_owned()),
                );
                let origin = Origin {
                    run: Some(current.run_id.clone()),
                    params: Default::default(),
                };
                state.clear_composer_draft_in_workspace();
                dispatch_plugin_action(
                    state,
                    current.owner,
                    &current.answer.action,
                    &serde_json::Value::Object(args),
                    &origin,
                );
                AnswerDispatch::Dispatched
            }
            (Some(_), None) => AnswerDispatch::RejectedStale,
            (None, Some(current)) => {
                if self.target_run != live.target_run {
                    return AnswerDispatch::RejectedStale;
                }
                let mut args = match current.answer.args.clone() {
                    serde_json::Value::Object(map) => map,
                    _ => serde_json::Map::new(),
                };
                args.insert(
                    "text".to_owned(),
                    serde_json::Value::String(prompt.to_owned()),
                );
                let origin = Origin {
                    run: Some(current.run_id.clone()),
                    params: Default::default(),
                };
                state.clear_composer_draft_in_workspace();
                dispatch_plugin_action(
                    state,
                    current.owner,
                    &current.answer.action,
                    &serde_json::Value::Object(args),
                    &origin,
                );
                AnswerDispatch::Dispatched
            }
            (None, None) => {
                if self.target_run != live.target_run
                    || !self.scope.active(state)
                {
                    AnswerDispatch::RejectedStale
                } else {
                    AnswerDispatch::NotAnAnswer
                }
            }
        }
    }

    /// Names of all sealed plugin child mounts exposed by this snapshot in
    /// contribution order.
    pub(crate) fn mount_names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self
            .band_mounts
            .iter()
            .map(|band| band.slot.as_str())
            .collect();
        if self.view.replacement.is_some() {
            names.push(REPLACEMENT_SLOT);
        }
        names
    }

    /// Draws one sealed plugin child mount (`COMPOSER_BAND` or `COMPOSER`
    /// replacement) while retaining the original plugin's ownership and scoped
    /// execution authority.
    pub(crate) fn draw_mount(
        &self,
        state: &RuneShellState,
        mount_name: &str,
        width: f32,
        mount_modal: Option<&dyn Fn(El)>,
        installation: Option<u64>,
    ) -> Option<El> {
        let run_id = self.target_run.clone()?;
        let origin = Origin {
            run: Some(run_id.clone()),
            params: Default::default(),
        };
        let tree_width = width.max(160.0);

        if let Some(band) =
            self.band_mounts.iter().find(|band| band.slot == mount_name)
        {
            let id = format!(
                "{}-{}-{}-{}",
                band.owner,
                points::COMPOSER_BAND.name,
                run_id.0,
                band.slot
            );
            return Some(draw_owned_node(
                state,
                band.owner,
                &id,
                &band.node,
                origin,
                tree_width,
                mount_modal,
                &self.scope,
                installation,
            ));
        }

        if mount_name == REPLACEMENT_SLOT && !self.replacement_nodes.is_empty()
        {
            let children: Vec<El> = self
                .replacement_nodes
                .iter()
                .enumerate()
                .map(|(index, (owner, node))| {
                    let id = format!(
                        "{owner}-{}-{}-{index}",
                        points::COMPOSER.name,
                        run_id.0
                    );
                    draw_owned_node(
                        state,
                        owner,
                        &id,
                        node,
                        origin.clone(),
                        tree_width,
                        mount_modal,
                        &self.scope,
                        installation,
                    )
                })
                .collect();
            return Some(col().w_full().min_w(0.0).children(children));
        }

        None
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_owned_node(
    state: &RuneShellState,
    owner: &'static str,
    id: &str,
    node: &Node,
    origin: Origin,
    width: f32,
    mount_modal: Option<&dyn Fn(El)>,
    scope: &scoped_plugin::Scope,
    installation: Option<u64>,
) -> El {
    if let Some(expected_installation) = installation {
        let scope = scope.clone();
        let tree_scope = TreeScope {
            permits: Rc::new(move |state| {
                matches!(
                    &state.window_root,
                    ActiveRoot::Installed {
                        installation: active,
                        ..
                    } if *active == expected_installation
                ) && state.client_consent.offer.is_none()
                    && !state.secret_entry_active()
                    && !state.effect_confirmations.is_active()
                    && scope.active(state)
            }),
            fetch_prefix: format!("{FETCH_PREFIX}{id}/"),
            setup_scope: None,
        };
        plugin_tree_scoped(
            state,
            owner,
            id,
            node,
            origin,
            width,
            mount_modal,
            tree_scope,
        )
    } else {
        plugin_tree(state, owner, id, node, origin, width)
    }
}

fn resolve_target_run(
    workspace: &heiko_ui_state::workspace::headless::HeadlessWorkspace,
    mode: Mode,
) -> Option<RunView> {
    match mode {
        Mode::NewRun => None,
        Mode::Run => {
            let Route::Run(run_id) = workspace.route() else {
                return None;
            };
            workspace
                .synced
                .runs
                .iter()
                .find(|run| {
                    &run.id == run_id && workspace.run_in_active_project(run)
                })
                .cloned()
        }
        Mode::Preview => {
            let target = workspace.composer_target_run()?;
            workspace
                .synced
                .runs
                .iter()
                .find(|run| {
                    run.id == target
                        && run.ending.is_none()
                        && workspace.run_in_active_project(run)
                })
                .cloned()
        }
    }
}

fn route_key(route: &Route) -> String {
    format!("{route:?}")
}
