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
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{Type, sp, text_style},
};
use heiko_ui_state::{
    pairing::ClientScope,
    route::Route,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use rune::{El, TextEdit, col, edit_access, row, text, text_input};
use serde_json::{Value, json};

use super::{ContentFrame, canonical_digest as digest, display_capped};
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
struct EntryScope {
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

struct KeyEntrySession {
    scope: EntryScope,
    ticket: MountId,
    field_key: String,
    error: Option<String>,
}

/// Per-root trusted key-entry state. Never serialized into Luau props, plans,
/// snapshots, or synced CRDT fields.
#[derive(Default)]
pub(super) struct KeyEntryState {
    session: Option<KeyEntrySession>,
}

impl KeyEntryState {
    fn is_active_for(&self, scope: &EntryScope) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| &session.scope == scope)
    }

    fn matches_ticket(&self, state: &RuneShellState, ticket: MountId) -> bool {
        self.session.as_ref().is_some_and(|session| {
            session.ticket == ticket && session.scope.matches(state)
        })
    }

    pub(super) fn reconcile(&mut self, state: &mut RuneShellState) {
        let stale_key = self.session.as_ref().and_then(|session| {
            (!session.scope.matches(state)).then(|| session.field_key.clone())
        });
        if let Some(field_key) = stale_key {
            wipe_key_input(state, &field_key);
            self.session = None;
        }
    }

    pub(super) fn clear(&mut self, state: &mut RuneShellState) {
        if let Some(session) = self.session.take() {
            wipe_key_input(state, &session.field_key);
        }
    }

    fn open(&mut self, state: &mut RuneShellState, scope: EntryScope) -> bool {
        self.clear(state);
        let Ok(ticket) = MountId::allocate() else {
            return false;
        };
        let field_key = format!("{KEY_INPUT_PREFIX}{ticket:?}");
        wipe_key_input(state, &field_key);
        self.session = Some(KeyEntrySession {
            scope,
            ticket,
            field_key,
            error: None,
        });
        true
    }
}

struct ParsedData {
    status: KeyStatus,
    stats_line: Option<String>,
}

pub(super) struct Index {
    view: View,
    scope: EntryScope,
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
                state.pending_workspace_events.push(
                    WorkspaceEvent::PluginAct {
                        plugin: PLUGIN_NAME.into(),
                        action: json!({
                            "do": "key",
                            "key": Value::Null,
                        }),
                        asker: None,
                        setup_scope: None,
                        request: None,
                    },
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
        let session = guard.session.as_ref()?;
        if !session.scope.matches(state) {
            return None;
        }
        (
            session.ticket,
            session.field_key.clone(),
            session.error.clone(),
        )
    };

    let fallback = TextEdit::new("").secure();
    let edit_ref = state.plugin_inputs.get(&field_key).unwrap_or(&fallback);
    let edit_state = Arc::clone(entry_state);
    let edit_field_key = field_key.clone();
    let submit_state = Arc::clone(entry_state);
    let save_state = Arc::clone(entry_state);
    let cancel_state = Arc::clone(entry_state);
    let theme = frame.theme;

    let field = text_input(edit_ref, text_style(Type::BODY))
        .key("decide-key-input")
        .label("TypeSafe key")
        .color(theme.text)
        .placeholder("TypeSafe key, then Enter", theme.dim)
        .single_line()
        .max_len(MAX_KEY_BYTES)
        .w_full()
        .min_w(0.)
        .on_edit(edit_access(move |s: &mut RuneShellState| {
            let active = edit_state
                .lock()
                .expect("decide key entry state")
                .matches_ticket(s, ticket);
            if !active {
                wipe_key_input(s, &edit_field_key);
                return s.client_editors.ignore();
            }
            s.plugin_inputs
                .entry(edit_field_key.clone())
                .or_insert_with(|| TextEdit::new("").secure())
        }))
        .on_submit(move |s: &mut RuneShellState, _| {
            confirm_key(s, &submit_state, ticket);
        });

