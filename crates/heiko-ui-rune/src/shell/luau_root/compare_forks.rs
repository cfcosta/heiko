//! Host adapter and trusted drop-confirmation slot for Compare forks (#355).
//!
//! Verifies the live `Route::Compare { main, fork }` pair in exact order and
//! confirms both runs are still active (`fork_id != main_id`) before emitting
//! `WorkspaceEvent::KeepBranch` or `WorkspaceEvent::DropChild`.

use std::sync::{Arc, Mutex};

use heiko_agent::tool::RunId;
use heiko_ui_client::compare_forks::{
    Action,
    Binding,
    BranchCard,
    BranchRole,
    ConfirmDrop,
    DiffState,
    FileChangeKind,
    FileDiffSummary,
    MAX_BETWEEN_FILES,
    View,
};
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::Theme,
};
use heiko_ui_state::{
    route::Route,
    view::{CodeState, FileKind, FileStat, RunStatus, RunView},
    workspace::{WorkspaceEvent, replies},
};
use rune::El;

use super::{canonical_digest as digest, display_capped as display};
use crate::state::{RuneShellState, ShellLayout};

pub(super) const CONFIRM_SLOT: &str = "native/compare-forks-confirm";

pub(super) type PendingDropConfirm = Arc<Mutex<Option<(RunId, RunId)>>>;

#[derive(PartialEq)]
pub(super) struct CompareForks {
    pub(super) main_id: RunId,
    pub(super) fork_id: RunId,
    pub(super) both_active: bool,
    pub(super) view: View,
}

fn run_status_label(status: &RunStatus) -> &'static str {
    match status {
        RunStatus::Planning => "Planning",
        RunStatus::Running => "Running",
        RunStatus::Finished(_) => "Finished",
        RunStatus::Interrupted => "Interrupted",
    }
}

fn map_file_kind(kind: FileKind) -> FileChangeKind {
    match kind {
        FileKind::Added => FileChangeKind::Added,
        FileKind::Modified => FileChangeKind::Modified,
        FileKind::Removed => FileChangeKind::Removed,
    }
}

fn branch_files_summary(files: &[FileStat]) -> String {
    if files.is_empty() {
        return "No file changes recorded.".to_owned();
    }
    let added: usize = files.iter().map(|f| f.added).sum();
    let removed: usize = files.iter().map(|f| f.removed).sum();
    let noun = if files.len() == 1 { "file" } else { "files" };
    format!("{} {noun} changed (+{added} -{removed})", files.len())
}

fn build_branch_card(
    role: BranchRole,
    run_id: &RunId,
    run_view: Option<&RunView>,
    fallback_title: &str,
    fallback_model: &str,
    fallback_status: &str,
    diff_summary: String,
) -> BranchCard {
    let title = run_view
        .map(|r| r.title.as_str())
        .filter(|t| !t.is_empty())
        .unwrap_or(fallback_title);
    let status = run_view
        .map(|r| run_status_label(&r.status))
        .unwrap_or(fallback_status);
    let model = run_view
        .map(|r| r.model.as_str())
        .filter(|m| !m.is_empty())
        .unwrap_or(fallback_model);
    let turn_summary = match run_view {
        Some(r) => {
            let reply_count = replies(r);
            let turn_noun = if r.turn == 1 { "turn" } else { "turns" };
            let reply_noun = if reply_count == 1 { "reply" } else { "replies" };
            format!("{} {turn_noun} · {reply_count} {reply_noun}", r.turn)
        }
        None => format!("Run {}", run_id.0),
    };

    BranchCard {
        role,
        run_id: run_id.0.to_string(),
        title: display(title, 200),
        status: display(status, 60),
        model: display(model, 120),
        turn_summary: display(&turn_summary, 120),
        diff_summary: display(&diff_summary, 240),
    }
}

fn live_pair_valid(
    state: &RuneShellState,
    expected_main: &RunId,
    expected_fork: &RunId,
) -> bool {
    if expected_main == expected_fork
        || expected_main.0.is_empty()
        || expected_fork.0.is_empty()
    {
        return false;
    }
    state.with_workspace(|ws| {
        let Route::Compare { main, fork } = ws.route() else {
            return false;
        };
        if main != expected_main || fork != expected_fork {
            return false;
        }
        let main_ok = ws
            .synced
            .runs
            .iter()
            .find(|r| &r.id == expected_main)
            .is_some_and(|r| r.ending.is_none());
        let fork_ok = ws
            .synced
            .runs
            .iter()
            .find(|r| &r.id == expected_fork)
            .is_some_and(|r| r.ending.is_none());
        main_ok && fork_ok
    })
}

