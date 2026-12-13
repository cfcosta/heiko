//! Host projection, revision pinning, and single-path dispatch for composer
//! Send and Save actions (issue #339).

use heiko_agent::tool::RunId;
use heiko_ui_client::{
    composer::Mode,
    composer_submit::{Action, Binding, SaveState, View},
};
use heiko_ui_state::{models::ModelChoice, route::Route};

use super::{canonical_digest as digest, display_capped as display};
use crate::{
    ComposerImage,
    RuneShellState,
    ShellAction,
    shell::client_children::composer_mode,
};

const MAX_ERROR_LEN: usize = 320;

/// Exact composer payload frozen when a Send or Save binding is admitted.
///
/// Downstream delivery or ACK handling can compare this against live state so
/// a stale ACK for an older `draft_version` never clears newer draft text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FrozenSubmission {
    pub(crate) mode: Mode,
    pub(crate) project: String,
    pub(crate) target_run: Option<RunId>,
    pub(crate) draft_key: String,
    pub(crate) draft_version: String,
    pub(crate) text: String,
    pub(crate) images: Vec<ComposerImage>,
    pub(crate) selected_issue: Option<String>,
    pub(crate) model_choice: ModelChoice,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ComposerSubmit {
    pub(super) view: View,
    compact: bool,
    target_run: Option<RunId>,
    frozen_candidate: FrozenSubmission,
}

/// Computes the canonical digest of the exact submitted composer revision
/// without exposing raw draft text in the client view.
pub(super) fn compute_draft_version(
    draft_key: &str,
    text: &str,
    images: &[ComposerImage],
    selected_issue: Option<&str>,
    model_choice: &ModelChoice,
) -> String {
    digest((draft_key, text, images, selected_issue, model_choice))
}

/// Returns `true` when IME composition or any open composer/slash menu owns
/// the Enter key and must prevent Send or Save admission.
pub(super) fn ime_or_menu_owns_enter(state: &RuneShellState) -> bool {
    state.composer.is_composing()
        || state.composer_popover.is_open()
        || !state.slash_suggestions().is_empty()
}

fn send_label_for(mode: Mode) -> &'static str {
    match mode {
        Mode::NewRun => "Start",
        Mode::Run | Mode::Preview => "Send",
    }
}

