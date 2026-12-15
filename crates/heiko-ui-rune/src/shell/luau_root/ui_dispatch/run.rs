//! Direct-bridge action dispatcher for Run, Transcript, Inspector, and
//! Composer screens (Wave B7).
//!
//! Validates every incoming `Effect::Dispatch` payload directly against live
//! `RuneShellState` without `BoundSlice` tickets or `admits()`.

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_data::markdown::{self, Block, Span as MdSpan};
use heiko_ui_plugin::points::{self, AtProject};
use heiko_ui_state::{
    launch::LaunchState,
    models::{Effort, Speed},
    plugins::registry,
    route::Route,
    view::Item,
};
use rune::Tx;
use serde::Deserialize;
use serde_json::{Value, json};

use super::super::{
    phone_layout,
    plugin_helpers::emit_plugin_act,
    ui_state::run::{
        COMPOSER_INPUT_KEY,
        DETAILS_SECTION,
        TRANSCRIPT_LIST_KEY,
        canonical_command_name,
        collect_plugin_commands,
        compute_draft_version,
        ended_bar_for,
        ime_or_menu_owns_enter,
        inspector_tab_ids,
        is_permitted_url,
        offered_efforts,
    },
};
use crate::{
    DesktopAction,
    RuneShellState,
    ShellAction,
    ShellRoute,
    composer::composer_mode,
    machines::ComposerPopover,
    plugins::{self, contributions_by},
    state::{SLASH_COMMANDS, SteeringDelivery},
};

const MAX_ISSUES_PER_BOOK: usize = 16;
const DEFAULT_MODEL_LABEL: &str = "gpt-6.2-sol";
const COMPOSER_EFFORTS: [Effort; 4] =
    [Effort::Low, Effort::Medium, Effort::High, Effort::Max];

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum RunAction {
    // new_run
    NewRunRetryLaunch {
        request: String,
    },
    NewRunEditLaunch {
        request: String,
    },
    NewRunDismissLaunch {
        request: String,
    },
    NewRunOpenRecentRun {
        run: String,
    },

    // run_header
    RunHeaderOpenReview,
    RunHeaderFork,
    RunHeaderCancel,
    RunHeaderDismissAlert,
    RunHeaderRetryFork,
    RunHeaderEditFork,
    RunHeaderDismissFork,

    // run_steer
    RunSteerCancelRun {
        run: String,
    },
    RunSteerRecover {
        run: String,
        steer_id: u64,
    },
    RunSteerDismiss {
        run: String,
        steer_id: u64,
    },
    RunSteerOpenParent {
        run: String,
    },
    RunSteerStartNewRun,

    // run_fork
    RunForkAt {
        turn: u32,
    },
    RunForkRetry {
        request: String,
    },
    RunForkEditDraft {
        request: String,
    },
    RunForkDismiss {
        request: String,
    },

    // transcript_page
    TranscriptSelect {
        item: String,
    },
    TranscriptFork {
        turn: u32,
    },
    TranscriptJumpToLatest,

    // transcript_text
    TranscriptOpenLink {
        url: String,
    },

    // transcript_tools
    TranscriptToggleTool {
        call_id: String,
    },

    // inspector
    InspectorToggle,
    InspectorSelect {
        section: String,
    },
    InspectorToggleEvents,

    // composer_submit
    ComposerSubmitSend {
        draft_key: String,
        draft_version: String,
    },
    ComposerSubmitSave {
        draft_key: String,
        draft_version: String,
    },
    ComposerSubmitRetrySave {
        draft_key: String,
        draft_version: String,
    },
    ComposerSubmitRestoreSavedDraft {
        draft_key: String,
    },
    ComposerSubmitDismissSave {
        draft_key: String,
    },

    // composer_context
    ComposerContextToggleIssuePicker,
    ComposerContextSelectIssue {
        id: Option<String>,
    },
    ComposerContextApplyHint,

    // composer_media
    ComposerMediaRemove {
        id: String,
    },
    ComposerMediaPreview {
        id: String,
    },

    // composer_model
    ComposerModelToggle {
        menu: String,
    },
    ComposerModelSelectModel {
        id: String,
        provider: String,
    },
    ComposerModelSelectEffort {
        effort: String,
    },
    ComposerModelSelectSpeed {
        speed: String,
    },
    ComposerModelClose,

    // composer_slash
    ComposerSlashToggle,
    ComposerSlashDismiss,
    ComposerSlashSelect {
        name: String,
    },
}

