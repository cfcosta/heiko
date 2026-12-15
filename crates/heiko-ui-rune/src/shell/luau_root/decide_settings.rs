//! Decision service key page and safe usage summary projection, action
//! handling, and trusted native key-entry slot.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use heiko_ui_client::{
    binding::MountId,
    decide_settings::{
        Action,
        Binding,
        KEY_PAGE,
        KEY_SLOT,
        KeyStatus,
        PLUGIN_NAME,
        Placement,
        View,
    },
};
use heiko_ui_state::{
    pairing::ClientScope,
    route::Route,
    workspace::headless::HeadlessWorkspace,
};
use rune::El;
use serde_json::{Value, json};

use super::{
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
        SecretSlotSpec,
        draw_secret_entry_slot,
        take_and_wipe_input,
        validate_no_whitespace_or_control,
    },
};
use crate::RuneShellState;

pub(super) const SLOT: &str = KEY_SLOT;
const MAX_KEY_BYTES: usize = 4096;
const KEY_INPUT_PREFIX: &str = "__heiko-decide-key-entry-";

const SUMMARY_CONFIGURED: &str = "Picks efforts on auto, prunes the context, \
    checks each repository's rules and /goal";
const SUMMARY_UNCONFIGURED: &str = "Without it, efforts on auto are the \
    model's, and rules and goals are not checked";
const SUMMARY_UNREADABLE: &str = "TypeSafe key status could not be read. Key \
    changes are disabled until status recovers.";
const INVALID_KEY_ERROR: &str =
    "Enter a valid TypeSafe key without spaces or control characters.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct EntryScope {
    route: Route,
    project: Option<String>,
    peer: Option<ClientScope>,
    status_revision: String,
}

impl EntryScope {
    fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
    ) -> Option<Self> {
        let placement = placement_for(workspace.route())?;
        let parsed = parse_plugin_data(workspace);
        let manageable = can_manage_key(state);
        Some(Self {
            route: workspace.route().clone(),
            project: workspace.active_project_id().map(|id| id.0),
            peer: state.client_scope.clone(),
            status_revision: status_revision(
                placement,
                parsed.status,
                parsed.stats_line.as_deref(),
                manageable,
                route_params(workspace.route()),
            ),
        })
    }

    fn matches(&self, state: &RuneShellState) -> bool {
        can_manage_key(state)
            && state.with_workspace(|workspace| {
                let Some(current) = Self::capture(state, workspace) else {
                    return false;
                };
                &current == self
                    && parse_plugin_data(workspace).status
                        == KeyStatus::Unconfigured
            })
    }
}

/// Per-root trusted key-entry state. Never serialized into Luau props, plans,
/// snapshots, or synced CRDT fields.
#[derive(Default)]
pub(crate) struct KeyEntryState {
    inner: SecretEntryState<EntryScope, ()>,
}

impl KeyEntryState {
    pub(super) fn reconcile(&mut self, state: &mut RuneShellState) {
        self.inner.reconcile(state, EntryScope::matches);
    }

    pub(super) fn clear(&mut self, state: &mut RuneShellState) {
        self.inner.clear(state);
    }

    pub(super) fn open(
        &mut self,
        state: &mut RuneShellState,
        scope: EntryScope,
    ) -> bool {
        self.inner
            .open(state, scope, (), &[KEY_INPUT_PREFIX])
            .is_some()
    }
}

struct ParsedData {
    status: KeyStatus,
    stats_line: Option<String>,
}

pub(super) struct Index {
    pub(super) view: View,
    pub(super) scope: EntryScope,
}

impl Index {
    pub(super) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
        entry_state: Option<&Arc<Mutex<KeyEntryState>>>,
    ) -> Option<Self> {
        let placement = placement_for(workspace.route())?;
        let parsed = parse_plugin_data(workspace);
        let manageable = can_manage_key(state);
        let scope = EntryScope {
            route: workspace.route().clone(),
            project: workspace.active_project_id().map(|id| id.0),
            peer: state.client_scope.clone(),
            status_revision: status_revision(
                placement,
                parsed.status,
                parsed.stats_line.as_deref(),
                manageable,
                route_params(workspace.route()),
            ),
        };
        let can_enter_key =
            manageable && parsed.status == KeyStatus::Unconfigured;
        let can_forget = manageable && parsed.status == KeyStatus::Configured;
        let has_key_slot = can_enter_key
            && entry_state.is_some_and(|slot| {
                slot.lock()
                    .expect("decide key entry state")
                    .inner
                    .is_active_for(&scope)
            });
        let revision = digest((
            &scope.status_revision,
            can_enter_key,
            can_forget,
            has_key_slot,
        ));
        let summary = match parsed.status {
            KeyStatus::Configured => SUMMARY_CONFIGURED,
            KeyStatus::Unconfigured => SUMMARY_UNCONFIGURED,
            KeyStatus::Unreadable => SUMMARY_UNREADABLE,
        }
        .to_owned();
        let view = View {
            revision,
            placement,
            status: parsed.status,
            summary,
            stats_line: parsed.stats_line,
            can_enter_key,
            can_forget,
            has_key_slot,
        };
        Some(Self { view, scope })
    }

    pub(super) fn view(&self) -> View {
        self.view.clone()
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(
        self,
        state: &mut RuneShellState,
        binding: &Binding,
        entry_state: &Arc<Mutex<KeyEntryState>>,
    ) {
        if !self.admits(binding) {
            return;
        }
        match binding.action {
            Action::OpenKeyPage {} => {
                entry_state
                    .lock()
                    .expect("decide key entry state")
                    .clear(state);
                state.navigate_workspace(Route::Plugin {
                    plugin: PLUGIN_NAME.into(),
                    page: KEY_PAGE.into(),
                    params: BTreeMap::new(),
                });
            }
            Action::RequestEntry {} => {
                if !can_manage_key(state)
                    || self.view.status != KeyStatus::Unconfigured
                {
                    return;
                }
                entry_state
                    .lock()
                    .expect("decide key entry state")
                    .open(state, self.scope);
            }
            Action::Forget {} => {
                if !can_manage_key(state)
                    || self.view.status != KeyStatus::Configured
                {
                    return;
                }
                entry_state
                    .lock()
                    .expect("decide key entry state")
                    .clear(state);
                emit_plugin_act(
                    state,
                    PLUGIN_NAME,
                    json!({ "do": "key", "key": Value::Null }),
                );
            }
        }
    }
}

