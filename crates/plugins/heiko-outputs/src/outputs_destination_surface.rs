//! Plugin-owned `outputs_destination` client surface (ADR 0089, issue #308).
//!
//! Bounded host projection, save confirmation, and version-pinned
//! completion tracking for Outputs save destination & phone offline behavior.

use std::collections::BTreeMap;

use heiko_luau_plugins::Act;
use heiko_ui_client::operation::OperationId;
use heiko_ui_plugin::{
    OwnerId,
    client_surface::{
        ClientActionHost,
        ClientSurface,
        ClientSurfaceExt,
        ClientSurfaceHost,
        ClientSurfaceOutput,
        MAX_ERROR_BYTES,
        PluginActionFinished,
        bool_field,
        display_capped,
        non_empty_str,
        trim_non_empty,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::outputs_read_surface::{
    LUAU_HOST,
    MAX_OUTPUTS,
    OutputRow,
    PLUGIN,
    SavedStatus,
    SortOrder,
    canonical_digest,
    collect_active_outputs,
    outputs_route_context,
    sort_rows,
};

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
struct Destination {
    owner: OwnerId,
    host_id: String,
    host_label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct FileVersion {
    run: String,
    path: String,
    version: std::num::NonZeroU32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct SaveTarget {
    destination: Destination,
    #[serde(flatten)]
    file: FileVersion,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Approval {
    operation_id: OperationId,
    #[serde(flatten)]
    target: SaveTarget,
}

#[derive(Debug, Serialize, Deserialize)]
struct Attempt {
    target: SaveTarget,
    state: AttemptState,
}

#[derive(Debug, Serialize, Deserialize)]
enum AttemptState {
    Saving,
    NeedsReview(String),
}

#[derive(Default, Debug, Serialize, Deserialize)]
struct Tracker {
    pending: Option<Approval>,
    attempts: BTreeMap<OperationId, Attempt>,
}

impl Tracker {
    fn submit(&mut self, approval: Approval, host: &mut dyn ClientActionHost) {
        let Approval {
            operation_id,
            target,
        } = approval;
        let payload = json!(Act::PageAction {
            plugin: PLUGIN.into(),
            scope: target.destination.owner.into(),
            action: "save".into(),
            args: json!(target.file),
        });
        self.pending = None;
        self.attempts.retain(|_, old| old.target != target);
        self.attempts.insert(
            operation_id,
            Attempt {
                target,
                state: AttemptState::Saving,
            },
        );
        host.emit_plugin_act_with_request(
            LUAU_HOST,
            payload,
            Some(operation_id.to_string()),
        );
    }

    // Only a stored receipt knows the name chosen when a file already
    // existed. An acknowledgement clears local progress and nothing else.
    fn finish(&mut self, id: OperationId, error: Option<&str>) -> bool {
        let Some(attempt) = self.attempts.get_mut(&id) else {
            return false;
        };
        if !matches!(attempt.state, AttemptState::Saving) {
            return false;
        }
        match error {
            None => {
                self.attempts.remove(&id);
            }
            Some(error) => {
                attempt.state = AttemptState::NeedsReview(display_capped(
                    error,
                    MAX_ERROR_BYTES,
                ))
            }
        }
        true
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum SaveRowStatus {
    Idle,
    Saving,
    Saved { label: String },
    NeedsReview { message: String },
}

#[derive(Debug, Serialize)]
struct SaveRow {
    key: String,
    #[serde(flatten)]
    file: FileVersion,
    status: SaveRowStatus,
}

impl SaveRow {
    fn from_output(
        raw: OutputRow,
        destination: &Destination,
        tracker: &Tracker,
    ) -> Self {
        let file = FileVersion {
            run: raw.run,
            path: raw.path,
            version: raw.version,
        };
        let attempt = tracker.attempts.values().find(|a| {
            a.target.destination == *destination && a.target.file == file
        });
        let status = match attempt.map(|a| &a.state) {
            Some(AttemptState::Saving) => SaveRowStatus::Saving,
            Some(AttemptState::NeedsReview(message)) => {
                SaveRowStatus::NeedsReview {
                    message: message.clone(),
                }
            }
            None => match raw.saved {
                SavedStatus::Saved { label } => SaveRowStatus::Saved { label },
                SavedStatus::Unsaved => SaveRowStatus::Idle,
            },
        };
        Self {
            key: raw.key,
            file,
            status,
        }
    }

    fn available(&self) -> bool {
        !matches!(self.status, SaveRowStatus::Saving)
    }
}

#[derive(Serialize)]
struct View {
    #[serde(flatten)]
    destination: Destination,
    destination_label: String,
    revision: String,
    connection: Connection,
    rows: Vec<SaveRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pending_confirm: Option<Approval>,
}
fn read_tracker(host: &dyn ClientSurfaceHost) -> Tracker {
    host.local_ui(UI_NAMESPACE, TRACKER_KEY)
}

fn write_tracker(host: &mut dyn ClientActionHost, tracker: &Tracker) {
    host.save_local_ui(UI_NAMESPACE, TRACKER_KEY, tracker);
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
    rows.truncate(MAX_OUTPUTS);
    rows
}

fn capture_view(
    host: &dyn ClientSurfaceHost,
    tracker: &Tracker,
) -> Option<View> {
    let ctx = outputs_route_context(host)?;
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

    let connection = if ctx.plugin_meta.is_none() || grant_revoked {
        Connection::Denied
    } else if host.connection().offline || plugin_offline {
        Connection::Offline
    } else {
        Connection::Connected
    };

    let raw_rows = if ctx.plugin_meta.is_none() {
        Vec::new()
    } else {
        collect_active_rows(host, ctx.plugin_meta.as_ref())
    };

    let destination = Destination {
        owner: ctx.owner,
        host_id,
        host_label,
    };
    let rows: Vec<_> = raw_rows
        .into_iter()
        .map(|raw| SaveRow::from_output(raw, &destination, tracker))
        .collect();
    let pending_confirm = tracker
        .pending
        .as_ref()
        .filter(|pending| {
            connection == Connection::Connected
                && pending.target.destination == destination
                && rows.iter().any(|row| {
                    row.available() && row.file == pending.target.file
                })
        })
        .cloned();
    let revision =
        canonical_digest((&destination, connection, &rows, &pending_confirm));
    Some(View {
        destination,
        destination_label: dest_label,
        revision,
        connection,
        rows,
        pending_confirm,
    })
}

#[derive(Deserialize)]
struct Event {
    revision: String,
    #[serde(flatten)]
    command: Command,
}

#[derive(Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
enum Command {
    #[serde(rename = "outputs_destination_request_save")]
    Request { key: String },
    #[serde(rename = "outputs_destination_confirm_save")]
    Confirm { operation_id: OperationId },
    #[serde(rename = "outputs_destination_cancel_confirm")]
    Cancel { operation_id: OperationId },
}

fn apply(host: &mut dyn ClientActionHost, event: Event) {
    let mut tracker = read_tracker(host);
    let Some(view) = capture_view(host, &tracker) else {
        return;
    };
    if view.connection != Connection::Connected
        || view.revision != event.revision
    {
        return;
    }
    match (view.pending_confirm, event.command) {
        (None, Command::Request { key }) => {
            let Some(row) = view
                .rows
                .into_iter()
                .find(|row| row.key == key && row.available())
            else {
                return;
            };
            tracker.pending = Some(Approval {
                operation_id: OperationId::new(),
                target: SaveTarget {
                    destination: view.destination,
                    file: row.file,
                },
            });
        }
        (Some(pending), Command::Confirm { operation_id })
            if pending.operation_id == operation_id =>
        {
            tracker.submit(pending, host)
        }
        (Some(pending), Command::Cancel { operation_id })
            if pending.operation_id == operation_id =>
        {
            tracker.pending = None
        }
        _ => return,
    }
    write_tracker(host, &tracker);
}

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
        let view = capture_view(host, &read_tracker(host))?;
        let json = serde_json::to_value(view).ok()?;
        Some(ClientSurfaceOutput::view_only(json))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        if !kind.starts_with("outputs_destination_") {
            return false;
        }
        let Ok(event) = Event::deserialize(payload) else {
            return false;
        };
        apply(host, event);
        true
    }

    fn on_plugin_action_finished(
        &self,
        event: &PluginActionFinished,
        host: &mut dyn ClientActionHost,
    ) {
        if event.plugin != LUAU_HOST {
            return;
        }
        let Ok(id) = event.request.parse() else {
            return;
        };
        let mut tracker = read_tracker(host);
        if tracker.finish(id, event.error.as_deref()) {
            write_tracker(host, &tracker);
        }
    }
}
