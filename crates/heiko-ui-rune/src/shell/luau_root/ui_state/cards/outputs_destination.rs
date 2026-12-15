//! Bounded host projection, trusted save confirmation slot, and version-pinned
//! completion tracking for Outputs save destination & phone offline behavior
//! (issue #308).

use std::collections::BTreeMap;

use heiko_ui_state::workspace::headless::HeadlessWorkspace;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    bool_field,
    non_empty_str,
    outputs_read::{
        OutputRow,
        PLUGIN,
        SavedStatus,
        SortOrder,
        collect_active_outputs,
        outputs_route_context,
        safe_saved_label,
        sort_rows,
    },
    trim_non_empty,
};
use crate::{
    RuneShellState,
    shell::luau_root::{
        canonical_digest as digest,
        display_capped as display,
        plugin_helpers::{
            local_ui_get_or_default,
            local_ui_set,
            plugin_scope_denied,
        },
    },
};

const MAX_ROWS: usize = 128;
const UI_NAMESPACE: &str = "heiko-outputs-destination";
const TRACKER_KEY: &str = "tracker";

fn destination_label(host_label: &str) -> String {
    match trim_non_empty(host_label) {
        None => "~/Downloads on this computer".to_owned(),
        Some(trimmed) => format!("~/Downloads on {trimmed}"),
    }
}