/// Attempts to parse and apply a Run/Transcript/Inspector/Composer dispatch
/// payload against live `RuneShellState`. Returns `true` if the payload
/// matched a Wave B7 action kind (whether applied or rejected by validation).
pub(super) fn try_apply(
    state: &mut RuneShellState,
    tx: Option<&mut Tx>,
    value: &Value,
) -> bool {
    let Ok(action) = serde_json::from_value::<RunAction>(value.clone()) else {
        return false;
    };
    match action {
        RunAction::NewRunRetryLaunch { request } => {
            apply_new_run_retry(state, &request);
        }
        RunAction::NewRunEditLaunch { request } => {
            apply_new_run_edit(state, &request);
        }
        RunAction::NewRunDismissLaunch { request } => {
            apply_new_run_dismiss(state, &request);
        }
        RunAction::NewRunOpenRecentRun { run } => {
            let can_open = state.with_workspace(|ws| {
                matches!(ws.route(), Route::NewRun)
                    && ws
                        .synced
                        .runs
                        .iter()
                        .any(|entry| entry.id.0.as_ref() == run)
            });
            if can_open {
                state.apply(ShellAction::Navigate(ShellRoute::Run(run)));
            }
        }

        RunAction::RunHeaderOpenReview => {
            let review_run = state.with_workspace(|ws| {
                let Route::Run(_) = ws.route() else {
                    return None;
                };
                let run = ws.selected_client_run().run()?;
                let pr = ws.synced.pull_requests.get(&run.id);
                crate::shell::luau_root::ui_state::review::offers_review(
                    run, pr,
                )
                .then(|| run.id.clone())
            });
            if let Some(run_id) = review_run {
                state.navigate_workspace(Route::PullRequest(run_id));
            }
        }
        RunAction::RunHeaderFork => {
            if active_run_id(state).is_some() {
                state.apply(ShellAction::ForkActiveRun);
            }
        }
        RunAction::RunHeaderCancel => {
            let live_run = state.with_workspace(|ws| {
                let Route::Run(_) = ws.route() else {
                    return None;
                };
                let run = ws.selected_client_run().run()?;
                run.status.is_live().then(|| run.id.clone())
            });
            if let Some(run_id) = live_run
                && !state.cancelling_runs.contains(run_id.0.as_ref())
            {
                state.stop_run(&run_id);
            }
        }
        RunAction::RunHeaderDismissAlert => {
            if let Some(run_id) = active_run_id(state)
                && state
                    .run_alert
                    .as_ref()
                    .is_some_and(|alert| *run_id.0 == *alert.run)
            {
                state.dismiss_run_alert();
            }
        }
        RunAction::RunHeaderRetryFork => {
            if let Some(run_id) = active_run_id(state)
                && state
                    .forks
                    .get(run_id.0.as_ref())
                    .is_some_and(|intent| intent.error.is_some())
            {
                state.retry_fork(run_id.0.as_ref());
            }
        }
        RunAction::RunHeaderEditFork => {
            if let Some(run_id) = active_run_id(state)
                && state.forks.get(run_id.0.as_ref()).is_some_and(|intent| {
                    intent.error.is_some()
                        && (!intent.prompt.is_empty()
                            || !intent.images.is_empty())
                })
            {
                state.edit_fork(run_id.0.as_ref());
            }
        }
        RunAction::RunHeaderDismissFork => {
            if let Some(run_id) = active_run_id(state)
                && state
                    .forks
                    .get(run_id.0.as_ref())
                    .is_some_and(|intent| intent.error.is_some())
            {
                state.dismiss_fork(run_id.0.as_ref());
            }
        }

        RunAction::RunSteerCancelRun { run } => {
            if let Some(run_id) = active_run_id(state)
                && run_id.0.as_ref() == run.as_str()
                && state.remote_connection() != Some(false)
                && state.can_cancel_active_run()
                && !state.is_cancelling_active_run()
            {
                state.stop_run(&run_id);
            }
        }
        RunAction::RunSteerRecover { run, steer_id } => {
            apply_steer_recovery(state, &run, steer_id, true);
        }
        RunAction::RunSteerDismiss { run, steer_id } => {
            apply_steer_recovery(state, &run, steer_id, false);
        }
        RunAction::RunSteerOpenParent { run } => {
            let expected_parent = state.with_workspace(|ws| {
                let Route::Run(active_id) = ws.route() else {
                    return None;
                };
                ws.synced
                    .runs
                    .iter()
                    .find(|item| item.id == *active_id)
                    .and_then(|item| {
                        item.ending.as_ref().and_then(|ending| {
                            ended_bar_for(ending, item.origin.parent()).1
                        })
                    })
            });
            if expected_parent.as_deref() == Some(run.as_str()) {
                state.navigate_workspace(Route::Run(RunId(run.into())));
            }
        }
        RunAction::RunSteerStartNewRun => {
            let is_ended = state.with_workspace(|ws| {
                let Route::Run(active_id) = ws.route() else {
                    return false;
                };
                ws.synced
                    .runs
                    .iter()
                    .find(|item| item.id == *active_id)
                    .is_some_and(|item| item.ending.is_some())
            });
            if is_ended {
                state.navigate_workspace(Route::NewRun);
            }
        }

        RunAction::RunForkAt { turn } | RunAction::TranscriptFork { turn } => {
            apply_fork_at(state, turn);
        }
        RunAction::RunForkRetry { request } => {
            if let Some(run_id) = active_run_id(state)
                && has_failed_fork_request(state, &run_id, &request)
            {
                state.retry_fork(run_id.0.as_ref());
            }
        }
        RunAction::RunForkEditDraft { request } => {
            if let Some(run_id) = active_run_id(state)
                && state.forks.get(run_id.0.as_ref()).is_some_and(|intent| {
                    intent.request == request
                        && intent.error.is_some()
                        && (!intent.prompt.is_empty()
                            || !intent.images.is_empty())
                })
            {
                state.edit_fork(run_id.0.as_ref());
            }
        }
        RunAction::RunForkDismiss { request } => {
            if let Some(run_id) = active_run_id(state)
                && has_failed_fork_request(state, &run_id, &request)
            {
                state.dismiss_fork(run_id.0.as_ref());
            }
        }

        RunAction::TranscriptSelect { item } => {
            if !item.starts_with("pending:")
                && let Some(run_id) = active_run_id(state)
            {
                state.transcript_selected = Some((run_id, item));
            }
        }
        RunAction::TranscriptJumpToLatest => {
            let count = state.with_workspace(|ws| {
                let Route::Run(_) = ws.route() else {
                    return None;
                };
                ws.selected_client_run().run().map(|run| run.items.len())
            });
            if let Some(count) = count {
                state.transcript_follow_tail = true;
                state.transcript_jump_to_latest = true;
                if let Some(tx) = tx {
                    let tail_y = count as f32 * 56.0;
                    tx.scroll_to_instant(
                        format!("client-list-{TRANSCRIPT_LIST_KEY}"),
                        0.0,
                        tail_y,
                    );
                }
            }
        }

        RunAction::TranscriptOpenLink { url } => {
            apply_open_link(state, &url);
        }

        RunAction::TranscriptToggleTool { call_id } => {
            let valid = state.with_workspace(|ws| {
                let Route::Run(_) = ws.route() else {
                    return None;
                };
                let run = ws.selected_client_run().run()?;
                run.items
                    .iter()
                    .any(|item| {
                        matches!(item, Item::Tool(card) if card.call_id == call_id)
                    })
                    .then(|| run.id.clone())
            });
            if let Some(run_id) = valid {
                state.toggle_card(run_id.0.as_ref(), &call_id);
            }
        }

        RunAction::InspectorToggle => {
            if active_run_id(state).is_some() {
                state.apply(ShellAction::ToggleInspector);
            }
        }
        RunAction::InspectorSelect { section } => {
            apply_inspector_select(state, section);
        }
        RunAction::InspectorToggleEvents => {
            if active_run_id(state).is_some() {
                state.apply(ShellAction::ToggleInspectorEvents);
            }
        }

        RunAction::ComposerSubmitSend {
            draft_key,
            draft_version,
        } => {
            apply_composer_submit(state, &draft_key, &draft_version, true);
        }
        RunAction::ComposerSubmitSave {
            draft_key,
            draft_version,
        }
        | RunAction::ComposerSubmitRetrySave {
            draft_key,
            draft_version,
        } => {
            apply_composer_submit(state, &draft_key, &draft_version, false);
        }
        RunAction::ComposerSubmitRestoreSavedDraft { draft_key } => {
            apply_composer_save_dismiss(state, &draft_key, true);
        }
        RunAction::ComposerSubmitDismissSave { draft_key } => {
            apply_composer_save_dismiss(state, &draft_key, false);
        }

        RunAction::ComposerContextToggleIssuePicker => {
            if is_new_run_composer(state) {
                state.apply(ShellAction::ToggleComposerPopover(
                    ComposerPopover::Issue,
                ));
            }
        }
        RunAction::ComposerContextSelectIssue { id } => {
            apply_select_issue(state, id);
        }
        RunAction::ComposerContextApplyHint => {
            apply_composer_hint(state);
        }

        RunAction::ComposerMediaRemove { id } => {
            if let Some(draft_key) =
                state.with_workspace(|ws| ws.composer_draft_key())
            {
                state.draft_media.remove(&draft_key, &id);
            }
        }
        RunAction::ComposerMediaPreview { id } => {
            if let Some(draft_key) =
                state.with_workspace(|ws| ws.composer_draft_key())
            {
                state.draft_media.toggle_preview(&draft_key, &id);
            }
        }

        RunAction::ComposerModelToggle { menu } => {
            apply_model_toggle(state, &menu);
        }
        RunAction::ComposerModelSelectModel { id, provider } => {
            let offered = state.with_workspace(|ws| {
                let models = &ws.synced.catalog.models;
                models.options.iter().any(|option| {
                    let label = models.provider_label_for(&option.id);
                    let resolved = if label.is_empty() {
                        option.provider.as_str()
                    } else {
                        label
                    };
                    option.id == id && resolved == provider
                })
            });
            if offered {
                state.request_default_model(&id, None);
                restore_composer_focus(state, tx);
            }
        }
        RunAction::ComposerModelSelectEffort { effort } => {
            apply_select_effort(state, &effort, tx);
        }
        RunAction::ComposerModelSelectSpeed { speed } => {
            apply_select_speed(state, &speed, tx);
        }
        RunAction::ComposerModelClose => {
            state.composer_popover.close();
            restore_composer_focus(state, tx);
        }

        RunAction::ComposerSlashToggle => {
            apply_slash_toggle(state);
        }
        RunAction::ComposerSlashDismiss => {
            apply_slash_dismiss(state);
        }
        RunAction::ComposerSlashSelect { name } => {
            apply_slash_select(state, &name);
        }
    }
    true
}

