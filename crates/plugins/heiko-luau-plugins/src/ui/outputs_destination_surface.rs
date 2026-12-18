//! Plugin-owned `outputs_destination` client surface (ADR 0089, issue #308).
//!
//! Bounded host projection, trusted save confirmation slot, and version-pinned
//! completion tracking for Outputs save destination & phone offline behavior.

use std::collections::BTreeMap;

use heiko_ui_client::operation::OperationId;
use heiko_ui_plugin::client_surface::{
    ClientActionHost,
    ClientSurface,
    ClientSurfaceHost,
    ClientSurfaceOutput,
    PluginActionFinished,
    bool_field,
    display_capped,
    non_empty_str,
    trim_non_empty,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::outputs_read_surface::{
    OutputRow,
    PLUGIN,
    SavedStatus,
    SortOrder,
    canonical_digest,
    collect_active_outputs,
    outputs_route_context,
    safe_saved_label,
    sort_rows,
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
    enum Connection {
        Connected => "connected",
        Offline => "offline",
        Denied => "denied",
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum SaveRowStatus {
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
struct SaveRowState {
    key: String,
    run: String,
    path: String,
    version: u32,
    status: SaveRowStatus,
    can_save: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct PendingSaveConfirm {
    operation_id: String,
    host_id: String,
    host_label: String,
    row_key: String,
    run: String,
    path: String,
    version: u32,
    destination_label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct View {
    project: String,
    revision: String,
    host_id: String,
    host_label: String,
    destination_label: String,
    connection: Connection,
    rows: Vec<SaveRowState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pending_confirm: Option<PendingSaveConfirm>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct SaveTarget {
    project: String,
    #[serde(flatten)]
    confirm: PendingSaveConfirm,
}

impl SaveTarget {
    fn matches_row(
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

fn read_tracker(host: &dyn ClientSurfaceHost) -> Tracker {
    host.local_ui_raw(UI_NAMESPACE, TRACKER_KEY)
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default()
}

fn write_tracker(host: &mut dyn ClientActionHost, tracker: &Tracker) {
    if let Ok(encoded) = serde_json::to_value(tracker) {
        host.local_ui_set_raw(UI_NAMESPACE, TRACKER_KEY, encoded);
    }
}

fn resolve_host_identity(
    host: &dyn ClientSurfaceHost,
    plugin_meta: Option<&Value>,
) -> (String, String) {
    let conn = host.connection();
    let meta_host_id = plugin_meta.and_then(|j| non_empty_str(j, "host_id"));
    let meta_host_label = plugin_meta.and_then(|j| {
        non_empty_str(j, "host_label").or_else(|| non_empty_str(j, "host"))
    });
    let paired_name = conn
        .paired_computer_name
        .as_deref()
        .and_then(trim_non_empty);

    if let Some(scope_host) = conn.client_scope_host {
        let label = paired_name
            .or(meta_host_label)
            .or_else(|| {
                conn.client_scope_pairing
                    .as_deref()
                    .and_then(trim_non_empty)
            })
            .unwrap_or("paired computer");
        (scope_host, display_capped(label, 80))
    } else {
        let host_id =
            meta_host_id.map(str::to_owned).unwrap_or(conn.replica_id);
        let label = paired_name.or(meta_host_label).unwrap_or("this computer");
        (host_id, display_capped(label, 80))
    }
}

fn collect_active_rows(
    host: &dyn ClientSurfaceHost,
    plugin_meta: Option<&Value>,
) -> Vec<OutputRow> {
    let mut rows = collect_active_outputs(host, plugin_meta);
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

fn capture_view(host: &dyn ClientSurfaceHost) -> Option<View> {
    let ctx = outputs_route_context(host)?;
    let tracker = read_tracker(host);
    let (host_id, host_label) =
        resolve_host_identity(host, ctx.plugin_meta.as_ref());
    let dest_label = destination_label(&host_label);

    let grant_revoked = ctx.plugin_meta.as_ref().is_some_and(|j| {
        j["file_grant"].as_bool() == Some(false)
            || j["downloads_grant"].as_bool() == Some(false)
            || bool_field(j, "save_denied")
    });
    let plugin_offline = ctx
        .plugin_meta
        .as_ref()
        .is_some_and(|j| bool_field(j, "offline") || bool_field(j, "stale"));

    let connection = if !ctx.project_allowed || grant_revoked {
        Connection::Denied
    } else if host.connection().offline || plugin_offline {
        Connection::Offline
    } else {
        Connection::Connected
    };

    let raw_rows = if !ctx.project_allowed {
        Vec::new()
    } else {
        collect_active_rows(host, ctx.plugin_meta.as_ref())
    };

    let rows: Vec<SaveRowState> = raw_rows
        .into_iter()
        .map(|raw| {
            let status =
                if let Some(entry) = tracker.in_flight.values().find(|e| {
                    e.matches_row(&ctx.project, &host_id, &raw.key, raw.version)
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

    let revision = canonical_digest((
        &ctx.project,
        &host_id,
        &host_label,
        &dest_label,
        connection,
        &rows,
        &pending_confirm,
    ));

    Some(View {
        project: ctx.project,
        revision,
        host_id,
        host_label,
        destination_label: dest_label,
        connection,
        rows,
        pending_confirm,
    })
}

#[allow(clippy::too_many_arguments)]
fn stage_outputs_save(
    host: &mut dyn ClientActionHost,
    key: String,
    run: String,
    path: String,
    version: u32,
    host_id: String,
    revision: String,
    retry: bool,
) {
    let Some(live) = capture_view(host) else {
        return;
    };
    let allowed = !live.project.is_empty()
        && !live.revision.is_empty()
        && live.revision == revision
        && live.connection == Connection::Connected
        && !live.host_id.is_empty()
        && live.host_id == host_id
        && live.pending_confirm.is_none()
        && live.rows.iter().any(|r| {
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
        let mut tracker = read_tracker(host);
        tracker.pending_confirm = Some(SaveTarget {
            project: live.project,
            confirm: PendingSaveConfirm {
                operation_id: OperationId::new().to_string(),
                host_id,
                host_label: live.host_label,
                row_key: key,
                run,
                path,
                version,
                destination_label: live.destination_label,
            },
        });
        write_tracker(host, &tracker);
    }
}

fn confirm_outputs_save(
    host: &mut dyn ClientActionHost,
    operation_id: &str,
    host_id: &str,
    key: &str,
    version: u32,
    revision: &str,
) {
    let Some(live) = capture_view(host) else {
        return;
    };
    if live.project.is_empty()
        || live.revision.is_empty()
        || live.revision != revision
    {
        return;
    }
    let Some(pending) = live.pending_confirm.as_ref() else {
        return;
    };
    let live_matches = live.connection == Connection::Connected
        && live.host_id == host_id
        && pending.operation_id == operation_id
        && pending.host_id == host_id
        && pending.row_key == key
        && pending.version == version
        && live.rows.iter().any(|r| {
            r.key == pending.row_key
                && r.run == pending.run
                && r.path == pending.path
                && r.version == pending.version
                && r.can_save
                && !matches!(r.status, SaveRowStatus::Saving { .. })
        });

    let mut tracker = read_tracker(host);
    tracker.pending_confirm = None;
    if !live_matches {
        write_tracker(host, &tracker);
        return;
    }
    let target = SaveTarget {
        project: live.project,
        confirm: pending.clone(),
    };
    let c = &target.confirm;
    let already_in_flight = tracker.in_flight.values().any(|e| {
        e.matches_row(&target.project, &c.host_id, &c.row_key, c.version)
    });
    if already_in_flight || tracker.in_flight.contains_key(&c.operation_id) {
        write_tracker(host, &tracker);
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
    write_tracker(host, &tracker);
    host.emit_plugin_act_with_request(PLUGIN, payload, Some(op_id));
}

#[allow(
    clippy::enum_variant_names,
    reason = "variant names mirror the snake_case Luau dispatch kind tags"
)]
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum OutputsDestinationDispatchEvent {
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

/// Plugin-owned `outputs_destination` client surface.
pub struct OutputsDestinationSurface;

impl ClientSurface for OutputsDestinationSurface {
    fn key(&self) -> &'static str {
        "outputs_destination"
    }

    fn dedicated_plugin_route(&self) -> bool {
        true
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        let view = capture_view(host)?;
        let json = serde_json::to_value(view).ok()?;
        Some(ClientSurfaceOutput::view_only(json))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        if !matches!(
            kind,
            "outputs_destination_request_save"
                | "outputs_destination_retry_save"
                | "outputs_destination_confirm_save"
                | "outputs_destination_cancel_confirm"
        ) {
            return false;
        }
        let Ok(event) = serde_json::from_value::<OutputsDestinationDispatchEvent>(
            payload.clone(),
        ) else {
            return false;
        };

        match event {
            OutputsDestinationDispatchEvent::OutputsDestinationRequestSave {
                key,
                run,
                path,
                version,
                host_id,
                revision,
            } => stage_outputs_save(
                host, key, run, path, version, host_id, revision, false,
            ),
            OutputsDestinationDispatchEvent::OutputsDestinationRetrySave {
                key,
                run,
                path,
                version,
                host_id,
                revision,
            } => stage_outputs_save(
                host, key, run, path, version, host_id, revision, true,
            ),
            OutputsDestinationDispatchEvent::OutputsDestinationConfirmSave {
                operation_id,
                host_id,
                key,
                version,
                revision,
            } => confirm_outputs_save(
                host,
                &operation_id,
                &host_id,
                &key,
                version,
                &revision,
            ),
            OutputsDestinationDispatchEvent::OutputsDestinationCancelConfirm {
                key,
                version,
                revision,
            } => {
                if let Some(live) = capture_view(host)
                    && !live.project.is_empty()
                    && !live.revision.is_empty()
                    && live.revision == revision
                    && live
                        .pending_confirm
                        .as_ref()
                        .is_some_and(|c| c.row_key == key && c.version == version)
                {
                    let mut tracker = read_tracker(host);
                    tracker.pending_confirm = None;
                    write_tracker(host, &tracker);
                }
            }
        }

        true
    }

    fn on_plugin_action_finished(
        &self,
        event: &PluginActionFinished,
        host: &mut dyn ClientActionHost,
    ) {
        if event.plugin != PLUGIN || event.request.is_empty() {
            return;
        }
        let mut tracker = read_tracker(host);
        let Some(in_flight) = tracker.in_flight.remove(&event.request) else {
            return;
        };
        let c = &in_flight.confirm;

        let plugin_meta = host
            .project_row(&in_flight.project)
            .and_then(|row| row.plugins.get(PLUGIN).cloned());
        let (live_host_id, _) =
            resolve_host_identity(host, plugin_meta.as_ref());
        let version_still_current = live_host_id == c.host_id
            && collect_active_rows(host, plugin_meta.as_ref())
                .iter()
                .any(|row| row.key == c.row_key && row.version == c.version);

        if !version_still_current {
            write_tracker(host, &tracker);
            return;
        }

        let status = match event.error.as_deref().and_then(trim_non_empty) {
            None => SaveRowStatus::Saved {
                label: safe_saved_label(&c.path)
                    .unwrap_or_else(|| "~/Downloads/output".to_owned()),
                host_label: c.host_label.clone(),
                version: c.version,
            },
            Some(message) if is_uncertain_outcome(message) => {
                SaveRowStatus::NeedsReview {
                    operation_id: c.operation_id.clone(),
                    message: display_capped(message, 240),
                }
            }
            Some(message) => SaveRowStatus::Failed {
                message: display_capped(message, 240),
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
        write_tracker(host, &tracker);
    }
}
