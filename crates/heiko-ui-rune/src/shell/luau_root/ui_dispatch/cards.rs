//! Direct dispatch handlers for Cards, Tools & Outputs screens:
//! `tool_output`, `tool_artifacts`, `vcs_cards`, `vcs_landed`,
//! `codemode_card`, `outputs_read`, and `outputs_destination`.
//!
//! Every action validates directly against live [`RuneShellState`] without
//! `BoundSlice` tickets or `admits()`.

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_client::operation::OperationId;
use heiko_ui_plugin::tree::open_key;
use heiko_ui_state::{route::Route, workspace::WorkspaceEvent};
use rune::Tx;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    RuneShellState,
    shell::luau_root::{
        plugin_helpers::{
            emit_plugin_act,
            emit_plugin_act_with_request,
            local_ui_bool,
            local_ui_get_or_default,
            local_ui_remove,
            local_ui_set,
            local_ui_set_raw,
        },
        ui_state::cards::{
            codemode_card::{
                CodemodeCard,
                calls_key,
                code_key,
                nested_key,
                printed_key,
            },
            outputs_destination::{
                Connection,
                OutputsDestination,
                SaveRowStatus,
            },
            outputs_read::{
                OutputsRead,
                OutputsReadState,
                Phase as OutputsReadPhase,
            },
            read_outputs_read_state,
            tool_artifacts::{
                ArtifactKind,
                OWNER as TOOL_ARTIFACTS_OWNER,
                PreviewEncoding,
                ToolArtifacts,
            },
            tool_output::ToolOutput,
            vcs_cards::{
                OWNER as VCS_CARDS_OWNER,
                VcsCardKind,
                VcsCards,
                file_id,
            },
            vcs_landed::{
                LandingState,
                OWNER as VCS_LANDED_OWNER,
                VcsLanded,
                landed_diff_fetch_key,
                landing_selection_key,
            },
            write_outputs_read_state,
        },
    },
};