fn active_run_id(state: &RuneShellState) -> Option<RunId> {
    state.with_workspace(|ws| {
        let Route::Run(_) = ws.route() else {
            return None;
        };
        ws.selected_client_run().run().map(|run| run.id.clone())
    })
}

fn has_failed_fork_request(
    state: &RuneShellState,
    run_id: &RunId,
    request: &str,
) -> bool {
    state.forks.get(run_id.0.as_ref()).is_some_and(|intent| {
        intent.request == request && intent.error.is_some()
    })
}

fn apply_new_run_retry(state: &mut RuneShellState, request: &str) {
    let req = request.to_owned();
    state.update_workspace(|ws| {
        if !matches!(ws.route(), Route::NewRun) {
            return ((), Vec::new());
        }
        let Some(project) = ws.active_project_id() else {
            return ((), Vec::new());
        };
        let owned = ws
            .launches
            .get(&req)
            .is_some_and(|launch| launch.project == project);
        if !owned {
            return ((), Vec::new());
        }
        ((), ws.retry_launch(&req))
    });
}

fn apply_new_run_edit(state: &mut RuneShellState, request: &str) {
    let eligible = state.with_workspace(|ws| {
        if !matches!(ws.route(), Route::NewRun) {
            return false;
        }
        let Some(project) = ws.active_project_id() else {
            return false;
        };
        ws.launches.get(request).is_some_and(|launch| {
            launch.project == project
                && matches!(launch.state, LaunchState::Failed(_))
        })
    });
    if eligible {
        state.edit_launch(request);
    }
}

