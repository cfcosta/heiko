//! Bounded host projection, trusted save confirmation slot, and version-pinned
//! completion tracking for Outputs save destination & phone offline behavior
//! (issue #308).

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::{
    operation::OperationId,
    outputs_destination::{
        Action,
        Binding,
        Connection,
        MAX_ROWS,
        PendingSaveConfirm,
        SaveRowState,
        SaveRowStatus,
        View,
        destination_label,
        output_key,
        safe_saved_label,
    },
};
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::Theme,
};
use heiko_ui_state::{
    route::Route,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use rune::El;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{canonical_digest as digest, display_capped as display};
use crate::{RuneShellState, state::ShellLayout};

pub(super) const CONFIRM_SLOT: &str =
    heiko_ui_client::outputs_destination::CONFIRM_SLOT;

const PLUGIN: &str = "heiko-outputs";
const PAGE: &str = "outputs";
const LUAU_HOST: &str = "heiko-luau-plugins";
const UI_NAMESPACE: &str = "heiko-outputs-destination";
const TRACKER_KEY: &str = "tracker";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct StoredPendingConfirm {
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
struct StoredInFlight {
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
struct Tracker {
    #[serde(default)]
    pending_confirm: Option<StoredPendingConfirm>,
    #[serde(default)]
    in_flight: BTreeMap<String, StoredInFlight>,
    #[serde(default)]
    outcomes: BTreeMap<String, StoredOutcome>,
}

fn outcome_key(
    project: &str,
    host_id: &str,
    row_key: &str,
    version: u32,
) -> String {
    format!("{project}\0{host_id}\0{row_key}\0{version}")
}

fn read_tracker(state: &RuneShellState) -> Tracker {
    state
        .local_plugin_ui
        .get(UI_NAMESPACE)
        .and_then(|map| map.get(TRACKER_KEY))
        .and_then(|val| serde_json::from_value::<Tracker>(val.clone()).ok())
        .unwrap_or_default()
}

fn write_tracker(state: &mut RuneShellState, tracker: &Tracker) {
    if let Ok(value) = serde_json::to_value(tracker) {
        state
            .local_plugin_ui
            .entry(UI_NAMESPACE)
            .or_default()
            .insert(TRACKER_KEY.to_owned(), value);
    }
}

#[derive(Clone, Debug)]
struct RawOutputRow {
    key: String,
    run: String,
    path: String,
    version: u32,
    handed_at: i64,
    saved_label: Option<String>,
}

fn is_outputs_route(route: &Route) -> bool {
    match route {
        Route::Plugin {
            plugin,
            page,
            params,
        } => {
            (plugin == PLUGIN && page == PAGE)
                || (plugin == LUAU_HOST
                    && params.get("entry").map(String::as_str) == Some(PLUGIN)
                    && params.get("page").map(String::as_str) == Some(PAGE))
        }
        _ => false,
    }
}

fn route_project_param(route: &Route) -> Option<&str> {
    match route {
        Route::Plugin { params, .. } => params
            .get("project")
            .map(String::as_str)
            .filter(|project| !project.is_empty()),
        _ => None,
    }
}

fn parse_raw_row(
    raw: &Value,
    fallback_run: Option<&str>,
) -> Option<RawOutputRow> {
    let run = raw["run"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(fallback_run)?;
    let path_raw = raw["path"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let path = display(path_raw, 256);
    if path.is_empty() {
        return None;
    }
    let version = raw["version"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(1)
        .max(1);
    let handed_at = raw["at"]
        .as_i64()
        .or_else(|| raw["handed_at"].as_i64())
        .unwrap_or(0);
    let saved_label = raw["saved"].as_str().and_then(safe_saved_label);
    Some(RawOutputRow {
        key: output_key(run, &path),
        run: run.to_owned(),
        path,
        version,
        handed_at,
        saved_label,
    })
}

fn insert_latest(rows: &mut BTreeMap<String, RawOutputRow>, row: RawOutputRow) {
    match rows.get(&row.key) {
        Some(existing)
            if (existing.version, existing.handed_at)
                > (row.version, row.handed_at) => {}
        _ => {
            rows.insert(row.key.clone(), row);
        }
    }
}

fn resolve_host_identity(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
    plugin_meta: Option<&Value>,
) -> (String, String) {
    let meta_host_id = plugin_meta
        .and_then(|json| json["host_id"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let meta_host_label = plugin_meta
        .and_then(|json| {
            json["host_label"]
                .as_str()
                .or_else(|| json["host"].as_str())
        })
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let paired_computer_name = workspace
        .pairing
        .computer
        .as_ref()
        .map(|c| c.name.trim())
        .filter(|s| !s.is_empty());

    if let Some(scope) = state.client_scope.as_ref() {
        let host_id = scope.host.to_string();
        let label_raw = paired_computer_name
            .or(meta_host_label)
            .or_else(|| {
                let p = scope.pairing.trim();
                (!p.is_empty()).then_some(p)
            })
            .unwrap_or("paired computer");
        (host_id, display(label_raw, 80))
    } else {
        let host_id = meta_host_id
            .map(str::to_owned)
            .unwrap_or_else(|| workspace.replica().to_string());
        let label_raw = paired_computer_name
            .or(meta_host_label)
            .unwrap_or("this computer");
        (host_id, display(label_raw, 80))
    }
}

fn collect_active_rows(
    workspace: &HeadlessWorkspace,
    plugin_meta: Option<&Value>,
) -> Vec<RawOutputRow> {
    let foreign_runs: BTreeSet<&str> = workspace
        .synced
        .runs
        .iter()
        .filter(|run| !workspace.run_in_active_project(run))
        .map(|run| run.id.0.as_ref())
        .collect();

    let mut deduped: BTreeMap<String, RawOutputRow> = BTreeMap::new();

    if let Some(list) = plugin_meta.and_then(|json| json["outputs"].as_array())
    {
        for entry in list {
            if let Some(row) = parse_raw_row(entry, None)
                && !foreign_runs.contains(row.run.as_str())
            {
                insert_latest(&mut deduped, row);
            }
        }
    }

    for run in workspace
        .synced
        .runs
        .iter()
        .filter(|run| workspace.run_in_active_project(run))
    {
        let Some(plugin_state) = run.plugin_states.get(PLUGIN) else {
            continue;
        };
        let Some(list) = plugin_state.json()["outputs"].as_array() else {
            continue;
        };
        for entry in list {
            if let Some(row) = parse_raw_row(entry, Some(run.id.0.as_ref()))
                && !foreign_runs.contains(row.run.as_str())
            {
                insert_latest(&mut deduped, row);
            }
        }
    }

    let mut rows: Vec<RawOutputRow> = deduped.into_values().collect();
    rows.sort_by(|a, b| {
        b.handed_at
            .cmp(&a.handed_at)
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.run.cmp(&b.run))
    });
    rows.truncate(MAX_ROWS);
    rows
}

fn is_uncertain_outcome(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    [
        "needs_review",
        "needs review",
        "uncertain",
        "ambiguous",
        "timeout",
        "timed out",
        "disconnected",
        "connection lost",
        "crashed",
        "unknown result",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ExpectedConfirm {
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

#[derive(PartialEq)]
pub(super) struct OutputsDestination {
    pub(super) view: View,
    expected_confirm: Option<ExpectedConfirm>,
}

fn confirm_save_if_current(
    state: &mut RuneShellState,
    expected: &ExpectedConfirm,
) {
    let Some(live) = OutputsDestination::capture(state) else {
        return;
    };
    let live_matches = live.view.connection == Connection::Connected
        && live.view.project == expected.project
        && live.view.host_id == expected.host_id
        && live.view.destination_label == expected.destination_label
        && live.view.pending_confirm.as_ref().is_some_and(|pending| {
            pending.operation_id == expected.operation_id
                && pending.host_id == expected.host_id
                && pending.row_key == expected.row_key
                && pending.run == expected.run
                && pending.path == expected.path
                && pending.version == expected.version
                && pending.destination_label == expected.destination_label
        })
        && live.view.rows.iter().any(|row| {
            row.key == expected.row_key
                && row.run == expected.run
                && row.path == expected.path
                && row.version == expected.version
                && row.can_save
                && !matches!(row.status, SaveRowStatus::Saving { .. })
        });

    let mut tracker = read_tracker(state);
    if !live_matches {
        tracker.pending_confirm = None;
        write_tracker(state, &tracker);
        return;
    }

    // Consume pending_confirm immediately so repeated taps cannot emit twice.
    tracker.pending_confirm = None;
    // Refuse duplicate in-flight save for the same (project, host_id, row_key, version).
    let already_in_flight = tracker.in_flight.values().any(|entry| {
        entry.project == expected.project
            && entry.host_id == expected.host_id
            && entry.row_key == expected.row_key
            && entry.version == expected.version
    });
    if already_in_flight
        || tracker.in_flight.contains_key(&expected.operation_id)
    {
        write_tracker(state, &tracker);
        return;
    }

    tracker.in_flight.insert(
        expected.operation_id.clone(),
        StoredInFlight {
            operation_id: expected.operation_id.clone(),
            project: expected.project.clone(),
            host_id: expected.host_id.clone(),
            host_label: expected.host_label.clone(),
            row_key: expected.row_key.clone(),
            run: expected.run.clone(),
            path: expected.path.clone(),
            version: expected.version,
            destination_label: expected.destination_label.clone(),
        },
    );
    write_tracker(state, &tracker);

    // Emit exactly ONE version- and host-pinned save action via #307 binding.
    // Zero local filesystem writes on phone; zero offline queueing.
    state
        .pending_workspace_events
        .push(WorkspaceEvent::PluginAct {
            plugin: PLUGIN.to_owned(),
            action: serde_json::json!({
                "action": "save",
                "args": {
                    "run": expected.run,
                    "path": expected.path,
                    "version": expected.version,
                    "host_id": expected.host_id,
                    "host": expected.host_label,
                    "operation_id": expected.operation_id,
                    "destination": expected.destination_label,
                }
            }),
            asker: None,
            setup_scope: None,
            request: Some(expected.operation_id.clone()),
        });
}

/// Correlates `HostUpdate::PluginActionFinished` for `heiko-outputs` against
/// the exact in-flight `(operation_id, project, host_id, row_key, version)`.
///
/// A stale result for an earlier version (`v1`) arriving when a newer version
/// (`v2`) is visible is dropped and never marks `v2` saved, failed, or needing
/// review. Uncertain/ambiguous host failures map to [`SaveRowStatus::NeedsReview`]
/// rather than false success or automatic retry.
pub(crate) fn finish_save(
    state: &mut RuneShellState,
    plugin: &str,
    request: &str,
    error: Option<&str>,
) -> bool {
    if plugin != PLUGIN || request.is_empty() {
        return false;
    }
    let mut tracker = read_tracker(state);
    let Some(in_flight) = tracker.in_flight.remove(request) else {
        return false;
    };

    // Verify the currently visible row on the same host still has the exact
    // version that was saved. If the row advanced (e.g. v1 -> v2) or the host
    // changed, drop the stale completion without mutating the newer row.
    let version_still_current = state.with_workspace(|workspace| {
        let project_row = workspace
            .synced
            .catalog
            .listed_projects()
            .find(|row| row.id.as_str() == in_flight.project);
        let plugin_meta = project_row
            .and_then(|row| row.plugins.get(PLUGIN))
            .map(|v| v.json());
        let (live_host_id, _) =
            resolve_host_identity(state, workspace, plugin_meta);
        if live_host_id != in_flight.host_id {
            return false;
        }
        let rows = collect_active_rows(workspace, plugin_meta);
        rows.iter().any(|row| {
            row.key == in_flight.row_key && row.version == in_flight.version
        })
    });

    if !version_still_current {
        write_tracker(state, &tracker);
        return true;
    }

    let status = match error.map(str::trim).filter(|s| !s.is_empty()) {
        None => {
            let label = safe_saved_label(&in_flight.path)
                .unwrap_or_else(|| "~/Downloads/output".to_owned());
            SaveRowStatus::Saved {
                label,
                host_label: in_flight.host_label.clone(),
                version: in_flight.version,
            }
        }
        Some(message) if is_uncertain_outcome(message) => {
            SaveRowStatus::NeedsReview {
                operation_id: in_flight.operation_id.clone(),
                message: display(message, 240),
            }
        }
        Some(message) => SaveRowStatus::Failed {
            message: display(message, 240),
        },
    };

    let key = outcome_key(
        &in_flight.project,
        &in_flight.host_id,
        &in_flight.row_key,
        in_flight.version,
    );
    tracker.outcomes.insert(
        key,
        StoredOutcome {
            project: in_flight.project,
            host_id: in_flight.host_id,
            row_key: in_flight.row_key,
            version: in_flight.version,
            status,
        },
    );
    write_tracker(state, &tracker);
    true
}

impl OutputsDestination {
    pub(super) fn capture(state: &RuneShellState) -> Option<Self> {
        let tracker = read_tracker(state);
        state.with_workspace(|workspace| {
            Self::capture_from(state, workspace, &tracker)
        })
    }

    fn capture_from(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
        tracker: &Tracker,
    ) -> Option<Self> {
        let route = workspace.route();
        if !is_outputs_route(route) {
            return None;
        }

        let active = workspace.active_project_id();
        let active_str = active.as_ref().map(|id| id.as_str());
        let requested_project = route_project_param(route).or(active_str);
        let project = requested_project.unwrap_or_default().to_owned();

        let project_row = requested_project.and_then(|proj| {
            workspace
                .synced
                .catalog
                .listed_projects()
                .find(|row| row.id.as_str() == proj)
        });
        let plugin_meta = project_row
            .and_then(|row| row.plugins.get(PLUGIN))
            .map(|v| v.json());

        let (host_id, host_label) =
            resolve_host_identity(state, workspace, plugin_meta);
        let dest_label = destination_label(&host_label);

        let remote_conn = state.remote_page_connection();
        let plugin_disabled = state
            .plugins
            .iter()
            .any(|plugin| plugin.name == PLUGIN && !plugin.enabled);
        let scope_revoked = remote_conn.is_some()
            && (state.client_scope.is_none()
                || state.client_scope.as_ref() != workspace.client_peer());
        let file_grant_revoked = plugin_meta.is_some_and(|json| {
            json["file_grant"].as_bool() == Some(false)
                || json["downloads_grant"].as_bool() == Some(false)
                || json["save_denied"].as_bool() == Some(true)
        });
        let project_denied = requested_project.is_none()
            || active_str != requested_project
            || project_row.is_none();
        let plugin_offline = plugin_meta.is_some_and(|json| {
            json["offline"].as_bool() == Some(true)
                || json["stale"].as_bool() == Some(true)
        });

        let connection = if plugin_disabled
            || scope_revoked
            || project_denied
            || file_grant_revoked
        {
            Connection::Denied
        } else if remote_conn == Some(false) || plugin_offline {
            Connection::Offline
        } else {
            Connection::Connected
        };

        let raw_rows = if project_denied || scope_revoked || plugin_disabled {
            Vec::new()
        } else {
            collect_active_rows(workspace, plugin_meta)
        };

        let mut rows = Vec::with_capacity(raw_rows.len());
        for raw in raw_rows {
            let in_flight = tracker.in_flight.values().find(|entry| {
                entry.project == project
                    && entry.host_id == host_id
                    && entry.row_key == raw.key
                    && entry.version == raw.version
            });
            let local_outcome = tracker
                .outcomes
                .get(&outcome_key(&project, &host_id, &raw.key, raw.version))
                .map(|entry| entry.status.clone());

            let status = if let Some(entry) = in_flight {
                SaveRowStatus::Saving {
                    operation_id: entry.operation_id.clone(),
                }
            } else if let Some(outcome) = local_outcome {
                outcome
            } else if let Some(label) = raw.saved_label {
                SaveRowStatus::Saved {
                    label,
                    host_label: host_label.clone(),
                    version: raw.version,
                }
            } else {
                SaveRowStatus::Idle
            };

            let can_save = connection == Connection::Connected
                && !matches!(status, SaveRowStatus::Saving { .. });

            rows.push(SaveRowState {
                key: raw.key,
                run: raw.run,
                path: raw.path,
                version: raw.version,
                status,
                can_save,
            });
        }

        let (pending_confirm, expected_confirm) =
            if connection == Connection::Connected {
                match tracker.pending_confirm.as_ref() {
                    Some(stored)
                        if stored.project == project
                            && stored.host_id == host_id
                            && stored.destination_label == dest_label
                            && rows.iter().any(|row| {
                                row.key == stored.row_key
                                    && row.run == stored.run
                                    && row.path == stored.path
                                    && row.version == stored.version
                                    && row.can_save
                            }) =>
                    {
                        let view_confirm = PendingSaveConfirm {
                            operation_id: stored.operation_id.clone(),
                            host_id: stored.host_id.clone(),
                            host_label: stored.host_label.clone(),
                            row_key: stored.row_key.clone(),
                            run: stored.run.clone(),
                            path: stored.path.clone(),
                            version: stored.version,
                            destination_label: stored.destination_label.clone(),
                        };
                        let expected = ExpectedConfirm {
                            operation_id: stored.operation_id.clone(),
                            project: stored.project.clone(),
                            host_id: stored.host_id.clone(),
                            host_label: stored.host_label.clone(),
                            row_key: stored.row_key.clone(),
                            run: stored.run.clone(),
                            path: stored.path.clone(),
                            version: stored.version,
                            destination_label: stored.destination_label.clone(),
                        };
                        (Some(view_confirm), Some(expected))
                    }
                    _ => (None, None),
                }
            } else {
                (None, None)
            };

        let has_confirm_slot = pending_confirm.is_some();
        let revision = digest((
            &project,
            &host_id,
            &host_label,
            &dest_label,
            connection,
            &rows,
            &pending_confirm,
            has_confirm_slot,
        ));

        Some(Self {
            view: View {
                project,
                revision,
                host_id,
                host_label,
                destination_label: dest_label,
                connection,
                rows,
                pending_confirm,
                has_confirm_slot,
            },
            expected_confirm,
        })
    }

    pub(super) fn draw_confirm_slot(
        &self,
        layout: ShellLayout,
        theme: &Theme,
    ) -> Option<El> {
        if !self.view.has_confirm_slot
            || self.view.connection != Connection::Connected
        {
            return None;
        }
        let expected = self.expected_confirm.clone()?;
        let btn_sz = if layout.is_phone() {
            BtnSize::Touch
        } else {
            BtnSize::Base
        };
        let label = format!("Save on {}", expected.host_label);
        let accessible =
            format!("Confirm save to {}", expected.destination_label);
        Some(
            pieces::btn(label, BtnKind::Primary, btn_sz, theme)
                .key("outputs-btn-confirm-save")
                .label(accessible)
                .focusable(true)
                .on_press(move |state: &mut RuneShellState| {
                    confirm_save_if_current(state, &expected);
                }),
        )
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        let Some(live) = Self::capture(state) else {
            return;
        };
        if !live.admits(binding) {
            return;
        }
        match &binding.action {
            Action::RequestSave {
                key,
                run,
                path,
                version,
                host_id,
                ..
            }
            | Action::RetrySave {
                key,
                run,
                path,
                version,
                host_id,
                ..
            } => {
                let mut tracker = read_tracker(state);
                tracker.pending_confirm = Some(StoredPendingConfirm {
                    operation_id: OperationId::new().to_string(),
                    project: live.view.project.clone(),
                    host_id: host_id.clone(),
                    host_label: live.view.host_label.clone(),
                    row_key: key.clone(),
                    run: run.clone(),
                    path: path.clone(),
                    version: *version,
                    destination_label: live.view.destination_label.clone(),
                });
                write_tracker(state, &tracker);
            }
            Action::CancelConfirm { .. } => {
                let mut tracker = read_tracker(state);
                tracker.pending_confirm = None;
                write_tracker(state, &tracker);
            }
        }
    }
}
