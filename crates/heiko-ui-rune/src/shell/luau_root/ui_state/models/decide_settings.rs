//! Decision service key page and safe usage summary projection, action
//! handling, and trusted native key-entry slot.

use std::sync::{Arc, Mutex};

use heiko_ui_client::binding::MountId;
use heiko_ui_plugin::client_surface::{str_field, u64_field};
use heiko_ui_state::{
    pairing::ClientScope,
    route::Route,
    workspace::headless::HeadlessWorkspace,
};
use rune::El;
use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    RuneShellState,
    shell::luau_root::{
        ContentFrame,
        canonical_digest as digest,
        display_capped,
        plugin_helpers::{
            catalog_plugin_data_raw,
            emit_plugin_act,
            is_desktop_local,
        },
        secret_slot::{
            SecretEntryState,
            SecretFieldSpec,
            SecretScope,
            SecretSlotSpec,
            draw_secret_entry_slot,
            take_and_wipe_input,
            validate_no_whitespace_or_control,
        },
    },
};

pub(crate) const PLUGIN_NAME: &str = "heiko-decide";
pub(crate) const KEY_PAGE: &str = "key";
pub(crate) const SLOT: &str = "native/decide-key-entry";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Placement {
    Models,
    KeyPage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum KeyStatus {
    Unconfigured,
    Configured,
    Unreadable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct View {
    pub(crate) placement: Placement,
    pub(crate) status: KeyStatus,
    pub(crate) summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) stats_line: Option<String>,
    pub(crate) can_enter_key: bool,
    pub(crate) can_forget: bool,
    pub(crate) has_key_slot: bool,
}

const MAX_KEY_BYTES: usize = 4096;
const KEY_INPUT_PREFIX: &str = "__heiko-decide-key-entry-";
const INVALID_KEY_ERROR: &str =
    "Enter a valid TypeSafe key without spaces or control characters.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EntryScope {
    route: Route,
    project: Option<String>,
    peer: Option<ClientScope>,
    status_revision: String,
}

impl EntryScope {
    fn capture_with(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
        placement: Placement,
        parsed: &ParsedData,
        manageable: bool,
    ) -> Self {
        let params = match workspace.route() {
            Route::Plugin { params, .. } => Some(params),
            _ => None,
        };
        Self {
            route: workspace.route().clone(),
            project: workspace.active_project_id().map(|id| id.0),
            peer: state.client_scope.clone(),
            status_revision: digest((
                placement,
                parsed.status,
                parsed.stats_line.as_deref(),
                manageable,
                params,
            )),
        }
    }
}

impl SecretScope for EntryScope {
    fn matches(&self, state: &RuneShellState) -> bool {
        is_desktop_local(state, true)
            && state.with_workspace(|workspace| {
                let Some(placement) = placement_for(workspace.route()) else {
                    return false;
                };
                let parsed = parse_plugin_data(workspace);
                parsed.status == KeyStatus::Unconfigured
                    && Self::capture_with(
                        state, workspace, placement, &parsed, true,
                    ) == *self
            })
    }
}

/// Per-root trusted key-entry state. Never serialized into Luau props, plans,
/// snapshots, or synced CRDT fields.
pub(crate) type KeyEntryState = SecretEntryState<EntryScope, ()>;

pub(crate) fn open_entry(
    entry: &mut KeyEntryState,
    state: &mut RuneShellState,
    scope: EntryScope,
) -> bool {
    entry.open(state, scope, (), &[KEY_INPUT_PREFIX]).is_some()
}

struct ParsedData {
    status: KeyStatus,
    stats_line: Option<String>,
}

pub(crate) struct Index {
    pub(crate) view: View,
    pub(crate) scope: EntryScope,
}

impl Index {
    pub(crate) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
        entry_state: Option<&Arc<Mutex<KeyEntryState>>>,
    ) -> Option<Self> {
        let placement = placement_for(workspace.route())?;
        let parsed = parse_plugin_data(workspace);
        let manageable = is_desktop_local(state, true);
        let scope = EntryScope::capture_with(
            state, workspace, placement, &parsed, manageable,
        );
        let can_enter_key =
            manageable && parsed.status == KeyStatus::Unconfigured;
        let can_forget = manageable && parsed.status == KeyStatus::Configured;
        let has_key_slot = can_enter_key
            && entry_state.is_some_and(|slot| {
                slot.lock()
                    .expect("decide key entry state")
                    .is_active_for(&scope)
            });
        let summary = match parsed.status {
            KeyStatus::Configured => {
                "Picks efforts on auto, prunes the context, \
                 checks each repository's rules and /goal"
            }
            KeyStatus::Unconfigured => {
                "Without it, efforts on auto are the \
                 model's, and rules and goals are not checked"
            }
            KeyStatus::Unreadable => {
                "TypeSafe key status could not be read. Key \
                 changes are disabled until status recovers."
            }
        }
        .to_owned();
        Some(Self {
            view: View {
                placement,
                status: parsed.status,
                summary,
                stats_line: parsed.stats_line,
                can_enter_key,
                can_forget,
                has_key_slot,
            },
            scope,
        })
    }
}