impl ComposerSubmit {
    /// Captures the bounded, revision-pinned Send and Save view for the active
    /// composer. Returns `None` when no composer draft is active.
    pub(super) fn capture(
        state: &RuneShellState,
        compact: bool,
    ) -> Option<Self> {
        let (
            mode,
            project,
            target_run,
            target_available,
            draft_key,
            selected_issue,
        ) = state.with_workspace(|workspace| {
            let draft_key = workspace.composer_draft_key()?;
            let mode = composer_mode(
                workspace,
                workspace.selected_client_run().run(),
            )?;
            let project = workspace
                .active_project_id()
                .map(|id| id.0)
                .unwrap_or_default();
            let target_run = workspace.composer_target_run();
            let target_available = match target_run.as_ref() {
                Some(id) => workspace
                    .synced
                    .runs
                    .iter()
                    .any(|run| &run.id == id && run.ending.is_none()),
                None => {
                    matches!(workspace.route(), Route::NewRun)
                        && workspace.active_project_id().is_some()
                }
            };
            let selected_issue = if mode == Mode::NewRun {
                workspace.new_run_issue().map(str::to_owned)
            } else {
                None
            };
            Some((
                mode,
                project,
                target_run,
                target_available,
                draft_key,
                selected_issue,
            ))
        })?;

        let text = state.composer.text.clone();
        let images = state.composer_images.clone();
        let model_choice = state.active_model_choice();
        let draft_version = compute_draft_version(
            &draft_key,
            &text,
            &images,
            selected_issue.as_deref(),
            &model_choice,
        );

        let offline_blocked = state.remote_page_connection() == Some(false);
        let enter_owned = ime_or_menu_owns_enter(state);
        let has_content = !text.trim().is_empty() || !images.is_empty();
        let can_send = target_available
            && has_content
            && !state.composer_override_unavailable()
            && !offline_blocked
            && !enter_owned;

        let save_state = if mode != Mode::NewRun || compact {
            SaveState::Hidden
        } else if let Some(save) = state.composer_save() {
            if save.pending() {
                SaveState::Saving {
                    request: digest((&draft_key, save.submitted_text())),
                }
            } else if let Some(error) = &save.error {
                SaveState::Failed {
                    error: display(error, MAX_ERROR_LEN),
                    can_restore: state.composer_text() != save.submitted_text(),
                }
            } else if !text.trim().is_empty() {
                SaveState::Ready
            } else {
                SaveState::Hidden
            }
        } else if !text.trim().is_empty() {
            SaveState::Ready
        } else {
            SaveState::Hidden
        };

        let send_label = send_label_for(mode).to_owned();
        let target_run_str = target_run.as_ref().map(|id| id.0.to_string());
        let attachment_count = images.len();
        let model_id = model_choice.model.clone();

        let revision = digest((
            mode,
            &project,
            &target_run_str,
            &draft_key,
            &draft_version,
            can_send,
            &send_label,
            offline_blocked,
            enter_owned,
            attachment_count,
            &selected_issue,
            &model_id,
            &save_state,
        ));

        let view = View {
            mode,
            project: project.clone(),
            target_run: target_run_str,
            draft_key: draft_key.clone(),
            draft_version: draft_version.clone(),
            revision,
            can_send,
            send_label,
            offline_blocked,
            ime_or_menu_owns_enter: enter_owned,
            attachment_count,
            selected_issue: selected_issue.clone(),
            model_id,
            save_state,
        };

        let frozen_candidate = FrozenSubmission {
            mode,
            project,
            target_run: target_run.clone(),
            draft_key,
            draft_version,
            text,
            images,
            selected_issue,
            model_choice,
        };

        Some(Self {
            view,
            compact,
            target_run,
            frozen_candidate,
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    /// Single admission and dispatch path shared by pointer clicks,
    /// accessibility activation, and Enter (`on_submit`).
    ///
    /// Re-captures live state, verifies the exact `draft_key`, `draft_version`,
    /// `revision`, IME/menu ownership, and offline eligibility, freezes the
    /// submitted payload, and dispatches the existing shell action.
    pub(super) fn apply(
        self,
        state: &mut RuneShellState,
        binding: &Binding,
    ) -> Option<FrozenSubmission> {
        let live = Self::capture(state, self.compact)?;
        if live.view.draft_key != self.view.draft_key
            || live.view.project != self.view.project
            || live.target_run != self.target_run
            || !live.admits(binding)
        {
            return None;
        }

        let frozen = live.frozen_candidate.clone();
        match &binding.action {
            Action::Send {
                draft_key,
                draft_version,
                ..
            } => {
                if state.composer_override_unavailable()
                    || ime_or_menu_owns_enter(state)
                    || live.view.offline_blocked
                    || draft_key != &live.view.draft_key
                    || draft_version != &live.view.draft_version
                {
                    return None;
                }
                state.apply(ShellAction::SubmitPrompt);
                Some(frozen)
            }
            Action::Save {
                draft_key,
                draft_version,
                ..
            }
            | Action::RetrySave {
                draft_key,
                draft_version,
                ..
            } => {
                if state.composer_override_unavailable()
                    || ime_or_menu_owns_enter(state)
                    || live.view.offline_blocked
                    || draft_key != &live.view.draft_key
                    || draft_version != &live.view.draft_version
                {
                    return None;
                }
                state.apply(ShellAction::SaveForLater);
                Some(frozen)
            }
            Action::RestoreSavedDraft { draft_key, .. } => {
                if draft_key != &live.view.draft_key {
                    return None;
                }
                state.dismiss_composer_save(true);
                Some(frozen)
            }
            Action::DismissSave { draft_key, .. } => {
                if draft_key != &live.view.draft_key {
                    return None;
                }
                state.dismiss_composer_save(false);
                Some(frozen)
            }
        }
    }

    /// Routes Enter (`on_submit`) through the exact same revision-pinned
    /// [`Self::apply`] path as pointer and accessibility activation.
    pub(super) fn submit_from_enter(
        state: &mut RuneShellState,
        compact: bool,
    ) -> Option<FrozenSubmission> {
        let captured = Self::capture(state, compact)?;
        let binding = captured.view.bind(Action::Send {
            draft_key: captured.view.draft_key.clone(),
            draft_version: captured.view.draft_version.clone(),
            revision: captured.view.revision.clone(),
        })?;
        captured.apply(state, &binding)
    }

    /// Returns `true` only when the live composer still holds the exact
    /// `(draft_key, draft_version)` that was frozen at submission time.
    ///
    /// A stale success or ACK for an older `draft_version` MUST NOT clear
    /// newer text typed after submission.
    pub(super) fn can_clear_draft_for_ack(
        state: &RuneShellState,
        submitted: &FrozenSubmission,
        compact: bool,
    ) -> bool {
        Self::capture(state, compact).is_some_and(|live| {
            live.view.draft_key == submitted.draft_key
                && live.view.draft_version == submitted.draft_version
        })
    }
}