const TOOL_OUTPUT_UI_NAMESPACE: &str = "heiko-tool-output";
const TOOL_OUTPUT_PAGE_PREFIX: &str = "page:";
const TOOL_ARTIFACTS_UI_NAMESPACE: &str = "heiko-tool-artifacts";
const TOOL_ARTIFACTS_SELECTED_PREFIX: &str = "selected:";
const VCS_LANDED_UI_NAMESPACE: &str = "heiko-vcs-landed";
const CODEMODE_UI_NAMESPACE: &str = "heiko-codemode-card";
const OUTPUTS_PLUGIN: &str = "heiko-outputs";
const OUTPUTS_DEST_UI_NAMESPACE: &str = "heiko-outputs-destination";
const OUTPUTS_DEST_TRACKER_KEY: &str = "tracker";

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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct SaveTarget {
    operation_id: String,
    project: String,
    host_id: String,
    host_label: String,
    row_key: String,
    run: String,
    path: String,
    version: u32,
    destination_label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct StoredOutcome {
    project: String,
    host_id: String,
    row_key: String,
    version: u32,
    status: SaveRowStatus,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct OutputsDestTracker {
    #[serde(default)]
    pending_confirm: Option<SaveTarget>,
    #[serde(default)]
    in_flight: BTreeMap<String, SaveTarget>,
    #[serde(default)]
    outcomes: BTreeMap<String, StoredOutcome>,
}

fn read_outputs_dest_tracker(state: &RuneShellState) -> OutputsDestTracker {
    local_ui_get_or_default(
        state,
        OUTPUTS_DEST_UI_NAMESPACE,
        OUTPUTS_DEST_TRACKER_KEY,
    )
}

fn write_outputs_dest_tracker(
    state: &mut RuneShellState,
    tracker: &OutputsDestTracker,
) {
    local_ui_set(
        state,
        OUTPUTS_DEST_UI_NAMESPACE,
        OUTPUTS_DEST_TRACKER_KEY,
        tracker,
    );
}

fn toggle_codemode_open(state: &mut RuneShellState, run_id: &str, key: &str) {
    let scoped = format!("{run_id}\u{1f}{key}");
    let next = !local_ui_bool(state, CODEMODE_UI_NAMESPACE, &scoped);
    local_ui_set_raw(state, CODEMODE_UI_NAMESPACE, scoped, Value::Bool(next));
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
            if call_id.is_empty() {
                return true;
            }
            let Some(live) = ToolOutput::capture(state) else {
                return true;
            };
            if live
                .view
                .cards
                .iter()
                .any(|card| card.call_id == call_id && card.has_body())
            {
                state.toggle_card(live.run_id.0.as_ref(), &call_id);
            }
        }
        CardsDispatchEvent::ToolOutputSetPage { call_id, page } => {
            if call_id.is_empty() {
                return true;
            }
            let Some(live) = ToolOutput::capture(state) else {
                return true;
            };
            let allowed = live.view.cards.iter().any(|card| {
                card.call_id == call_id
                    && card.expanded
                    && card.page_count() > 1
                    && page < card.page_count()
            });
            if allowed {
                let key = format!(
                    "{TOOL_OUTPUT_PAGE_PREFIX}{}\u{1f}{call_id}",
                    live.run_id.0
                );
                local_ui_set_raw(
                    state,
                    TOOL_OUTPUT_UI_NAMESPACE,
                    key,
                    Value::from(page as u64),
                );
            }
        }
        CardsDispatchEvent::ToolArtifactsSelect { artifact_id } => {
            if artifact_id.is_empty() {
                return true;
            }
            let live = {
                let state_ref: &RuneShellState = &*state;
                state_ref
                    .with_workspace(|ws| ToolArtifacts::capture(state_ref, ws))
            };
            let Some(live) = live else {
                return true;
            };
            let allowed = live.view.artifacts.iter().any(|row| {
                row.artifact_id == artifact_id && !row.revision.is_empty()
            });
            if allowed {
                let key = format!(
                    "{TOOL_ARTIFACTS_SELECTED_PREFIX}{}",
                    live.run_id.0
                );
                local_ui_set_raw(
                    state,
                    TOOL_ARTIFACTS_UI_NAMESPACE,
                    key,
                    Value::String(artifact_id),
                );
            }
        }
        CardsDispatchEvent::ToolArtifactsPreview {
            artifact_id,
            offset,
            encoding,
        } => {
            if artifact_id.is_empty() {
                return true;
            }
            let live = {
                let state_ref: &RuneShellState = &*state;
                state_ref
                    .with_workspace(|ws| ToolArtifacts::capture(state_ref, ws))
            };
            let Some(live) = live else {
                return true;
            };
            let allowed = live.view.artifacts.iter().any(|row| {
                row.artifact_id == artifact_id
                    && !row.revision.is_empty()
                    && row.kind != ArtifactKind::Unavailable
                    && (offset == 0
                        || row.next_offset == Some(offset)
                        || offset < row.size_bytes)
            });
            if allowed {
                emit_plugin_act(
                    state,
                    TOOL_ARTIFACTS_OWNER,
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
            if resource_id.is_empty() {
                return true;
            }
            let live = {
                let state_ref: &RuneShellState = &*state;
                state_ref
                    .with_workspace(|ws| ToolArtifacts::capture(state_ref, ws))
            };
            let Some(live) = live else {
                return true;
            };
            if let Some(edit) = live.view.edits.iter().find(|edit| {
                edit.can_open
                    && edit.owner == TOOL_ARTIFACTS_OWNER
                    && edit.resource_id == resource_id
            }) {
                emit_plugin_act(
                    state,
                    TOOL_ARTIFACTS_OWNER,
                    json!({
                        "action": "open_resource",
                        "run": live.run_id,
                        "resource_id": edit.resource_id,
                        "call_id": edit.call_id,
                        "root": edit.root_label,
                        "path": edit.display_path,
                    }),
                );
            } else if let Some(row) = live.view.artifacts.iter().find(|row| {
                row.can_open
                    && row.kind != ArtifactKind::Unavailable
                    && !row.revision.is_empty()
                    && row.artifact_id == resource_id
            }) {
                emit_plugin_act(
                    state,
                    TOOL_ARTIFACTS_OWNER,
                    json!({
                        "action": "open_resource",
                        "run": live.run_id,
                        "resource_id": row.artifact_id,
                        "artifact_id": row.artifact_id,
                    }),
                );
            }
        }
        CardsDispatchEvent::VcsCardsToggleFile {
            call_id,
            file_id: fid,
        } => {
            if call_id.is_empty() || fid.is_empty() {
                return true;
            }
            let Some(live) = VcsCards::capture(state) else {
                return true;
            };
            let Some(card) =
                live.view.cards.iter().find(|c| c.call_id == call_id)
            else {
                return true;
            };
            if !matches!(card.kind, VcsCardKind::Diff | VcsCardKind::Status) {
                return true;
            }
            let Some(row) = card.files.iter().find(|f| f.file_id == fid) else {
                return true;
            };
            if row.file_id != file_id(&live.view.run, &call_id, &row.path) {
                return true;
            }
            let key = open_key(&row.file_id);
            let next = (!row.expanded).then_some(Value::Bool(true));
            let now = heiko_ui_state::class_a::now_nanos();
            state.update_workspace(|ws| {
                ((), vec![ws.set_plugin_ui(VCS_CARDS_OWNER, key, next, now)])
            });
        }
        CardsDispatchEvent::VcsCardsPickChange { call_id, change_id } => {
            if call_id.is_empty() || change_id.is_empty() {
                return true;
            }
            let Some(live) = VcsCards::capture(state) else {
                return true;
            };
            let Some(card) =
                live.view.cards.iter().find(|c| c.call_id == call_id)
            else {
                return true;
            };
            if card.kind != VcsCardKind::Log {
                return true;
            }
            let Some(row) =
                card.changes.iter().find(|c| c.change_id == change_id)
            else {
                return true;
            };
            let key = format!("pick:{}:{call_id}", live.view.run);
            let next =
                (!row.selected).then(|| Value::String(row.change_id.clone()));
            let now = heiko_ui_state::class_a::now_nanos();
            state.update_workspace(|ws| {
                ((), vec![ws.set_plugin_ui(VCS_CARDS_OWNER, key, next, now)])
            });
        }
        CardsDispatchEvent::VcsLandedSelect {
            repo_id,
            landing_id,
        } => {
            if repo_id.is_empty() || landing_id.is_empty() {
                return true;
            }
            let live = {
                let state_ref: &RuneShellState = &*state;
                state_ref.with_workspace(|ws| VcsLanded::capture(state_ref, ws))
            };
            let Some(live) = live else {
                return true;
            };
            let exists = live.view.landings.iter().any(|entry| {
                entry.repo_id == repo_id && entry.landing_id == landing_id
            });
            if exists {
                local_ui_set_raw(
                    state,
                    VCS_LANDED_UI_NAMESPACE,
                    format!("selected_landing:{}", live.run_id.0),
                    Value::String(landing_selection_key(&repo_id, &landing_id)),
                );
            }
        }
        CardsDispatchEvent::VcsLandedToggleFile {
            repo_id,
            landing_id,
            path,
        } => {
            if repo_id.is_empty() || landing_id.is_empty() || path.is_empty() {
                return true;
            }
            let live = {
                let state_ref: &RuneShellState = &*state;
                state_ref.with_workspace(|ws| VcsLanded::capture(state_ref, ws))
            };
            let Some(live) = live else {
                return true;
            };
            let Some(summary) = live.view.landings.iter().find(|entry| {
                entry.repo_id == repo_id
                    && entry.landing_id == landing_id
                    && entry.state == LandingState::Ready
            }) else {
                return true;
            };
            let Some(file) = summary.files.iter().find(|f| f.path == path)
            else {
                return true;
            };
            let next_expanded = !file.expanded;
            if next_expanded {
                local_ui_set_raw(
                    state,
                    VCS_LANDED_UI_NAMESPACE,
                    file.file_key.clone(),
                    Value::Bool(true),
                );
            } else {
                local_ui_remove(state, VCS_LANDED_UI_NAMESPACE, &file.file_key);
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
                        let cache_key =
                            (VCS_LANDED_OWNER.to_owned(), fetch_key.clone());
                        if cache.contains_key(&cache_key) {
                            false
                        } else {
                            cache.insert(cache_key, None);
                            true
                        }
                    });
                if should_fetch {
                    state.pending_workspace_events.push(
                        WorkspaceEvent::PluginFetch {
                            plugin: VCS_LANDED_OWNER.to_owned(),
                            key: fetch_key,
                            action: json!({
                                "act": "landed_diff",
                                "repo_id": summary.repo_id,
                                "landing_id": summary.landing_id,
                                "landing_revision": summary.landing_revision,
                                "path": file.path,
                            }),
                        },
                    );
                }
            }
        }
        CardsDispatchEvent::CodemodeToggleCalls { call_id } => {
            if call_id.is_empty() {
                return true;
            }
            let Some(live) = CodemodeCard::capture(state) else {
                return true;
            };
            if live.view.cards.iter().any(|c| c.call_id == call_id) {
                toggle_codemode_open(
                    state,
                    live.run_id.0.as_ref(),
                    &calls_key(&call_id),
                );
            }
        }
        CardsDispatchEvent::CodemodeToggleScript { call_id } => {
            if call_id.is_empty() {
                return true;
            }
            let Some(live) = CodemodeCard::capture(state) else {
                return true;
            };
            if live
                .view
                .cards
                .iter()
                .any(|c| c.call_id == call_id && c.has_script)
            {
                toggle_codemode_open(
                    state,
                    live.run_id.0.as_ref(),
                    &code_key(&call_id),
                );
            }
        }
        CardsDispatchEvent::CodemodeTogglePrinted { call_id } => {
            if call_id.is_empty() {
                return true;
            }
            let Some(live) = CodemodeCard::capture(state) else {
                return true;
            };
            if live
                .view
                .cards
                .iter()
                .any(|c| c.call_id == call_id && c.has_printed)
            {
                toggle_codemode_open(
                    state,
                    live.run_id.0.as_ref(),
                    &printed_key(&call_id),
                );
            }
        }
        CardsDispatchEvent::CodemodeToggleNested { call_id, inner_id } => {
            if call_id.is_empty() || inner_id.is_empty() {
                return true;
            }
            let Some(live) = CodemodeCard::capture(state) else {
                return true;
            };
            let allowed = live.view.cards.iter().any(|card| {
                card.call_id == call_id
                    && card.calls_open
                    && card.rows.iter().any(|row| row.inner_id == inner_id)
            });
            if allowed {
                toggle_codemode_open(
                    state,
                    live.run_id.0.as_ref(),
                    &nested_key(&call_id, &inner_id),
                );
            }
        }
        CardsDispatchEvent::OutputsReadSelect { key, revision } => {
            let read_state = read_outputs_read_state(state);
            let live = {
                let state_ref: &RuneShellState = &*state;
                state_ref.with_workspace(|ws| {
                    OutputsRead::capture(state_ref, ws, Some(&read_state))
                })
            };
            let Some(live) = live else {
                return true;
            };
            if !matches!(
                live.view.phase,
                OutputsReadPhase::Ready | OutputsReadPhase::Cached
            ) || live.view.project.is_empty()
                || live.view.revision != revision
                || !live.view.items.iter().any(|row| row.key == key)
            {
                return true;
            }
            let next = OutputsReadState {
                project: Some(live.view.project),
                selected_key: Some(key),
                page: live.view.page,
                sort: live.view.sort,
            };
            write_outputs_read_state(state, &next);
        }
        CardsDispatchEvent::OutputsReadOpenRun { key, run, revision } => {
            let read_state = read_outputs_read_state(state);
            let live_and_allowed = {
                let state_ref: &RuneShellState = &*state;
                state_ref.with_workspace(|ws| {
                    let live =
                        OutputsRead::capture(state_ref, ws, Some(&read_state))?;
                    let allowed = live.can_open_run(ws, &run);
                    Some((live, allowed))
                })
            };
            let Some((live, allowed)) = live_and_allowed else {
                return true;
            };
            if !allowed
                || live.view.project.is_empty()
                || live.view.revision != revision
                || !live
                    .view
                    .items
                    .iter()
                    .any(|row| row.key == key && row.run == run)
            {
                return true;
            }
            let next = OutputsReadState {
                project: Some(live.view.project),
                selected_key: Some(key),
                page: live.view.page,
                sort: live.view.sort,
            };
            write_outputs_read_state(state, &next);
            state.navigate_workspace(Route::Run(RunId(run.into())));
        }
        CardsDispatchEvent::OutputsReadNextPage { revision } => {
            let read_state = read_outputs_read_state(state);
            let live = {
                let state_ref: &RuneShellState = &*state;
                state_ref.with_workspace(|ws| {
                    OutputsRead::capture(state_ref, ws, Some(&read_state))
                })
            };
            let Some(live) = live else {
                return true;
            };
            if !matches!(
                live.view.phase,
                OutputsReadPhase::Ready | OutputsReadPhase::Cached
            ) || live.view.project.is_empty()
                || live.view.revision != revision
                || !live.view.has_more
            {
                return true;
            }
            let next = OutputsReadState {
                project: Some(live.view.project),
                selected_key: None,
                page: live.view.page.saturating_add(1),
                sort: live.view.sort,
            };
            write_outputs_read_state(state, &next);
        }
        CardsDispatchEvent::OutputsReadPrevPage { revision } => {
            let read_state = read_outputs_read_state(state);
            let live = {
                let state_ref: &RuneShellState = &*state;
                state_ref.with_workspace(|ws| {
                    OutputsRead::capture(state_ref, ws, Some(&read_state))
                })
            };
            let Some(live) = live else {
                return true;
            };
            if !matches!(
                live.view.phase,
                OutputsReadPhase::Ready | OutputsReadPhase::Cached
            ) || live.view.project.is_empty()
                || live.view.revision != revision
                || live.view.page == 0
            {
                return true;
            }
            let next = OutputsReadState {
                project: Some(live.view.project),
                selected_key: None,
                page: live.view.page - 1,
                sort: live.view.sort,
            };
            write_outputs_read_state(state, &next);
        }
        CardsDispatchEvent::OutputsDestinationRequestSave {
            key,
            run,
            path,
            version,
            host_id,
            revision,
        } => {
            let Some(live) = OutputsDestination::capture(state) else {
                return true;
            };
            let allowed = !live.view.project.is_empty()
                && !live.view.revision.is_empty()
                && live.view.revision == revision
                && live.view.connection == Connection::Connected
                && !live.view.host_id.is_empty()
                && live.view.host_id == host_id
                && live.view.pending_confirm.is_none()
                && live.view.rows.iter().any(|row| {
                    row.key == key
                        && row.can_save
                        && row.run == run
                        && row.path == path
                        && row.version == version
                        && matches!(
                            row.status,
                            SaveRowStatus::Idle | SaveRowStatus::Saved { .. }
                        )
                });
            if allowed {
                let mut tracker = read_outputs_dest_tracker(state);
                tracker.pending_confirm = Some(SaveTarget {
                    operation_id: OperationId::new().to_string(),
                    project: live.view.project,
                    host_id,
                    host_label: live.view.host_label,
                    row_key: key,
                    run,
                    path,
                    version,
                    destination_label: live.view.destination_label,
                });
                write_outputs_dest_tracker(state, &tracker);
            }
        }
        CardsDispatchEvent::OutputsDestinationRetrySave {
            key,
            run,
            path,
            version,
            host_id,
            revision,
        } => {
            let Some(live) = OutputsDestination::capture(state) else {
                return true;
            };
            let allowed = !live.view.project.is_empty()
                && !live.view.revision.is_empty()
                && live.view.revision == revision
                && live.view.connection == Connection::Connected
                && !live.view.host_id.is_empty()
                && live.view.host_id == host_id
                && live.view.pending_confirm.is_none()
                && live.view.rows.iter().any(|row| {
                    row.key == key
                        && row.can_save
                        && row.run == run
                        && row.path == path
                        && row.version == version
                        && matches!(
                            row.status,
                            SaveRowStatus::Failed { .. }
                                | SaveRowStatus::NeedsReview { .. }
                        )
                });
            if allowed {
                let mut tracker = read_outputs_dest_tracker(state);
                tracker.pending_confirm = Some(SaveTarget {
                    operation_id: OperationId::new().to_string(),
                    project: live.view.project,
                    host_id,
                    host_label: live.view.host_label,
                    row_key: key,
                    run,
                    path,
                    version,
                    destination_label: live.view.destination_label,
                });
                write_outputs_dest_tracker(state, &tracker);
            }
        }
        CardsDispatchEvent::OutputsDestinationConfirmSave {
            operation_id,
            host_id,
            key,
            version,
            revision,
        } => {
            let Some(live) = OutputsDestination::capture(state) else {
                return true;
            };
            if live.view.project.is_empty()
                || live.view.revision.is_empty()
                || live.view.revision != revision
            {
                return true;
            }
            let Some(pending) = live.view.pending_confirm.as_ref() else {
                return true;
            };
            let live_matches = live.view.connection == Connection::Connected
                && live.view.host_id == host_id
                && pending.operation_id == operation_id
                && pending.host_id == host_id
                && pending.row_key == key
                && pending.version == version
                && live.view.rows.iter().any(|row| {
                    row.key == pending.row_key
                        && row.run == pending.run
                        && row.path == pending.path
                        && row.version == pending.version
                        && row.can_save
                        && !matches!(row.status, SaveRowStatus::Saving { .. })
                });

            let mut tracker = read_outputs_dest_tracker(state);
            if !live_matches {
                tracker.pending_confirm = None;
                write_outputs_dest_tracker(state, &tracker);
                return true;
            }
            let target = SaveTarget {
                operation_id: pending.operation_id.clone(),
                project: live.view.project.clone(),
                host_id: pending.host_id.clone(),
                host_label: pending.host_label.clone(),
                row_key: pending.row_key.clone(),
                run: pending.run.clone(),
                path: pending.path.clone(),
                version: pending.version,
                destination_label: pending.destination_label.clone(),
            };
            tracker.pending_confirm = None;
            let already_in_flight = tracker.in_flight.values().any(|entry| {
                entry.project == target.project
                    && entry.host_id == target.host_id
                    && entry.row_key == target.row_key
                    && entry.version == target.version
            });
            if already_in_flight
                || tracker.in_flight.contains_key(&target.operation_id)
            {
                write_outputs_dest_tracker(state, &tracker);
                return true;
            }
            tracker
                .in_flight
                .insert(target.operation_id.clone(), target.clone());
            write_outputs_dest_tracker(state, &tracker);

            emit_plugin_act_with_request(
                state,
                OUTPUTS_PLUGIN,
                json!({
                    "action": "save",
                    "args": {
                        "run": target.run,
                        "path": target.path,
                        "version": target.version,
                        "host_id": target.host_id,
                        "host": target.host_label,
                        "operation_id": target.operation_id,
                        "destination": target.destination_label,
                    }
                }),
                Some(target.operation_id),
            );
        }
        CardsDispatchEvent::OutputsDestinationCancelConfirm {
            key,
            version,
            revision,
        } => {
            let Some(live) = OutputsDestination::capture(state) else {
                return true;
            };
            let matches_pending = !live.view.project.is_empty()
                && !live.view.revision.is_empty()
                && live.view.revision == revision
                && live.view.pending_confirm.as_ref().is_some_and(|confirm| {
                    confirm.row_key == key && confirm.version == version
                });
            if matches_pending {
                let mut tracker = read_outputs_dest_tracker(state);
                tracker.pending_confirm = None;
                write_outputs_dest_tracker(state, &tracker);
            }
        }
    }

    true
}
