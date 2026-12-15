//! Direct dispatch handlers for Cards, Tools & Outputs screens:
//! `tool_output`, `tool_artifacts`, `vcs_cards`, `vcs_landed`,
//! `codemode_card`, `outputs_read`, and `outputs_destination`.

use heiko_agent::tool::RunId;
use heiko_ui_client::operation::OperationId;
use heiko_ui_plugin::tree::open_key;
use heiko_ui_state::{
    route::Route,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use rune::Tx;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    RuneShellState,
    shell::luau_root::{
        plugin_helpers::{
            emit_plugin_act,
            emit_plugin_act_with_request,
            local_ui_bool,
            local_ui_remove,
            local_ui_set_raw,
        },
        ui_state::cards::{
            codemode_card::{
                CodemodeCard,
                UI_NAMESPACE as CODEMODE_NS,
                calls_key,
                code_key,
                nested_key,
                printed_key,
            },
            outputs_destination::{
                Connection,
                OutputsDestination,
                PendingSaveConfirm,
                SaveRowStatus,
                SaveTarget,
                read_tracker,
                write_tracker,
            },
            outputs_read::{
                OutputsRead,
                OutputsReadState,
                PLUGIN as OUTPUTS_PLUGIN,
                Phase as OutputsReadPhase,
            },
            read_outputs_read_state,
            tool_artifacts::{
                ArtifactKind,
                OWNER as ARTIFACTS_OWNER,
                PreviewEncoding,
                SELECTED_PREFIX as ARTIFACTS_SEL_PREFIX,
                ToolArtifacts,
                UI_NAMESPACE as ARTIFACTS_NS,
            },
            tool_output::{
                PAGE_PREFIX as TOOL_OUTPUT_PAGE_PREFIX,
                ToolOutput,
                UI_NAMESPACE as TOOL_OUTPUT_NS,
            },
            vcs_cards::{
                OWNER as VCS_CARDS_OWNER,
                VcsCardKind,
                VcsCards,
                file_id,
            },
            vcs_landed::{
                LandingState,
                OWNER as VCS_LANDED_OWNER,
                UI_NAMESPACE as VCS_LANDED_NS,
                VcsLanded,
                landed_diff_fetch_key,
                landing_selection_key,
            },
            write_outputs_read_state,
        },
    },
};

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum CardsDispatchEvent {
    ToolOutputToggleExpand {
        call_id: String,
    },
    ToolOutputSetPage {
        call_id: String,
        page: usize,
    },
    ToolArtifactsSelect {
        artifact_id: String,
    },
    ToolArtifactsPreview {
        artifact_id: String,
        offset: u64,
        encoding: PreviewEncoding,
    },
    ToolArtifactsOpenResource {
        resource_id: String,
    },
    VcsCardsToggleFile {
        call_id: String,
        file_id: String,
    },
    VcsCardsPickChange {
        call_id: String,
        change_id: String,
    },
    VcsLandedSelect {
        repo_id: String,
        landing_id: String,
    },
    VcsLandedToggleFile {
        repo_id: String,
        landing_id: String,
        path: String,
    },
    CodemodeToggleCalls {
        call_id: String,
    },
    CodemodeToggleScript {
        call_id: String,
    },
    CodemodeTogglePrinted {
        call_id: String,
    },
    CodemodeToggleNested {
        call_id: String,
        inner_id: String,
    },
    OutputsReadSelect {
        key: String,
        revision: String,
    },
    OutputsReadOpenRun {
        key: String,
        run: String,
        revision: String,
    },
    OutputsReadNextPage {
        revision: String,
    },
    OutputsReadPrevPage {
        revision: String,
    },
    OutputsDestinationRequestSave {
        key: String,
        run: String,
        path: String,
        version: u32,
        host_id: String,
        revision: String,
    },
    OutputsDestinationRetrySave {
        key: String,
        run: String,
        path: String,
        version: u32,
        host_id: String,
        revision: String,
    },
    OutputsDestinationConfirmSave {
        operation_id: String,
        host_id: String,
        key: String,
        version: u32,
        revision: String,
    },
    OutputsDestinationCancelConfirm {
        key: String,
        version: u32,
        revision: String,
    },
}

fn capture_ws<T>(
    state: &RuneShellState,
    f: impl FnOnce(&RuneShellState, &HeadlessWorkspace) -> Option<T>,
) -> Option<T> {
    state.with_workspace(|ws| f(state, ws))
}

