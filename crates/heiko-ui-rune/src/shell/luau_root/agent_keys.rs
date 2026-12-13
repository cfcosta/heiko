//! Agent Keys page and inspector preview projection, action handling, and
//! trusted native secret-entry slot (#364).
//!
//! Mirrors `decide_settings.rs`: secret values are entered only inside the
//! host-owned [`SLOT`] native widget, wiped on cancel/switch/reconcile, and
//! dispatched directly to `heiko-agents` as `Act::SetSecret` /
//! `Act::RemoveSecret` without ever entering Luau props, synced drafts,
//! snapshots, or a disconnected outbox.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use heiko_ui_client::{
    agent_keys::{
        Action,
        ActiveEntry,
        Binding,
        EntryPhase,
        KEYS_SECTION,
        MAX_SECRETS,
        OVERVIEW_PAGE,
        PLUGIN_NAME,
        Placement,
        SECRET_ENTRY_SLOT,
        SECTION_KEY,
        SecretRow,
        View,
    },
    binding::MountId,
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
use serde::Deserialize;
use serde_json::json;

use super::{ContentFrame, canonical_digest as digest, display_capped};
use crate::RuneShellState;

pub(super) const SLOT: &str = SECRET_ENTRY_SLOT;

const MAX_NAME_BYTES: usize = 128;
const MAX_VALUE_BYTES: usize = 4096;
const NAME_INPUT_PREFIX: &str = "__heiko-agent-keys-name-";
const VALUE_INPUT_PREFIX: &str = "__heiko-agent-keys-value-";

const INVALID_NAME_ERROR: &str =
    "Enter a key name without spaces or control characters.";
const INVALID_VALUE_ERROR: &str =
    "Enter a non-empty secret value without control characters.";
const OFFLINE_REASON: &str = "Connect to the host to manage agent keys.";
const REMOTE_DEVICE_REASON: &str =
    "Manage agent keys on the computer hosting this agent.";

/// Lightweight deserialization of `heiko-agents` catalog `plugin_data`.
/// Intentionally omits any unexpected secret value fields so private key
/// material is never retained or projected.
#[derive(Debug, Default, Deserialize)]
struct OverviewData {
    #[serde(default)]
    agents: Vec<AgentData>,
}

#[derive(Debug, Deserialize)]
struct AgentData {
    name: String,
    #[serde(default)]
    chat: Option<String>,
    #[serde(default)]
    secrets: Vec<SecretData>,
}