fn apply_new_run_dismiss(state: &mut RuneShellState, request: &str) {
    let req = request.to_owned();
    state.update_workspace(|ws| {
        if !matches!(ws.route(), Route::NewRun) {
            return ((), Vec::new());
        }
        let Some(project) = ws.active_project_id() else {
            return ((), Vec::new());
        };
        if ws
            .launches
            .get(&req)
            .is_some_and(|launch| launch.project == project)
        {
            ws.dismiss_launch(&req);
        }
        ((), Vec::new())
    });
}

fn apply_steer_recovery(
    state: &mut RuneShellState,
    run: &str,
    steer_id: u64,
    recover: bool,
) {
    let Some(active) = active_run_id(state) else {
        return;
    };
    if active.0.as_ref() != run {
        return;
    }
    let recoverable = state.pending_steers_for(run).iter().any(|entry| {
        entry.id == steer_id
            && matches!(
                entry.delivery,
                SteeringDelivery::Cancelled | SteeringDelivery::Failed
            )
    });
    if !recoverable {
        return;
    }
    if recover {
        state.recover_pending_steer(run, steer_id);
    } else {
        state.dismiss_pending_steer(run, steer_id);
    }
}

fn apply_fork_at(state: &mut RuneShellState, turn: u32) {
    let allowed = state.with_workspace(|ws| {
        let Route::Run(_) = ws.route() else {
            return false;
        };
        let Some(run) = ws.selected_client_run().run() else {
            return false;
        };
        let has_turn = run.items.iter().any(
            |item| matches!(item, Item::TurnEnd { turn: t } if *t == turn),
        );
        has_turn
            && state.fork_action_status(run.id.0.as_ref()).is_none()
            && !state.forks.contains_key(run.id.0.as_ref())
    });
    if allowed {
        state.apply(ShellAction::ForkActiveRunAt(turn));
    }
}