fn set_vcs_ui(state: &mut RuneShellState, key: String, next: Option<Value>) {
    let now = heiko_ui_state::class_a::now_nanos();
    state.update_workspace(|ws| {
        ((), vec![ws.set_plugin_ui(VCS_CARDS_OWNER, key, next, now)])
    });
}

fn toggle_codemode(state: &mut RuneShellState, run_id: &str, key: &str) {
    let scoped = format!("{run_id}\u{1f}{key}");
    let next = !local_ui_bool(state, CODEMODE_NS, &scoped);
    local_ui_set_raw(state, CODEMODE_NS, scoped, Value::Bool(next));
}

fn capture_outputs_read(
    state: &RuneShellState,
    revision: &str,
) -> Option<OutputsRead> {
    let read_state = read_outputs_read_state(state);
    let live = capture_ws(state, |st, ws| {
        OutputsRead::capture(st, ws, Some(&read_state))
    })?;
    let ready = matches!(
        live.view.phase,
        OutputsReadPhase::Ready | OutputsReadPhase::Cached
    );
    (ready && !live.view.project.is_empty() && live.view.revision == revision)
        .then_some(live)
}

fn save_outputs_read(
    state: &mut RuneShellState,
    live: OutputsRead,
    selected_key: Option<String>,
    page: u32,
) {
    write_outputs_read_state(
        state,
        &OutputsReadState {
            project: Some(live.view.project),
            selected_key,
            page,
            sort: live.view.sort,
        },
    );
}