pub(crate) fn draw(
    state: &RuneShellState,
    frame: &ContentFrame<'_>,
    entry_state: &Arc<Mutex<KeyEntryState>>,
) -> Option<El> {
    if !is_desktop_local(state, true) {
        return None;
    }
    let (ticket, field_key, error) = entry_state
        .lock()
        .expect("decide key entry state")
        .active_session(state, |s| {
            (s.ticket, s.field_keys[0].clone(), s.error.clone())
        })?;

    let save_state = Arc::clone(entry_state);
    Some(draw_secret_entry_slot(
        state,
        frame.theme,
        entry_state,
        ticket,
        SecretSlotSpec {
            slot_key: "decide-key-entry-slot",
            caption: None,
            fields: vec![SecretFieldSpec {
                field_key,
                dom_key: "decide-key-input",
                label: "TypeSafe key",
                placeholder: "TypeSafe key, then Enter",
                max_len: MAX_KEY_BYTES,
                secure: true,
                submit_on_enter: true,
            }],
            error,
            confirm_label: "Save key",
            confirm_key: "decide-key-save",
            cancel_key: "decide-key-cancel",
        },
        move |s| confirm_key(s, &save_state, ticket),
    ))
}

fn confirm_key(
    state: &mut RuneShellState,
    entry_state: &Arc<Mutex<KeyEntryState>>,
    ticket: MountId,
) {
    let Some(field_key) = entry_state
        .lock()
        .expect("decide key entry state")
        .verify_ticket(state, ticket, |s| s.field_keys[0].clone())
    else {
        return;
    };

    let submitted = take_and_wipe_input(state, &field_key);
    let Some(valid_key) =
        validate_no_whitespace_or_control(&submitted, MAX_KEY_BYTES)
            .map(str::to_owned)
    else {
        entry_state
            .lock()
            .expect("decide key entry state")
            .with_ticket_mut(ticket, |s| {
                s.error = Some(INVALID_KEY_ERROR.to_owned());
            });
        return;
    };

    let _ = entry_state
        .lock()
        .expect("decide key entry state")
        .take_ticket(ticket);

    emit_plugin_act(
        state,
        PLUGIN_NAME,
        json!({ "do": "key", "key": valid_key }),
    );
}

fn placement_for(route: &Route) -> Option<Placement> {
    match route {
        Route::Models => Some(Placement::Models),
        Route::Plugin { plugin, page, .. }
            if plugin == PLUGIN_NAME && page == KEY_PAGE =>
        {
            Some(Placement::KeyPage)
        }
        _ => None,
    }
}

/// Strictly parses `plugin_data["heiko-decide"]`. Missing or malformed payloads
/// map to `KeyStatus::Unreadable`, never guessing unconfigured or auto-replacing.
fn parse_plugin_data(workspace: &HeadlessWorkspace) -> ParsedData {
    let unreadable = ParsedData {
        status: KeyStatus::Unreadable,
        stats_line: None,
    };
    let Some(object) = catalog_plugin_data_raw(workspace, PLUGIN_NAME)
        .and_then(Value::as_object)
    else {
        return unreadable;
    };
    let Some(keyed) = object.get("keyed").and_then(Value::as_bool) else {
        return unreadable;
    };
    if !keyed {
        return ParsedData {
            status: KeyStatus::Unconfigured,
            stats_line: None,
        };
    }
    let stats_line = match object.get("stats") {
        None | Some(Value::Null) => None,
        Some(stats_val) => match format_stats_line(stats_val) {
            Some(line) => Some(line),
            None => return unreadable,
        },
    };
    ParsedData {
        status: KeyStatus::Configured,
        stats_line,
    }
}

fn format_stats_line(value: &Value) -> Option<String> {
    let model = display_capped(str_field(value, "model")?, 80);
    if model.trim().is_empty() {
        return None;
    }
    let requests = u64_field(value, "requests")?;
    let input_tokens = u64_field(value, "input_tokens")?;
    let latency_p50_ms = u64_field(value, "latency_p50_ms")?;
    let failed = u64_field(value, "failed").unwrap_or(0);
    let mut line = format!(
        "{model} · {requests} requests · {input_tokens} input tokens · p50 {latency_p50_ms} ms"
    );
    if failed > 0 {
        line.push_str(&format!(" · {failed} failed"));
    }
    Some(line)
}