fn confirm_drop_if_current(
    state: &mut RuneShellState,
    expected_main: &RunId,
    expected_fork: &RunId,
    pending_confirm: &PendingDropConfirm,
) {
    let matched_pending = {
        let mut slot = pending_confirm.lock().unwrap();
        if slot.as_ref()
            == Some(&(expected_main.clone(), expected_fork.clone()))
        {
            *slot = None;
            true
        } else {
            false
        }
    };
    if !matched_pending {
        return;
    }
    if live_pair_valid(state, expected_main, expected_fork) {
        state
            .pending_workspace_events
            .push(WorkspaceEvent::DropChild {
                run: expected_fork.clone(),
            });
    }
}

impl CompareForks {
    pub(super) fn capture(
        state: &RuneShellState,
        pending_confirm: &PendingDropConfirm,
    ) -> Option<Self> {
        let (main_id, fork_id, main_view, fork_view, code_state, can_back) =
            state.with_workspace(|ws| {
                let Route::Compare { main, fork } = ws.route() else {
                    return None;
                };
                let main_id = main.clone();
                let fork_id = fork.clone();
                let main_view =
                    ws.synced.runs.iter().find(|r| r.id == main_id).cloned();
                let fork_view =
                    ws.synced.runs.iter().find(|r| r.id == fork_id).cloned();
                let code_state = ws
                    .synced
                    .branch_code
                    .get(&(main_id.clone(), fork_id.clone()))
                    .cloned();
                let can_back = ws.can_go_back();
                Some((
                    main_id, fork_id, main_view, fork_view, code_state,
                    can_back,
                ))
            })?;

        let both_active = main_id != fork_id
            && main_view.as_ref().is_some_and(|r| r.ending.is_none())
            && fork_view.as_ref().is_some_and(|r| r.ending.is_none());

        let pending_drop = {
            let mut slot = pending_confirm.lock().unwrap();
            let valid = both_active
                && slot.as_ref() == Some(&(main_id.clone(), fork_id.clone()));
            if valid {
                Some(ConfirmDrop {
                    main_id: main_id.0.to_string(),
                    fork_id: fork_id.0.to_string(),
                })
            } else {
                if slot.is_some() {
                    *slot = None;
                }
                None
            }
        };
        let has_confirm_slot = pending_drop.is_some();

        let main_summary =
            state.runs.iter().find(|r| r.id == main_id.0.as_ref());
        let fork_summary =
            state.runs.iter().find(|r| r.id == fork_id.0.as_ref());

        let main_title = main_summary
            .map(|r| r.title.as_str())
            .unwrap_or(main_id.0.as_ref());
        let fork_title = fork_summary
            .map(|r| r.title.as_str())
            .unwrap_or(fork_id.0.as_ref());
        let main_model = main_summary.map(|r| r.model.as_str()).unwrap_or("");
        let fork_model = fork_summary.map(|r| r.model.as_str()).unwrap_or("");
        let main_status =
            main_summary.map(|r| r.status.label()).unwrap_or("Ready");
        let fork_status =
            fork_summary.map(|r| r.status.label()).unwrap_or("Ready");

        let (main_diff, fork_diff, diff_state) = match code_state {
            Some(CodeState::Ready(code)) => {
                let between = code
                    .between
                    .iter()
                    .take(MAX_BETWEEN_FILES)
                    .map(|change| FileDiffSummary {
                        path: display(&change.stat.path, 240),
                        kind: map_file_kind(change.stat.kind),
                        added: change.stat.added,
                        removed: change.stat.removed,
                    })
                    .collect();
                (
                    branch_files_summary(&code.main),
                    branch_files_summary(&code.fork),
                    DiffState::Ready { between },
                )
            }
            Some(CodeState::Loading) => (
                "Loading main branch diff...".to_owned(),
                "Loading fork branch diff...".to_owned(),
                DiffState::Loading,
            ),
            Some(CodeState::Unavailable(reason)) => (
                "Diff unavailable.".to_owned(),
                "Diff unavailable.".to_owned(),
                DiffState::Unavailable {
                    reason: display(&reason, 240),
                },
            ),
            None => (
                "Main branch ready for comparison.".to_owned(),
                "Fork branch ready for comparison.".to_owned(),
                DiffState::Idle,
            ),
        };

        let main_card = build_branch_card(
            BranchRole::Main,
            &main_id,
            main_view.as_ref(),
            main_title,
            main_model,
            main_status,
            main_diff,
        );
        let fork_card = build_branch_card(
            BranchRole::Fork,
            &fork_id,
            fork_view.as_ref(),
            fork_title,
            fork_model,
            fork_status,
            fork_diff,
        );

        let revision = digest((
            main_id.0.as_ref(),
            fork_id.0.as_ref(),
            both_active,
            &main_card,
            &fork_card,
            &diff_state,
            &pending_drop,
            has_confirm_slot,
            can_back,
        ));

        let view = View {
            main_id: main_id.0.to_string(),
            fork_id: fork_id.0.to_string(),
            revision,
            main_card,
            fork_card,
            diff_state,
            pending_confirm: pending_drop,
            has_confirm_slot,
            can_back,
        };

        Some(Self {
            main_id,
            fork_id,
            both_active,
            view,
        })
    }

