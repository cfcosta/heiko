#![allow(dead_code, unused_imports)]
pub(crate) mod types {
    // Bounded read model and actions for the Outputs save destination and
    // phone offline behavior (issue #308).
    //
    // Host-side file save confirmation requires an active `pending_confirm` bound
    // to the exact `(operation_id, host_id, row_key, version, destination_label)`
    // and `Connection::Connected` before the host re-validates live state.

    use heiko_ui_client::common::bind_revision;
    use serde::{Deserialize, Serialize};

    pub use super::super::outputs_read::types::{output_key, safe_saved_label};

    pub const MAX_ROWS: usize = 128;

    /// Formats the explicit host destination label shown on desktop and phone.
    pub fn destination_label(host_label: &str) -> String {
        let trimmed = host_label.trim();
        if trimmed.is_empty() {
            "~/Downloads on this computer".to_owned()
        } else {
            format!("~/Downloads on {trimmed}")
        }
    }

    heiko_ui_client::define_str_enum! {
        pub enum Connection {
            Connected => "connected",
            Offline => "offline",
            Denied => "denied",
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
    pub enum SaveRowStatus {
        Idle,
        Saving {
            operation_id: String,
        },
        Saved {
            label: String,
            host_label: String,
            version: u32,
        },
        NeedsReview {
            operation_id: String,
            message: String,
        },
        Failed {
            message: String,
        },
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct SaveRowState {
        pub key: String,
        pub run: String,
        pub path: String,
        pub version: u32,
        pub status: SaveRowStatus,
        pub can_save: bool,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct PendingSaveConfirm {
        pub operation_id: String,
        pub host_id: String,
        pub host_label: String,
        pub row_key: String,
        pub run: String,
        pub path: String,
        pub version: u32,
        pub destination_label: String,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct View {
        pub project: String,
        pub revision: String,
        pub host_id: String,
        pub host_label: String,
        pub destination_label: String,
        pub connection: Connection,
        pub rows: Vec<SaveRowState>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub pending_confirm: Option<PendingSaveConfirm>,
    }
}
// Bounded host projection, trusted save confirmation slot, and version-pinned
// completion tracking for Outputs save destination & phone offline behavior
// (issue #308).
use std::collections::BTreeMap;

use heiko_ui_client::operation::OperationId;
use heiko_ui_state::workspace::headless::HeadlessWorkspace;
use serde::{Deserialize, Serialize};
use serde_json::Value;
pub(crate) use types::*;

use super::outputs_read::{OutputRow, SavedStatus, SortOrder};
use crate::{
    RuneShellState,
    shell::luau_root::{
        canonical_digest as digest,
        display_capped as display,
        plugin_helpers::{
            emit_plugin_act_with_request,
            local_ui_get_or_default,
            local_ui_set,
            plugin_scope_denied,
        },
        ui_state::cards::outputs_read::{
            collect_active_outputs,
            is_outputs_route,
            route_project_param,
            sort_rows,
        },
    },
};

const PLUGIN: &str = "heiko-outputs";
const UI_NAMESPACE: &str = "heiko-outputs-destination";
const TRACKER_KEY: &str = "tracker";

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
struct Tracker {
    #[serde(default)]
    pending_confirm: Option<SaveTarget>,
    #[serde(default)]
    in_flight: BTreeMap<String, SaveTarget>,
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
    local_ui_get_or_default(state, UI_NAMESPACE, TRACKER_KEY)
}

fn write_tracker(state: &mut RuneShellState, tracker: &Tracker) {
    local_ui_set(state, UI_NAMESPACE, TRACKER_KEY, tracker);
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
) -> Vec<OutputRow> {
    let mut rows = collect_active_outputs(workspace, plugin_meta);
    sort_rows(&mut rows, SortOrder::NewestFirst);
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

#[derive(PartialEq)]
pub(crate) struct OutputsDestination {
    pub(crate) view: View,
    expected_confirm: Option<SaveTarget>,
}

fn confirm_save_if_current(state: &mut RuneShellState, expected: &SaveTarget) {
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

    tracker
        .in_flight
        .insert(expected.operation_id.clone(), expected.clone());
    write_tracker(state, &tracker);

    // Emit exactly ONE version- and host-pinned save action via #307 binding.
    // Zero local filesystem writes on phone; zero offline queueing.
    emit_plugin_act_with_request(
        state,
        PLUGIN,
        serde_json::json!({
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
        Some(expected.operation_id.clone()),
    );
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
    pub(crate) fn capture(state: &RuneShellState) -> Option<Self> {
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

        let remote_conn = state.remote_connection();
        let scope_denied = plugin_scope_denied(state, workspace, PLUGIN);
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

        let connection = if scope_denied || project_denied || file_grant_revoked
        {
            Connection::Denied
        } else if remote_conn == Some(false) || plugin_offline {
            Connection::Offline
        } else {
            Connection::Connected
        };

        let raw_rows = if project_denied || scope_denied {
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
            } else if let SavedStatus::Saved { label } = raw.saved {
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
                        (Some(view_confirm), Some(stored.clone()))
                    }
                    _ => (None, None),
                }
            } else {
                (None, None)
            };

        let revision = digest((
            &project,
            &host_id,
            &host_label,
            &dest_label,
            connection,
            &rows,
            &pending_confirm,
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
            },
            expected_confirm,
        })
    }
}