#[derive(Debug, Deserialize)]
struct SecretData {
    name: String,
    #[serde(default)]
    set: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResolvedAgent {
    placement: Placement,
    agent: String,
    project_id: String,
    secrets: Vec<(String, bool)>,
    status_revision: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct EntryScope {
    route: Route,
    agent: String,
    project_id: String,
    peer: Option<ClientScope>,
    status_revision: String,
}

impl EntryScope {
    fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
    ) -> Option<Self> {
        let resolved = resolve_agent(workspace)?;
        Some(Self {
            route: workspace.route().clone(),
            agent: resolved.agent,
            project_id: resolved.project_id,
            peer: state.client_scope.clone(),
            status_revision: resolved.status_revision,
        })
    }

    fn matches(&self, state: &RuneShellState) -> bool {
        can_manage_keys(state).is_ok()
            && state.with_workspace(|workspace| {
                Self::capture(state, workspace).as_ref() == Some(self)
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum KeyEntryMode {
    Set { fixed_name: Option<String> },
    ConfirmRemove { name: String },
}

impl KeyEntryMode {
    fn target_label(&self) -> String {
        match self {
            Self::Set {
                fixed_name: Some(name),
            } => name.clone(),
            Self::Set { fixed_name: None } => "new-key".to_owned(),
            Self::ConfirmRemove { name } => name.clone(),
        }
    }
}

struct KeyEntrySession {
    scope: EntryScope,
    ticket: MountId,
    mode: KeyEntryMode,
    name_field_key: String,
    value_field_key: String,
    phase: EntryPhase,
    error: Option<String>,
}

/// Per-root trusted agent-keys entry state. Never serialized into Luau props,
/// plans, snapshots, synced CRDT fields, or disconnected outbox operations.
#[derive(Default)]
pub(super) struct KeyEntryState {
    session: Option<KeyEntrySession>,
    /// Tracks `(agent, secret_name) -> status_revision` while a mutation is
    /// awaiting host refresh. Cleared automatically when `status_revision`
    /// changes or the agent disappears.
    pending: BTreeMap<(String, String), String>,
}

impl KeyEntryState {
    fn is_active_for(&self, scope: &EntryScope) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| &session.scope == scope)
    }

    fn active_entry_for(&self, scope: &EntryScope) -> Option<ActiveEntry> {
        self.session.as_ref().and_then(|session| {
            (&session.scope == scope).then(|| ActiveEntry {
                target: session.mode.target_label(),
                phase: session.phase,
            })
        })
    }

    fn is_pending(
        &self,
        agent: &str,
        name: &str,
        status_revision: &str,
    ) -> bool {
        self.pending
            .get(&(agent.to_owned(), name.to_owned()))
            .is_some_and(|rev| rev == status_revision)
    }

    fn matches_ticket(&self, state: &RuneShellState, ticket: MountId) -> bool {
        self.session.as_ref().is_some_and(|session| {
            session.ticket == ticket && session.scope.matches(state)
        })
    }

    pub(super) fn reconcile(&mut self, state: &mut RuneShellState) {
        let stale_keys = self.session.as_ref().and_then(|session| {
            (!session.scope.matches(state)).then(|| {
                (
                    session.name_field_key.clone(),
                    session.value_field_key.clone(),
                )
            })
        });
        if let Some((name_key, value_key)) = stale_keys {
            wipe_key_input(state, &name_key);
            wipe_key_input(state, &value_key);
            self.session = None;
        }
        let current_scope =
            state.with_workspace(|ws| EntryScope::capture(state, ws));
        self.pending.retain(|(agent, _), rev| {
            current_scope.as_ref().is_some_and(|scope| {
                scope.agent == *agent && scope.status_revision == *rev
            })
        });
    }

    pub(super) fn clear(&mut self, state: &mut RuneShellState) {
        if let Some(session) = self.session.take() {
            wipe_key_input(state, &session.name_field_key);
            wipe_key_input(state, &session.value_field_key);
        }
    }

    fn open(
        &mut self,
        state: &mut RuneShellState,
        scope: EntryScope,
        mode: KeyEntryMode,
    ) -> bool {
        self.clear(state);
        let Ok(ticket) = MountId::allocate() else {
            return false;
        };
        let name_field_key = format!("{NAME_INPUT_PREFIX}{ticket:?}");
        let value_field_key = format!("{VALUE_INPUT_PREFIX}{ticket:?}");
        wipe_key_input(state, &name_field_key);
        wipe_key_input(state, &value_field_key);
        self.session = Some(KeyEntrySession {
            scope,
            ticket,
            mode,
            name_field_key,
            value_field_key,
            phase: EntryPhase::Editing,
            error: None,
        });
        true
    }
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
        let resolved = resolve_agent(workspace)?;
        let manage = can_manage_keys(state);
        let can_manage = manage.is_ok();
        let offline_reason = manage.err().map(str::to_owned);

        let scope = EntryScope {
            route: workspace.route().clone(),
            agent: resolved.agent.clone(),
            project_id: resolved.project_id.clone(),
            peer: state.client_scope.clone(),
            status_revision: resolved.status_revision.clone(),
        };

        let (active_entry, has_entry_slot, secrets) = {
            let guard = entry_state
                .map(|slot| slot.lock().expect("agent keys entry state"));
            let active_entry = if can_manage {
                guard
                    .as_ref()
                    .and_then(|slot| slot.active_entry_for(&scope))
            } else {
                None
            };
            let has_entry_slot = can_manage
                && guard
                    .as_ref()
                    .is_some_and(|slot| slot.is_active_for(&scope));
            let secrets: Vec<SecretRow> = resolved
                .secrets
                .iter()
                .take(MAX_SECRETS)
                .map(|(name, is_set)| {
                    let pending = guard.as_ref().is_some_and(|slot| {
                        slot.is_pending(
                            &resolved.agent,
                            name,
                            &resolved.status_revision,
                        )
                    });
                    let row_revision = digest((
                        &resolved.agent,
                        &resolved.project_id,
                        name,
                        *is_set,
                        pending,
                        can_manage,
                        &resolved.status_revision,
                    ));
                    SecretRow {
                        agent: resolved.agent.clone(),
                        name: name.clone(),
                        revision: row_revision,
                        is_set: *is_set,
                        pending,
                    }
                })
                .collect();
            (active_entry, has_entry_slot, secrets)
        };

        let revision = digest((
            &scope.status_revision,
            resolved.placement,
            can_manage,
            &offline_reason,
            &secrets,
            &active_entry,
            has_entry_slot,
        ));

        let view = View {
            revision,
            placement: resolved.placement,
            agent: resolved.agent,
            project_id: resolved.project_id,
            can_manage,
            offline_reason,
            secrets,
            active_entry,
            has_entry_slot,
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
        match &binding.action {
            Action::OpenFull { project_id } => {
                entry_state
                    .lock()
                    .expect("agent keys entry state")
                    .clear(state);
                let mut params = BTreeMap::new();
                params.insert("project".to_owned(), project_id.clone());
                params.insert(SECTION_KEY.to_owned(), KEYS_SECTION.to_owned());
                state.navigate_workspace(Route::Plugin {
                    plugin: PLUGIN_NAME.into(),
                    page: OVERVIEW_PAGE.into(),
                    params,
                });
            }
            Action::Back {} => {
                entry_state
                    .lock()
                    .expect("agent keys entry state")
                    .clear(state);
                state.navigate_workspace(Route::Plugin {
                    plugin: PLUGIN_NAME.into(),
                    page: OVERVIEW_PAGE.into(),
                    params: BTreeMap::new(),
                });
            }
            Action::BeginSet { agent, name } => {
                if !self.scope.matches(state) || agent != &self.scope.agent {
                    return;
                }
                entry_state.lock().expect("agent keys entry state").open(
                    state,
                    self.scope,
                    KeyEntryMode::Set {
                        fixed_name: name.clone(),
                    },
                );
            }
            Action::CancelEntry {} => {
                entry_state
                    .lock()
                    .expect("agent keys entry state")
                    .clear(state);
            }
            Action::RequestRemove { agent, name } => {
                if !self.scope.matches(state) || agent != &self.scope.agent {
                    return;
                }
                let still_set = state.with_workspace(|ws| {
                    resolve_agent(ws).is_some_and(|resolved| {
                        resolved.agent == *agent
                            && resolved
                                .secrets
                                .iter()
                                .any(|(n, is_set)| n == name && *is_set)
                    })
                });
                if !still_set {
                    return;
                }
                entry_state.lock().expect("agent keys entry state").open(
                    state,
                    self.scope,
                    KeyEntryMode::ConfirmRemove { name: name.clone() },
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
    if can_manage_keys(state).is_err() {
        return None;
    }
    let (ticket, mode, name_field_key, value_field_key, error) = {
        let guard = entry_state.lock().expect("agent keys entry state");
        let session = guard.session.as_ref()?;
        if !session.scope.matches(state) {
            return None;
        }
        (
            session.ticket,
            session.mode.clone(),
            session.name_field_key.clone(),
            session.value_field_key.clone(),
            session.error.clone(),
        )
    };

    let theme = frame.theme;
    let cancel_state = Arc::clone(entry_state);

    let mut body = col()
        .key("agent-keys-entry-slot")
        .w_full()
        .min_w(0.)
        .gap(sp(2.));

    match mode {
        KeyEntryMode::Set { fixed_name } => {
            if let Some(name) = fixed_name {
                body = body.child(
                    text(format!("Set key {name}"))
                        .font(text_style(Type::CAPTION))
                        .color(theme.dim),
                );
            } else {
                let name_fallback = TextEdit::new("");
                let name_edit = state
                    .plugin_inputs
                    .get(&name_field_key)
                    .unwrap_or(&name_fallback);
                let edit_name_state = Arc::clone(entry_state);
                let edit_name_key = name_field_key.clone();
                let name_field = text_input(name_edit, text_style(Type::BODY))
                    .key("agent-keys-name-input")
                    .label("Key name")
                    .color(theme.text)
                    .placeholder("github", theme.dim)
                    .single_line()
                    .max_len(MAX_NAME_BYTES)
                    .w_full()
                    .min_w(0.)
                    .on_edit(edit_access(move |s: &mut RuneShellState| {
                        let active = edit_name_state
                            .lock()
                            .expect("agent keys entry state")
                            .matches_ticket(s, ticket);
                        if !active {
                            wipe_key_input(s, &edit_name_key);
                            return s.client_editors.ignore();
                        }
                        s.plugin_inputs
                            .entry(edit_name_key.clone())
                            .or_insert_with(|| TextEdit::new(""))
                    }));
                body = body.child(name_field);
            }

            let value_fallback = TextEdit::new("").secure();
            let value_edit = state
                .plugin_inputs
                .get(&value_field_key)
                .unwrap_or(&value_fallback);
            let edit_value_state = Arc::clone(entry_state);
            let edit_value_key = value_field_key.clone();
            let submit_state = Arc::clone(entry_state);
            let save_state = Arc::clone(entry_state);

            let value_field = text_input(value_edit, text_style(Type::BODY))
                .key("agent-keys-value-input")
                .label("Secret value")
                .color(theme.text)
                .placeholder("Secret value, then Enter", theme.dim)
                .single_line()
                .max_len(MAX_VALUE_BYTES)
                .w_full()
                .min_w(0.)
                .on_edit(edit_access(move |s: &mut RuneShellState| {
                    let active = edit_value_state
                        .lock()
                        .expect("agent keys entry state")
                        .matches_ticket(s, ticket);
                    if !active {
                        wipe_key_input(s, &edit_value_key);
                        return s.client_editors.ignore();
                    }
                    s.plugin_inputs
                        .entry(edit_value_key.clone())
                        .or_insert_with(|| TextEdit::new("").secure())
                }))
                .on_submit(move |s: &mut RuneShellState, _| {
                    confirm_set(s, &submit_state, ticket);
                });

            body = body.child(value_field);
            if let Some(message) = error {
                body = body.child(
                    text(message)
                        .font(text_style(Type::CAPTION))
                        .color(theme.red),
                );
            }
            let actions = row().gap(sp(2.)).children([
                pieces::btn(
                    "Save key",
                    BtnKind::Primary,
                    BtnSize::Small,
                    theme,
                )
                .key("agent-keys-save")
                .on_press(move |s: &mut RuneShellState| {
                    confirm_set(s, &save_state, ticket);
                }),
                pieces::btn(
                    "Cancel",
                    BtnKind::Secondary,
                    BtnSize::Small,
                    theme,
                )
                .key("agent-keys-cancel")
                .on_press(move |s: &mut RuneShellState| {
                    cancel_entry(s, &cancel_state, ticket);
                }),
            ]);
            body = body.child(actions);
        }
        KeyEntryMode::ConfirmRemove { name } => {
            let remove_state = Arc::clone(entry_state);
            body = body.child(
                text(format!("Remove key {name}?"))
                    .font(text_style(Type::CAPTION))
                    .color(theme.dim),
            );
            let actions = row().gap(sp(2.)).children([
                pieces::btn(
                    "Confirm remove",
                    BtnKind::Primary,
                    BtnSize::Small,
                    theme,
                )
                .key("agent-keys-confirm-remove")
                .on_press(move |s: &mut RuneShellState| {
                    confirm_remove(s, &remove_state, ticket);
                }),
                pieces::btn(
                    "Cancel",
                    BtnKind::Secondary,
                    BtnSize::Small,
                    theme,
                )
                .key("agent-keys-cancel")
                .on_press(move |s: &mut RuneShellState| {
                    cancel_entry(s, &cancel_state, ticket);
                }),
            ]);
            body = body.child(actions);
        }
    }

    Some(body)
}

fn confirm_set(
    state: &mut RuneShellState,
    entry_state: &Arc<Mutex<KeyEntryState>>,
    ticket: MountId,
) {
    let (agent, fixed_name, name_field_key, value_field_key, status_revision) = {
        let mut guard = entry_state.lock().expect("agent keys entry state");
        let Some(session) = guard.session.as_ref() else {
            return;
        };
        if session.ticket != ticket {
            return;
        }
        let name_key = session.name_field_key.clone();
        let value_key = session.value_field_key.clone();
        if !session.scope.matches(state) {
            guard.session = None;
            drop(guard);
            wipe_key_input(state, &name_key);
            wipe_key_input(state, &value_key);
            return;
        }
        let KeyEntryMode::Set { fixed_name } = &session.mode else {
            return;
        };
        (
            session.scope.agent.clone(),
            fixed_name.clone(),
            name_key,
            value_key,
            session.scope.status_revision.clone(),
        )
    };

    let raw_value = state
        .plugin_inputs
        .remove(&value_field_key)
        .map(|edit| edit.text.clone())
        .unwrap_or_default();
    state.synced_plugin_inputs.remove(&value_field_key);

    let raw_name = match fixed_name {
        Some(name) => name,
        None => state
            .plugin_inputs
            .get(&name_field_key)
            .map(|edit| edit.text.clone())
            .unwrap_or_default(),
    };

    let Some(valid_name) = validate_secret_name(&raw_name) else {
        let mut guard = entry_state.lock().expect("agent keys entry state");
        if let Some(session) = guard.session.as_mut()
            && session.ticket == ticket
        {
            session.phase = EntryPhase::Retry;
            session.error = Some(INVALID_NAME_ERROR.to_owned());
        }
        return;
    };
    let valid_name = valid_name.to_owned();

    let Some(valid_value) = validate_secret_value(&raw_value) else {
        let mut guard = entry_state.lock().expect("agent keys entry state");
        if let Some(session) = guard.session.as_mut()
            && session.ticket == ticket
        {
            session.phase = EntryPhase::Retry;
            session.error = Some(INVALID_VALUE_ERROR.to_owned());
        }
        return;
    };
    let valid_value = valid_value.to_owned();

    wipe_key_input(state, &name_field_key);
    wipe_key_input(state, &value_field_key);

    {
        let mut guard = entry_state.lock().expect("agent keys entry state");
        if guard
            .session
            .as_ref()
            .is_some_and(|session| session.ticket == ticket)
        {
            guard.session = None;
        }
        guard
            .pending
            .insert((agent.clone(), valid_name.clone()), status_revision);
    }

    state
        .pending_workspace_events
        .push(WorkspaceEvent::PluginAct {
            plugin: PLUGIN_NAME.into(),
            action: json!({
                "act": "set_secret",
                "agent": agent,
                "name": valid_name,
                "value": valid_value,
            }),
            asker: None,
            setup_scope: None,
            request: None,
        });
}

fn confirm_remove(
    state: &mut RuneShellState,
    entry_state: &Arc<Mutex<KeyEntryState>>,
    ticket: MountId,
) {
    let (agent, name, name_field_key, value_field_key, status_revision) = {
        let mut guard = entry_state.lock().expect("agent keys entry state");
        let Some(session) = guard.session.as_ref() else {
            return;
        };
        if session.ticket != ticket {
            return;
        }
        let name_key = session.name_field_key.clone();
        let value_key = session.value_field_key.clone();
        if !session.scope.matches(state) {
            guard.session = None;
            drop(guard);
            wipe_key_input(state, &name_key);
            wipe_key_input(state, &value_key);
            return;
        }
        let KeyEntryMode::ConfirmRemove { name } = &session.mode else {
            return;
        };
        (
            session.scope.agent.clone(),
            name.clone(),
            name_key,
            value_key,
            session.scope.status_revision.clone(),
        )
    };

    wipe_key_input(state, &name_field_key);
    wipe_key_input(state, &value_field_key);

    let still_set = state.with_workspace(|ws| {
        resolve_agent(ws).is_some_and(|resolved| {
            resolved.agent == agent
                && resolved
                    .secrets
                    .iter()
                    .any(|(n, is_set)| n == &name && *is_set)
        })
    });
    if !still_set {
        let mut guard = entry_state.lock().expect("agent keys entry state");
        if guard
            .session
            .as_ref()
            .is_some_and(|session| session.ticket == ticket)
        {
            guard.session = None;
        }
        return;
    }

    {
        let mut guard = entry_state.lock().expect("agent keys entry state");
        if guard
            .session
            .as_ref()
            .is_some_and(|session| session.ticket == ticket)
        {
            guard.session = None;
        }
        guard
            .pending
            .insert((agent.clone(), name.clone()), status_revision);
    }

    state
        .pending_workspace_events
        .push(WorkspaceEvent::PluginAct {
            plugin: PLUGIN_NAME.into(),
            action: json!({
                "act": "remove_secret",
                "agent": agent,
                "name": name,
            }),
            asker: None,
            setup_scope: None,
            request: None,
        });
}

fn cancel_entry(
    state: &mut RuneShellState,
    entry_state: &Arc<Mutex<KeyEntryState>>,
    ticket: MountId,
) {
    let keys = {
        let mut guard = entry_state.lock().expect("agent keys entry state");
        if !guard
            .session
            .as_ref()
            .is_some_and(|session| session.ticket == ticket)
        {
            return;
        }
        guard
            .session
            .take()
            .map(|session| (session.name_field_key, session.value_field_key))
    };
    if let Some((name_key, value_key)) = keys {
        wipe_key_input(state, &name_key);
        wipe_key_input(state, &value_key);
    }
}

fn wipe_key_input(state: &mut RuneShellState, field_key: &str) {
    if let Some(edit) = state.plugin_inputs.get_mut(field_key) {
        edit.clear();
    }
    state.plugin_inputs.remove(field_key);
    state.synced_plugin_inputs.remove(field_key);
}

fn validate_secret_name(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_NAME_BYTES
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    Some(trimmed)
}

fn validate_secret_value(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_VALUE_BYTES
        || trimmed.chars().any(char::is_control)
    {
        return None;
    }
    Some(trimmed)
}

/// Enforces device and host-connection restrictions so disconnected or remote
/// clients cannot open secret entry or queue secret writes in a general outbox.
fn can_manage_keys(state: &RuneShellState) -> Result<(), &'static str> {
    if state.remote_page_connection() == Some(false) {
        return Err(OFFLINE_REASON);
    }
    if state.phone_preview
        || cfg!(any(target_os = "android", target_os = "ios"))
        || state.remote_page_connection().is_some()
        || state.client_scope.is_some()
    {
        return Err(REMOTE_DEVICE_REASON);
    }
    Ok(())
}

fn read_overview(workspace: &HeadlessWorkspace) -> OverviewData {
    workspace
        .synced
        .catalog
        .plugin_data
        .get(PLUGIN_NAME)
        .and_then(|value| serde_json::from_value(value.json().clone()).ok())
        .unwrap_or_default()
}

fn agent_name_for_project(
    workspace: &HeadlessWorkspace,
    project_id: &str,
) -> Option<String> {
    workspace
        .synced
        .catalog
        .projects
        .iter()
        .find(|project| !project.hidden && project.id.as_str() == project_id)
        .and_then(|project| project.plugins.get(PLUGIN_NAME))
        .and_then(|value| value.json().get("agent"))
        .and_then(serde_json::Value::as_str)
        .filter(|name| !name.trim().is_empty())
        .map(str::to_owned)
}

fn resolve_agent(workspace: &HeadlessWorkspace) -> Option<ResolvedAgent> {
    let overview = read_overview(workspace);
    match workspace.route() {
        Route::Plugin {
            plugin,
            page,
            params,
        } if plugin == PLUGIN_NAME
            && page == OVERVIEW_PAGE
            && params.get(SECTION_KEY).map(String::as_str)
                == Some(KEYS_SECTION) =>
        {
            let project_id = params.get("project")?.clone();
            let agent_name = agent_name_for_project(workspace, &project_id)?;
            let agent = overview
                .agents
                .iter()
                .find(|entry| entry.name == agent_name)?;
            Some(build_resolved(Placement::FullPage, agent, project_id))
        }
        Route::Run(run_id) => {
            let run = workspace
                .synced
                .runs
                .iter()
                .find(|entry| entry.id == *run_id)?;
            let project_id = run.project.as_str().to_owned();
            let agent_name = agent_name_for_project(workspace, &project_id)?;
            let agent = overview.agents.iter().find(|entry| {
                entry.name == agent_name
                    && entry.chat.as_deref() == Some(run_id.0.as_ref())
            })?;
            Some(build_resolved(
                Placement::InspectorPreview,
                agent,
                project_id,
            ))
        }
        _ => None,
    }
}

fn build_resolved(
    placement: Placement,
    agent: &AgentData,
    project_id: String,
) -> ResolvedAgent {
    let mut secrets = Vec::with_capacity(agent.secrets.len().min(MAX_SECRETS));
    let mut seen = std::collections::BTreeSet::new();
    for secret in agent.secrets.iter().take(MAX_SECRETS) {
        let name = display_capped(secret.name.trim(), MAX_NAME_BYTES);
        if name.is_empty() || !seen.insert(name.clone()) {
            continue;
        }
        secrets.push((name, secret.set));
    }
    let status_revision =
        digest((placement, &agent.name, &project_id, &secrets));
    ResolvedAgent {
        placement,
        agent: agent.name.clone(),
        project_id,
        secrets,
        status_revision,
    }
}