fn apply_open_link(state: &mut RuneShellState, url: &str) {
    if !is_permitted_url(url) {
        return;
    }
    let trimmed = url.trim();
    let has_link = state.with_workspace(|ws| {
        let Route::Run(_) = ws.route() else {
            return false;
        };
        let Some(run) = ws.selected_client_run().run() else {
            return false;
        };
        run.items.iter().any(|item| {
            let body = match item {
                Item::Text(b) | Item::Heiko(b) => b.as_str(),
                Item::Plugin(note) => note.text.as_str(),
                _ => return false,
            };
            blocks_contain_url(&markdown::blocks(body), trimmed)
        })
    });
    if has_link {
        state.push_desktop_action(DesktopAction::OpenUrl(trimmed.to_owned()));
    }
}

fn inline_contains_url(inline: &[MdSpan], target: &str) -> bool {
    inline
        .iter()
        .any(|part| part.link.as_deref().map(str::trim) == Some(target))
}

fn blocks_contain_url(blocks: &[Block], target: &str) -> bool {
    blocks.iter().any(|block| match block {
        Block::Paragraph(inline) | Block::Heading(_, inline) => {
            inline_contains_url(inline, target)
        }
        Block::List { items, .. } => {
            items.iter().any(|item| blocks_contain_url(item, target))
        }
        Block::Quote(quoted) => blocks_contain_url(quoted, target),
        Block::Table { head, rows, .. } => {
            head.iter().any(|cell| inline_contains_url(cell, target))
                || rows.iter().any(|row| {
                    row.iter().any(|cell| inline_contains_url(cell, target))
                })
        }
        Block::Code { .. } | Block::Rule => false,
    })
}

fn apply_inspector_select(state: &mut RuneShellState, section: String) {
    let run = state.with_workspace(|ws| {
        let Route::Run(_) = ws.route() else {
            return None;
        };
        ws.selected_client_run().run().cloned()
    });
    let Some(live_run) = run else {
        return;
    };
    if section == DETAILS_SECTION {
        state.inspector_selected = None;
        return;
    }
    let tabs = inspector_tab_ids(state, &live_run);
    if tabs.iter().any(|(id, _, _, _)| id == &section) {
        state.inspector_selected = Some((live_run.id, section));
    }
}