    pub(super) fn draw_confirm_slot(
        &self,
        layout: ShellLayout,
        theme: &Theme,
        pending_confirm: &PendingDropConfirm,
    ) -> Option<El> {
        if !self.view.has_confirm_slot || !self.both_active {
            return None;
        }
        let expected_main = self.main_id.clone();
        let expected_fork = self.fork_id.clone();
        let pending_confirm = Arc::clone(pending_confirm);
        let btn_sz = if layout.is_phone() {
            BtnSize::Touch
        } else {
            BtnSize::Base
        };
        Some(
            pieces::btn("Confirm drop fork", BtnKind::Danger, btn_sz, theme)
                .key("compare-confirm-drop-fork")
                .label("Confirm drop fork")
                .focusable(true)
                .on_press(move |state: &mut RuneShellState| {
                    confirm_drop_if_current(
                        state,
                        &expected_main,
                        &expected_fork,
                        &pending_confirm,
                    );
                }),
        )
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        if !self.view.admits(binding) {
            return false;
        }
        match &binding.action {
            Action::Back { .. } => true,
            Action::KeepMain { .. }
            | Action::KeepFork { .. }
            | Action::RequestDropFork { .. }
            | Action::CancelDrop { .. } => self.both_active,
        }
    }

    pub(super) fn apply(
        self,
        state: &mut RuneShellState,
        binding: &Binding,
        pending_confirm: &PendingDropConfirm,
    ) {
        let Some(live) = Self::capture(state, pending_confirm) else {
            return;
        };
        if live.main_id != self.main_id
            || live.fork_id != self.fork_id
            || !live.admits(binding)
        {
            return;
        }
        match &binding.action {
            Action::KeepMain { .. } => {
                *pending_confirm.lock().unwrap() = None;
                if live_pair_valid(state, &live.main_id, &live.fork_id) {
                    state
                        .pending_workspace_events
                        .push(WorkspaceEvent::KeepBranch { run: live.main_id });
                }
            }
            Action::KeepFork { .. } => {
                *pending_confirm.lock().unwrap() = None;
                if live_pair_valid(state, &live.main_id, &live.fork_id) {
                    state
                        .pending_workspace_events
                        .push(WorkspaceEvent::KeepBranch { run: live.fork_id });
                }
            }
            Action::RequestDropFork { .. } => {
                if live_pair_valid(state, &live.main_id, &live.fork_id) {
                    *pending_confirm.lock().unwrap() =
                        Some((live.main_id, live.fork_id));
                }
            }
            Action::CancelDrop { .. } => {
                *pending_confirm.lock().unwrap() = None;
            }
            Action::Back { .. } => {
                *pending_confirm.lock().unwrap() = None;
                if state.with_workspace(|ws| ws.can_go_back()) {
                    state.update_workspace(|ws| ((), ws.go_back()));
                }
            }
        }
    }
}