    let actions = row().gap(sp(2.)).children([
        pieces::btn("Save key", BtnKind::Primary, BtnSize::Small, theme)
            .key("decide-key-save")
            .on_press(move |s: &mut RuneShellState| {
                confirm_key(s, &save_state, ticket);
            }),
        pieces::btn("Cancel", BtnKind::Secondary, BtnSize::Small, theme)
            .key("decide-key-cancel")
            .on_press(move |s: &mut RuneShellState| {
                cancel_key(s, &cancel_state, ticket);
            }),
    ]);

    let mut body = col()
        .key("decide-key-entry-slot")
        .w_full()
        .min_w(0.)
        .gap(sp(2.))
        .child(field);
    if let Some(message) = error {
        body = body.child(
            text(message)
                .font(text_style(Type::CAPTION))
                .color(theme.red),
        );
    }
    Some(body.child(actions))
}

fn confirm_key(
    state: &mut RuneShellState,
    entry_state: &Arc<Mutex<KeyEntryState>>,
    ticket: MountId,
) {
    let field_key = {
        let mut guard = entry_state.lock().expect("decide key entry state");
        let Some(session) = guard.session.as_ref() else {
            return;
        };
        if session.ticket != ticket {
            return;
        }
        let field_key = session.field_key.clone();
        if !session.scope.matches(state) {
            guard.session = None;
            drop(guard);
            wipe_key_input(state, &field_key);
            return;
        }
        field_key
    };

    let submitted = state
        .plugin_inputs
        .remove(&field_key)
        .map(|edit| edit.text.clone())
        .unwrap_or_default();

    let Some(valid_key) = validate_key(&submitted) else {
        let mut guard = entry_state.lock().expect("decide key entry state");
        if let Some(session) = guard.session.as_mut()
            && session.ticket == ticket
        {
            session.error = Some(INVALID_KEY_ERROR.to_owned());
        }
        return;
    };

    {
        let mut guard = entry_state.lock().expect("decide key entry state");
        if guard
            .session
            .as_ref()
            .is_some_and(|session| session.ticket == ticket)
        {
            guard.session = None;
        }
    }

    state
        .pending_workspace_events
        .push(WorkspaceEvent::PluginAct {
            plugin: PLUGIN_NAME.into(),
            action: json!({
                "do": "key",
                "key": valid_key,
            }),
            asker: None,
            setup_scope: None,
            request: None,
        });
}

fn cancel_key(
    state: &mut RuneShellState,
    entry_state: &Arc<Mutex<KeyEntryState>>,
    ticket: MountId,
) {
    let field_key = {
        let mut guard = entry_state.lock().expect("decide key entry state");
        if !guard
            .session
            .as_ref()
            .is_some_and(|session| session.ticket == ticket)
        {
            return;
        }
        guard.session.take().map(|session| session.field_key)
    };
    if let Some(field_key) = field_key {
        wipe_key_input(state, &field_key);
    }
}

fn wipe_key_input(state: &mut RuneShellState, field_key: &str) {
    if let Some(edit) = state.plugin_inputs.get_mut(field_key) {
        edit.clear();
    }
    state.plugin_inputs.remove(field_key);
    state.synced_plugin_inputs.remove(field_key);
}

fn validate_key(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_KEY_BYTES
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    Some(trimmed)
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
    !state.phone_preview
        && !cfg!(any(target_os = "android", target_os = "ios"))
        && state.remote_page_connection().is_none()
        && state.client_scope.is_none()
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
    let Some(value) = workspace
        .synced
        .catalog
        .plugin_data
        .get(PLUGIN_NAME)
        .map(|entry| entry.json())
    else {
        return ParsedData {
            status: KeyStatus::Unreadable,
            stats_line: None,
        };
    };
    let Some(object) = value.as_object() else {
        return ParsedData {
            status: KeyStatus::Unreadable,
            stats_line: None,
        };
    };
    let Some(keyed) = object.get("keyed").and_then(Value::as_bool) else {
        return ParsedData {
            status: KeyStatus::Unreadable,
            stats_line: None,
        };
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
            None => {
                return ParsedData {
                    status: KeyStatus::Unreadable,
                    stats_line: None,
                };
            }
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