fn apply_composer_submit(
    state: &mut RuneShellState,
    draft_key: &str,
    draft_version: &str,
    is_send: bool,
) {
    if state.remote_connection() == Some(false) || ime_or_menu_owns_enter(state)
    {
        return;
    }
    let live = state.with_workspace(|ws| {
        let live_key = ws.composer_draft_key()?;
        let mode = composer_mode(ws, ws.selected_client_run().run())?;
        let target_run = ws.composer_target_run();
        let target_available = match target_run.as_ref() {
            Some(id) => ws
                .synced
                .runs
                .iter()
                .any(|run| &run.id == id && run.ending.is_none()),
            None => {
                matches!(ws.route(), Route::NewRun)
                    && ws.active_project_id().is_some()
            }
        };
        let selected_issue = if mode == heiko_ui_client::composer::Mode::NewRun
        {
            ws.new_run_issue().map(str::to_owned)
        } else {
            None
        };
        Some((live_key, mode, target_available, selected_issue))
    });
    let Some((live_key, mode, target_available, selected_issue)) = live else {
        return;
    };
    if live_key != draft_key {
        return;
    }
    let text = state.composer.text.clone();
    let images = state.active_composer_images();
    let model_choice = state.active_model_choice();
    let live_version = compute_draft_version(
        &live_key,
        &text,
        &images,
        selected_issue.as_deref(),
        &model_choice,
    );
    if live_version != draft_version {
        return;
    }
    if is_send {
        let has_content = !text.trim().is_empty() || !images.is_empty();
        if target_available && has_content {
            state.apply(ShellAction::SubmitPrompt);
        }
    } else if mode == heiko_ui_client::composer::Mode::NewRun
        && !text.trim().is_empty()
    {
        state.apply(ShellAction::SaveForLater);
    }
}

fn apply_composer_save_dismiss(
    state: &mut RuneShellState,
    draft_key: &str,
    restore: bool,
) {
    let live_key = state.with_workspace(|ws| ws.composer_draft_key());
    if live_key.as_deref() != Some(draft_key) {
        return;
    }
    let has_failed = state
        .composer_save()
        .is_some_and(|save| save.error.is_some());
    if !has_failed {
        return;
    }
    state.dismiss_composer_save(restore);
}

fn is_new_run_composer(state: &RuneShellState) -> bool {
    state.with_workspace(|ws| {
        composer_mode(ws, ws.selected_client_run().run())
            == Some(heiko_ui_client::composer::Mode::NewRun)
    })
}

fn apply_select_issue(state: &mut RuneShellState, id: Option<String>) {
    if !is_new_run_composer(state) {
        return;
    }
    if let Some(target_id) = id.as_deref() {
        let project = state.with_workspace(|ws| ws.active_project_id());
        let Some(project_id) = project else {
            return;
        };
        let at_project = AtProject {
            project: project_id,
        };
        let valid = contributions_by(state, points::ISSUES, &at_project)
            .into_iter()
            .any(|(_, book)| {
                book.issues
                    .iter()
                    .take(MAX_ISSUES_PER_BOOK)
                    .any(|issue| issue.id == target_id)
            });
        if !valid {
            return;
        }
    }
    state.apply(ShellAction::SelectIssue(id));
}

fn apply_composer_hint(state: &mut RuneShellState) {
    if !is_new_run_composer(state) || !state.composer_text().trim().is_empty() {
        return;
    }
    let Some(project_id) = state.with_workspace(|ws| ws.active_project_id())
    else {
        return;
    };
    let at_project = AtProject {
        project: project_id,
    };
    if let Some((_, contributed)) =
        contributions_by(state, points::COMPOSER_HINT, &at_project)
            .into_iter()
            .next()
        && !contributed.prompt.trim().is_empty()
    {
        state.set_composer_text(contributed.prompt);
    }
}

fn apply_model_toggle(state: &mut RuneShellState, menu: &str) {
    let popover = match menu {
        "model" => ComposerPopover::Model,
        "effort" => ComposerPopover::Effort,
        "speed" => {
            if state.composer_speeds().count() <= 1 {
                return;
            }
            ComposerPopover::Speed
        }
        _ => return,
    };
    state.apply(ShellAction::ToggleComposerPopover(popover));
}

fn apply_select_effort(
    state: &mut RuneShellState,
    effort: &str,
    tx: Option<&mut Tx>,
) {
    let Some(parsed) = Effort::parse(effort) else {
        return;
    };
    if !COMPOSER_EFFORTS.contains(&parsed) {
        return;
    }
    let model_label = state.with_workspace(|ws| {
        let catalog = &ws.synced.catalog;
        let active_model = catalog
            .models
            .default_for(crate::state::default_agent(catalog))
            .model;
        catalog
            .models
            .options
            .iter()
            .find(|option| option.id == active_model)
            .or_else(|| catalog.models.options.first())
            .map(|option| option.id.clone())
            .unwrap_or_else(|| DEFAULT_MODEL_LABEL.to_owned())
    });
    if !offered_efforts(state, &model_label).contains(&parsed) {
        return;
    }
    state.apply(ShellAction::SetEffort(parsed));
    restore_composer_focus(state, tx);
}