fn toggle_vcs_landed_file(
    state: &mut RuneShellState,
    repo_id: &str,
    landing_id: &str,
    path: &str,
) {
    if repo_id.is_empty() || landing_id.is_empty() || path.is_empty() {
        return;
    }
    let Some(live) = capture_ws(state, VcsLanded::capture) else {
        return;
    };
    let Some(summary) = live.view.landings.iter().find(|e| {
        e.repo_id == repo_id
            && e.landing_id == landing_id
            && e.state == LandingState::Ready
    }) else {
        return;
    };
    let Some(file) = summary.files.iter().find(|f| f.path == path) else {
        return;
    };
    let next_expanded = !file.expanded;
    if next_expanded {
        local_ui_set_raw(
            state,
            VCS_LANDED_NS,
            file.file_key.clone(),
            Value::Bool(true),
        );
    } else {
        local_ui_remove(state, VCS_LANDED_NS, &file.file_key);
    }
    if next_expanded
        && !file.binary
        && !live.is_diff_loaded(
            &summary.repo_id,
            &summary.landing_id,
            &file.path,
        )
    {
        let fetch_key = landed_diff_fetch_key(
            &summary.repo_id,
            &summary.landing_id,
            &summary.landing_revision,
            &file.path,
        );
        let should_fetch =
            state.fetched_trees.lock().ok().is_some_and(|mut cache| {
                use std::collections::hash_map::Entry;
                match cache
                    .entry((VCS_LANDED_OWNER.to_owned(), fetch_key.clone()))
                {
                    Entry::Vacant(slot) => {
                        slot.insert(None);
                        true
                    }
                    Entry::Occupied(_) => false,
                }
            });
        if should_fetch {
            state
                .pending_workspace_events
                .push(WorkspaceEvent::PluginFetch {
                    plugin: VCS_LANDED_OWNER.to_owned(),
                    key: fetch_key,
                    action: json!({
                        "act": "landed_diff",
                        "repo_id": summary.repo_id,
                        "landing_id": summary.landing_id,
                        "landing_revision": summary.landing_revision,
                        "path": file.path,
                    }),
                });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn stage_outputs_save(
    state: &mut RuneShellState,
    key: String,
    run: String,
    path: String,
    version: u32,
    host_id: String,
    revision: String,
    retry: bool,
) {
    let Some(live) = OutputsDestination::capture(state) else {
        return;
    };
    let allowed = !live.view.project.is_empty()
        && !live.view.revision.is_empty()
        && live.view.revision == revision
        && live.view.connection == Connection::Connected
        && !live.view.host_id.is_empty()
        && live.view.host_id == host_id
        && live.view.pending_confirm.is_none()
        && live.view.rows.iter().any(|r| {
            r.key == key
                && r.can_save
                && r.run == run
                && r.path == path
                && r.version == version
                && if retry {
                    matches!(
                        r.status,
                        SaveRowStatus::Failed { .. }
                            | SaveRowStatus::NeedsReview { .. }
                    )
                } else {
                    matches!(
                        r.status,
                        SaveRowStatus::Idle | SaveRowStatus::Saved { .. }
                    )
                }
        });
    if allowed {
        let mut tracker = read_tracker(state);
        tracker.pending_confirm = Some(SaveTarget {
            project: live.view.project,
            confirm: PendingSaveConfirm {
                operation_id: OperationId::new().to_string(),
                host_id,
                host_label: live.view.host_label,
                row_key: key,
                run,
                path,
                version,
                destination_label: live.view.destination_label,
            },
        });
        write_tracker(state, &tracker);
    }
}

fn confirm_outputs_save(
    state: &mut RuneShellState,
    operation_id: &str,
    host_id: &str,
    key: &str,
    version: u32,
    revision: &str,
) {
    let Some(live) = OutputsDestination::capture(state) else {
        return;
    };
    if live.view.project.is_empty()
        || live.view.revision.is_empty()
        || live.view.revision != revision
    {
        return;
    }
    let Some(pending) = live.view.pending_confirm.as_ref() else {
        return;
    };
    let live_matches = live.view.connection == Connection::Connected
        && live.view.host_id == host_id
        && pending.operation_id == operation_id
        && pending.host_id == host_id
        && pending.row_key == key
        && pending.version == version
        && live.view.rows.iter().any(|r| {
            r.key == pending.row_key
                && r.run == pending.run
                && r.path == pending.path
                && r.version == pending.version
                && r.can_save
                && !matches!(r.status, SaveRowStatus::Saving { .. })
        });

    let mut tracker = read_tracker(state);
    tracker.pending_confirm = None;
    if !live_matches {
        write_tracker(state, &tracker);
        return;
    }
    let target = SaveTarget {
        project: live.view.project,
        confirm: pending.clone(),
    };
    let c = &target.confirm;
    let already_in_flight = tracker.in_flight.values().any(|e| {
        e.matches_row(&target.project, &c.host_id, &c.row_key, c.version)
    });
    if already_in_flight || tracker.in_flight.contains_key(&c.operation_id) {
        write_tracker(state, &tracker);
        return;
    }
    let op_id = c.operation_id.clone();
    let payload = json!({
        "action": "save",
        "args": {
            "run": c.run,
            "path": c.path,
            "version": c.version,
            "host_id": c.host_id,
            "host": c.host_label,
            "operation_id": c.operation_id,
            "destination": c.destination_label,
        }
    });
    tracker.in_flight.insert(op_id.clone(), target);
    write_tracker(state, &tracker);
    emit_plugin_act_with_request(state, OUTPUTS_PLUGIN, payload, Some(op_id));
}

/// Attempts to handle a direct Luau dispatch payload for Cards, Tools & Outputs.
///
/// Returns `true` when the event matched a Cards/Tools/Outputs `kind` (even if
/// rejected by live-state validation), or `false` to let other domains try.
pub(super) fn try_apply(
    state: &mut RuneShellState,
    _tx: Option<&mut Tx>,
    value: &Value,
) -> bool {
    let Ok(event) = serde_json::from_value::<CardsDispatchEvent>(value.clone())
    else {
        return false;
    };

    match event {
        CardsDispatchEvent::ToolOutputToggleExpand { call_id } => {
            if !call_id.is_empty()
                && let Some(live) = ToolOutput::capture(state)
                && live
                    .view
                    .cards
                    .iter()
                    .any(|c| c.call_id == call_id && c.has_body())
            {
                state.toggle_card(live.run_id.0.as_ref(), &call_id);
            }
        }
        CardsDispatchEvent::ToolOutputSetPage { call_id, page } => {
            if !call_id.is_empty()
                && let Some(live) = ToolOutput::capture(state)
                && live.view.cards.iter().any(|c| {
                    c.call_id == call_id
                        && c.expanded
                        && c.page_count() > 1
                        && page < c.page_count()
                })
            {
                local_ui_set_raw(
                    state,
                    TOOL_OUTPUT_NS,
                    format!(
                        "{TOOL_OUTPUT_PAGE_PREFIX}{}\u{1f}{call_id}",
                        live.run_id.0
                    ),
                    Value::from(page as u64),
                );
            }
        }
        CardsDispatchEvent::ToolArtifactsSelect { artifact_id } => {
            if !artifact_id.is_empty()
                && let Some(live) = capture_ws(state, ToolArtifacts::capture)
                && live
                    .view
                    .artifacts
                    .iter()
                    .any(|r| r.artifact_id == artifact_id)
            {
                local_ui_set_raw(
                    state,
                    ARTIFACTS_NS,
                    format!("{ARTIFACTS_SEL_PREFIX}{}", live.run_id.0),
                    Value::String(artifact_id),
                );
            }
        }
        CardsDispatchEvent::ToolArtifactsPreview {
            artifact_id,
            offset,
            encoding,
        } => {
            if !artifact_id.is_empty()
                && let Some(live) = capture_ws(state, ToolArtifacts::capture)
                && live.view.artifacts.iter().any(|r| {
                    r.artifact_id == artifact_id
                        && r.kind != ArtifactKind::Unavailable
                        && (offset == 0
                            || r.next_offset == Some(offset)
                            || offset < r.size_bytes)
                })
            {
                emit_plugin_act(
                    state,
                    ARTIFACTS_OWNER,
                    json!({
                        "action": "read",
                        "run": live.run_id,
                        "id": artifact_id,
                        "offset": offset,
                        "encoding": encoding.as_str(),
                    }),
                );
            }
        }
        CardsDispatchEvent::ToolArtifactsOpenResource { resource_id } => {
            if !resource_id.is_empty()
                && let Some(live) = capture_ws(state, ToolArtifacts::capture)
            {
                if let Some(edit) = live.view.edits.iter().find(|e| {
                    e.can_open
                        && e.owner == ARTIFACTS_OWNER
                        && e.resource_id == resource_id
                }) {
                    emit_plugin_act(
                        state,
                        ARTIFACTS_OWNER,
                        json!({
                            "action": "open_resource",
                            "run": live.run_id,
                            "resource_id": edit.resource_id,
                            "call_id": edit.call_id,
                            "root": edit.root_label,
                            "path": edit.display_path,
                        }),
                    );
                } else if let Some(row) = live.view.artifacts.iter().find(|r| {
                    r.can_open
                        && r.kind != ArtifactKind::Unavailable
                        && r.artifact_id == resource_id
                }) {
                    emit_plugin_act(
                        state,
                        ARTIFACTS_OWNER,
                        json!({
                            "action": "open_resource",
                            "run": live.run_id,
                            "resource_id": row.artifact_id,
                            "artifact_id": row.artifact_id,
                        }),
                    );
                }
            }
        }
        CardsDispatchEvent::VcsCardsToggleFile {
            call_id,
            file_id: fid,
        } => {
            if !call_id.is_empty()
                && !fid.is_empty()
                && let Some(live) = VcsCards::capture(state)
                && let Some(card) = live.view.cards.iter().find(|c| {
                    c.call_id == call_id
                        && matches!(
                            c.kind,
                            VcsCardKind::Diff | VcsCardKind::Status
                        )
                })
                && let Some(row) = card.files.iter().find(|f| {
                    f.file_id == fid
                        && f.file_id
                            == file_id(&live.view.run, &call_id, &f.path)
                })
            {
                set_vcs_ui(
                    state,
                    open_key(&row.file_id),
                    (!row.expanded).then_some(Value::Bool(true)),
                );
            }
        }
        CardsDispatchEvent::VcsCardsPickChange { call_id, change_id } => {
            if !call_id.is_empty()
                && !change_id.is_empty()
                && let Some(live) = VcsCards::capture(state)
                && let Some(card) = live.view.cards.iter().find(|c| {
                    c.call_id == call_id && c.kind == VcsCardKind::Log
                })
                && let Some(row) =
                    card.changes.iter().find(|c| c.change_id == change_id)
            {
                set_vcs_ui(
                    state,
                    format!("pick:{}:{call_id}", live.view.run),
                    (!row.selected)
                        .then(|| Value::String(row.change_id.clone())),
                );
            }
        }
        CardsDispatchEvent::VcsLandedSelect {
            repo_id,
            landing_id,
        } => {
            if !repo_id.is_empty()
                && !landing_id.is_empty()
                && let Some(live) = capture_ws(state, VcsLanded::capture)
                && live
                    .view
                    .landings
                    .iter()
                    .any(|e| e.repo_id == repo_id && e.landing_id == landing_id)
            {
                local_ui_set_raw(
                    state,
                    VCS_LANDED_NS,
                    format!("selected_landing:{}", live.run_id.0),
                    Value::String(landing_selection_key(&repo_id, &landing_id)),
                );
            }
        }
        CardsDispatchEvent::VcsLandedToggleFile {
            repo_id,
            landing_id,
            path,
        } => toggle_vcs_landed_file(state, &repo_id, &landing_id, &path),
        CardsDispatchEvent::CodemodeToggleCalls { ref call_id }
        | CardsDispatchEvent::CodemodeToggleScript { ref call_id }
        | CardsDispatchEvent::CodemodeTogglePrinted { ref call_id } => {
            if !call_id.is_empty()
                && let Some(live) = CodemodeCard::capture(state)
                && let Some(card) =
                    live.view.cards.iter().find(|c| c.call_id == *call_id)
            {
                let (allowed, key) = match &event {
                    CardsDispatchEvent::CodemodeToggleCalls { .. } => {
                        (true, calls_key(call_id))
                    }
                    CardsDispatchEvent::CodemodeToggleScript { .. } => {
                        (card.has_script, code_key(call_id))
                    }
                    CardsDispatchEvent::CodemodeTogglePrinted { .. } => {
                        (card.has_printed, printed_key(call_id))
                    }
                    _ => unreachable!(),
                };
                if allowed {
                    toggle_codemode(state, live.run_id.0.as_ref(), &key);
                }
            }
        }
        CardsDispatchEvent::CodemodeToggleNested { call_id, inner_id } => {
            if !call_id.is_empty()
                && !inner_id.is_empty()
                && let Some(live) = CodemodeCard::capture(state)
                && live.view.cards.iter().any(|c| {
                    c.call_id == call_id
                        && c.calls_open
                        && c.rows.iter().any(|r| r.inner_id == inner_id)
                })
            {
                toggle_codemode(
                    state,
                    live.run_id.0.as_ref(),
                    &nested_key(&call_id, &inner_id),
                );
            }
        }
        CardsDispatchEvent::OutputsReadSelect { key, revision } => {
            if let Some(live) = capture_outputs_read(state, &revision)
                && live.view.items.iter().any(|r| r.key == key)
            {
                let page = live.view.page;
                save_outputs_read(state, live, Some(key), page);
            }
        }
        CardsDispatchEvent::OutputsReadOpenRun { key, run, revision } => {
            let read_state = read_outputs_read_state(state);
            let live_ok = capture_ws(state, |st, ws| {
                let live = OutputsRead::capture(st, ws, Some(&read_state))?;
                live.can_open_run(ws, &run).then_some(live)
            });
            if let Some(live) = live_ok
                && !live.view.project.is_empty()
                && live.view.revision == revision
                && live.view.items.iter().any(|r| r.key == key && r.run == run)
            {
                let page = live.view.page;
                save_outputs_read(state, live, Some(key), page);
                state.navigate_workspace(Route::Run(RunId(run.into())));
            }
        }
        CardsDispatchEvent::OutputsReadNextPage { revision } => {
            if let Some(live) = capture_outputs_read(state, &revision)
                && live.view.has_more
            {
                let next = live.view.page.saturating_add(1);
                save_outputs_read(state, live, None, next);
            }
        }
        CardsDispatchEvent::OutputsReadPrevPage { revision } => {
            if let Some(live) = capture_outputs_read(state, &revision)
                && live.view.page > 0
            {
                let prev = live.view.page - 1;
                save_outputs_read(state, live, None, prev);
            }
        }
        CardsDispatchEvent::OutputsDestinationRequestSave {
            key,
            run,
            path,
            version,
            host_id,
            revision,
        } => stage_outputs_save(
            state, key, run, path, version, host_id, revision, false,
        ),
        CardsDispatchEvent::OutputsDestinationRetrySave {
            key,
            run,
            path,
            version,
            host_id,
            revision,
        } => stage_outputs_save(
            state, key, run, path, version, host_id, revision, true,
        ),
        CardsDispatchEvent::OutputsDestinationConfirmSave {
            operation_id,
            host_id,
            key,
            version,
            revision,
        } => confirm_outputs_save(
            state,
            &operation_id,
            &host_id,
            &key,
            version,
            &revision,
        ),
        CardsDispatchEvent::OutputsDestinationCancelConfirm {
            key,
            version,
            revision,
        } => {
            if let Some(live) = OutputsDestination::capture(state)
                && !live.view.project.is_empty()
                && !live.view.revision.is_empty()
                && live.view.revision == revision
                && live
                    .view
                    .pending_confirm
                    .as_ref()
                    .is_some_and(|c| c.row_key == key && c.version == version)
            {
                let mut tracker = read_tracker(state);
                tracker.pending_confirm = None;
                write_tracker(state, &tracker);
            }
        }
    }

    true
}