heiko_ui_client::define_str_enum! {
    pub(crate) enum Connection {
        Connected => "connected",
        Offline => "offline",
        Denied => "denied",
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum SaveRowStatus {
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct SaveRowState {
    pub(crate) key: String,
    pub(crate) run: String,
    pub(crate) path: String,
    pub(crate) version: u32,
    pub(crate) status: SaveRowStatus,
    pub(crate) can_save: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PendingSaveConfirm {
    pub(crate) operation_id: String,
    pub(crate) host_id: String,
    pub(crate) host_label: String,
    pub(crate) row_key: String,
    pub(crate) run: String,
    pub(crate) path: String,
    pub(crate) version: u32,
    pub(crate) destination_label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct View {
    pub(crate) project: String,
    pub(crate) revision: String,
    pub(crate) host_id: String,
    pub(crate) host_label: String,
    pub(crate) destination_label: String,
    pub(crate) connection: Connection,
    pub(crate) rows: Vec<SaveRowState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) pending_confirm: Option<PendingSaveConfirm>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SaveTarget {
    pub(crate) project: String,
    #[serde(flatten)]
    pub(crate) confirm: PendingSaveConfirm,
}

impl SaveTarget {
    pub(crate) fn matches_row(
        &self,
        project: &str,
        host_id: &str,
        row_key: &str,
        version: u32,
    ) -> bool {
        self.project == project
            && self.confirm.host_id == host_id
            && self.confirm.row_key == row_key
            && self.confirm.version == version
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StoredOutcome {
    project: String,
    host_id: String,
    row_key: String,
    version: u32,
    status: SaveRowStatus,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Tracker {
    #[serde(default)]
    pub(crate) pending_confirm: Option<SaveTarget>,
    #[serde(default)]
    pub(crate) in_flight: BTreeMap<String, SaveTarget>,
    #[serde(default)]
    pub(crate) outcomes: BTreeMap<String, StoredOutcome>,
}

fn outcome_key(
    project: &str,
    host_id: &str,
    row_key: &str,
    version: u32,
) -> String {
    format!("{project}\0{host_id}\0{row_key}\0{version}")
}

pub(crate) fn read_tracker(state: &RuneShellState) -> Tracker {
    local_ui_get_or_default(state, UI_NAMESPACE, TRACKER_KEY)
}

pub(crate) fn write_tracker(state: &mut RuneShellState, tracker: &Tracker) {
    local_ui_set(state, UI_NAMESPACE, TRACKER_KEY, tracker);
}

fn resolve_host_identity(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
    plugin_meta: Option<&Value>,
) -> (String, String) {
    let meta_host_id = plugin_meta.and_then(|j| non_empty_str(j, "host_id"));
    let meta_host_label = plugin_meta.and_then(|j| {
        non_empty_str(j, "host_label").or_else(|| non_empty_str(j, "host"))
    });
    let paired_name = workspace
        .pairing
        .computer
        .as_ref()
        .and_then(|c| trim_non_empty(&c.name));

    if let Some(scope) = state.client_scope.as_ref() {
        let label = paired_name
            .or(meta_host_label)
            .or_else(|| trim_non_empty(&scope.pairing))
            .unwrap_or("paired computer");
        (scope.host.to_string(), display(label, 80))
    } else {
        let host_id = meta_host_id
            .map(str::to_owned)
            .unwrap_or_else(|| workspace.replica().to_string());
        let label = paired_name.or(meta_host_label).unwrap_or("this computer");
        (host_id, display(label, 80))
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
}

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
    let c = &in_flight.confirm;

    let version_still_current = state.with_workspace(|workspace| {
        let plugin_meta = workspace
            .synced
            .catalog
            .listed_projects()
            .find(|row| row.id.as_str() == in_flight.project)
            .and_then(|row| row.plugins.get(PLUGIN))
            .map(|v| v.json());
        let (live_host_id, _) =
            resolve_host_identity(state, workspace, plugin_meta);
        live_host_id == c.host_id
            && collect_active_rows(workspace, plugin_meta)
                .iter()
                .any(|row| row.key == c.row_key && row.version == c.version)
    });

    if !version_still_current {
        write_tracker(state, &tracker);
        return true;
    }

    let status = match error.and_then(trim_non_empty) {
        None => SaveRowStatus::Saved {
            label: safe_saved_label(&c.path)
                .unwrap_or_else(|| "~/Downloads/output".to_owned()),
            host_label: c.host_label.clone(),
            version: c.version,
        },
        Some(message) if is_uncertain_outcome(message) => {
            SaveRowStatus::NeedsReview {
                operation_id: c.operation_id.clone(),
                message: display(message, 240),
            }
        }
        Some(message) => SaveRowStatus::Failed {
            message: display(message, 240),
        },
    };

    let key =
        outcome_key(&in_flight.project, &c.host_id, &c.row_key, c.version);
    tracker.outcomes.insert(
        key,
        StoredOutcome {
            project: in_flight.project,
            host_id: in_flight.confirm.host_id,
            row_key: in_flight.confirm.row_key,
            version: in_flight.confirm.version,
            status,
        },
    );
    write_tracker(state, &tracker);
    true
}

impl OutputsDestination {
    pub(crate) fn capture(state: &RuneShellState) -> Option<Self> {
        let tracker = read_tracker(state);
        state.with_workspace(|ws| Self::capture_from(state, ws, &tracker))
    }

    fn capture_from(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
        tracker: &Tracker,
    ) -> Option<Self> {
        let ctx = outputs_route_context(workspace)?;
        let (host_id, host_label) =
            resolve_host_identity(state, workspace, ctx.plugin_meta);
        let dest_label = destination_label(&host_label);

        let scope_denied = plugin_scope_denied(state, workspace, PLUGIN);
        let grant_revoked = ctx.plugin_meta.is_some_and(|j| {
            j["file_grant"].as_bool() == Some(false)
                || j["downloads_grant"].as_bool() == Some(false)
                || bool_field(j, "save_denied")
        });
        let plugin_offline = ctx.plugin_meta.is_some_and(|j| {
            bool_field(j, "offline") || bool_field(j, "stale")
        });

        let connection =
            if scope_denied || !ctx.project_allowed || grant_revoked {
                Connection::Denied
            } else if state.remote_connection() == Some(false) || plugin_offline
            {
                Connection::Offline
            } else {
                Connection::Connected
            };

        let raw_rows = if !ctx.project_allowed || scope_denied {
            Vec::new()
        } else {
            collect_active_rows(workspace, ctx.plugin_meta)
        };

        let rows: Vec<SaveRowState> = raw_rows
            .into_iter()
            .map(|raw| {
                let status = if let Some(entry) =
                    tracker.in_flight.values().find(|e| {
                        e.matches_row(
                            &ctx.project,
                            &host_id,
                            &raw.key,
                            raw.version,
                        )
                    }) {
                    SaveRowStatus::Saving {
                        operation_id: entry.confirm.operation_id.clone(),
                    }
                } else if let Some(outcome) = tracker.outcomes.get(
                    &outcome_key(&ctx.project, &host_id, &raw.key, raw.version),
                ) {
                    outcome.status.clone()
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
                SaveRowState {
                    key: raw.key,
                    run: raw.run,
                    path: raw.path,
                    version: raw.version,
                    status,
                    can_save,
                }
            })
            .collect();

        let pending_confirm = (connection == Connection::Connected)
            .then_some(tracker.pending_confirm.as_ref())
            .flatten()
            .filter(|s| {
                let c = &s.confirm;
                s.project == ctx.project
                    && c.host_id == host_id
                    && c.destination_label == dest_label
                    && rows.iter().any(|r| {
                        r.key == c.row_key
                            && r.run == c.run
                            && r.path == c.path
                            && r.version == c.version
                            && r.can_save
                    })
            })
            .map(|s| s.confirm.clone());

        let revision = digest((
            &ctx.project,
            &host_id,
            &host_label,
            &dest_label,
            connection,
            &rows,
            &pending_confirm,
        ));

        Some(Self {
            view: View {
                project: ctx.project,
                revision,
                host_id,
                host_label,
                destination_label: dest_label,
                connection,
                rows,
                pending_confirm,
            },
        })
    }
}