fn apply_select_speed(
    state: &mut RuneShellState,
    speed: &str,
    tx: Option<&mut Tx>,
) {
    if state.composer_speeds().count() <= 1 {
        return;
    }
    let parsed = match speed {
        "standard" => Speed::Standard,
        "fast" => Speed::Fast,
        "ultrafast" => Speed::Ultrafast,
        _ => return,
    };
    if !state.composer_speeds().any(|offered| offered == parsed) {
        return;
    }
    state.apply(ShellAction::SetSpeed(parsed));
    restore_composer_focus(state, tx);
}

fn restore_composer_focus(state: &mut RuneShellState, tx: Option<&mut Tx>) {
    state.focus_plugin_composer = true;
    if let Some(tx) = tx {
        tx.focus_when_shown(COMPOSER_INPUT_KEY, false);
    }
}

fn apply_slash_toggle(state: &mut RuneShellState) {
    if state.composer_popover == ComposerPopover::Slash {
        state.slash_dismissed = Some((
            state.composer_draft_key.clone(),
            state.composer.text.clone(),
        ));
        state.slash_active_index = None;
    } else {
        state.slash_dismissed = None;
        state.slash_active_index = Some(0);
    }
    state.apply(ShellAction::ToggleComposerPopover(ComposerPopover::Slash));
}

fn apply_slash_dismiss(state: &mut RuneShellState) {
    let _ = state.dismiss_slash_suggestions();
    state.slash_dismissed = Some((
        state.composer_draft_key.clone(),
        state.composer.text.clone(),
    ));
    state.slash_active_index = None;
}

fn apply_slash_select(state: &mut RuneShellState, name: &str) {
    if state.composer.is_composing() {
        return;
    }
    if SLASH_COMMANDS.iter().any(|cmd| cmd.name == name) {
        state.slash_dismissed = None;
        state.slash_active_index = None;
        state.apply(ShellAction::ApplySlashCommand(name.to_owned()));
        return;
    }
    let compact = phone_layout(state);
    let resolved = state.with_workspace(|ws| {
        let project = ws.active_project_id().map(|id| id.as_str().to_owned());
        let found =
            collect_plugin_commands(state, ws, project.as_deref(), compact)
                .into_iter()
                .find(|(_, info)| canonical_command_name(&info.name) == name);
        found.map(|(plugin, info)| (project, plugin, info.name, info.popover))
    });
    let Some((project, plugin, raw_name, has_popover)) = resolved else {
        return;
    };
    if has_popover {
        let _ = state.dismiss_slash_suggestions();
        state.slash_dismissed = None;
        state.slash_active_index = None;
        state.set_composer_text(format!("{name} "));
        return;
    }
    if state.remote_connection().is_some() {
        let _ = state.dismiss_slash_suggestions();
        state.slash_dismissed = None;
        state.slash_active_index = None;
        state.clear_composer_draft_in_workspace();
        emit_plugin_act(
            state,
            plugin,
            json!({
                "command": raw_name,
                "args": "",
                "project": project,
            }),
        );
        return;
    }
    let Some(registered) = registry().get(&plugin) else {
        return;
    };
    let run_view = state.with_workspace(|ws| {
        let run_id = ws.composer_target_run()?;
        ws.synced.runs.iter().find(|run| run.id == run_id).cloned()
    });
    let empty_params = BTreeMap::new();
    let (handled, requests) = plugins::with_plugin(
        state,
        registered.as_ref(),
        run_view.as_ref(),
        &empty_params,
        |p, env| p.run_command(&raw_name, "", project.as_deref(), env),
    );
    if !handled {
        return;
    }
    let _ = state.dismiss_slash_suggestions();
    state.slash_dismissed = None;
    state.slash_active_index = None;
    state.clear_composer_draft_in_workspace();
    for (who, req) in requests {
        plugins::apply_plugin_request(state, who, req);
    }
}