pub(super) fn draw(
    state: &RuneShellState,
    frame: &ContentFrame<'_>,
    entry_state: &Arc<Mutex<KeyEntryState>>,
) -> Option<El> {
    if !can_manage_key(state) {
        return None;
    }
    let (ticket, field_key, error) = {
        let guard = entry_state.lock().expect("decide key entry state");
        let session = guard.inner.session()?;
        if !session.scope.matches(state) {
            return None;
        }
        (
            session.ticket,
            session.field_keys[0].clone(),
            session.error.clone(),
        )
    };

    let active_state = Arc::clone(entry_state);
    let save_state = Arc::clone(entry_state);
    let cancel_state = Arc::clone(entry_state);

    Some(draw_secret_entry_slot(
        state,
        frame.theme,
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
            error: error.as_deref(),
            confirm_label: "Save key",
            confirm_key: "decide-key-save",
            cancel_key: "decide-key-cancel",
        },
        move |s| {
            active_state
                .lock()
                .expect("decide key entry state")
                .inner
                .matches_ticket(s, ticket, EntryScope::matches)
        },
        move |s| confirm_key(s, &save_state, ticket),
        move |s| {
            cancel_state
                .lock()
                .expect("decide key entry state")
                .inner
                .cancel_ticket(s, ticket);
        },
    ))
}

fn confirm_key(
    state: &mut RuneShellState,
    entry_state: &Arc<Mutex<KeyEntryState>>,
    ticket: MountId,
) {
    let field_key = {
        let mut guard = entry_state.lock().expect("decide key entry state");
        let field_key = {
            let Some(session) = guard.inner.session() else {
                return;
            };
            if session.ticket != ticket {
                return;
            }
            session
                .scope
                .matches(state)
                .then(|| session.field_keys[0].clone())
        };
        let Some(field_key) = field_key else {
            guard.clear(state);
            return;
        };
        field_key
    };

    let submitted = take_and_wipe_input(state, &field_key);

    let Some(valid_key) =
        validate_no_whitespace_or_control(&submitted, MAX_KEY_BYTES)
            .map(str::to_owned)
    else {
        entry_state
            .lock()
            .expect("decide key entry state")
            .inner
            .set_error(ticket, INVALID_KEY_ERROR.to_owned());
        return;
    };

    let _ = entry_state
        .lock()
        .expect("decide key entry state")
        .inner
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

fn route_params(route: &Route) -> Option<&BTreeMap<String, String>> {
    match route {
        Route::Plugin { params, .. } => Some(params),
        _ => None,
    }
}

fn can_manage_key(state: &RuneShellState) -> bool {
    is_desktop_local(state, true)
}

fn status_revision(
    placement: Placement,
    status: KeyStatus,
    stats_line: Option<&str>,
    manageable: bool,
    params: Option<&BTreeMap<String, String>>,
) -> String {
    digest((placement, status, stats_line, manageable, params))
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
    let obj = value.as_object()?;
    let model = display_capped(obj.get("model")?.as_str()?, 80);
    if model.trim().is_empty() {
        return None;
    }
    let requests = obj.get("requests")?.as_u64()?;
    let input_tokens = obj.get("input_tokens")?.as_u64()?;
    let latency_p50_ms = obj.get("latency_p50_ms")?.as_u64()?;
    let failed = obj.get("failed").and_then(Value::as_u64).unwrap_or(0);
    let mut line = format!(
        "{model} · {requests} requests · {input_tokens} input tokens · p50 {latency_p50_ms} ms"
    );
    if failed > 0 {
        line.push_str(&format!(" · {failed} failed"));
    }
    Some(line)
}
