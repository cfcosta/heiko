//! Agent Keys page and inspector preview projection, action handling, and
//! trusted native secret-entry slot (#364).
//!
//! Mirrors `decide_settings.rs`: secret values are entered only inside the
//! host-owned [`SLOT`] native widget, wiped on cancel/switch/reconcile, and
//! dispatched directly to `heiko-agents` as `Act::SetSecret` /
//! `Act::RemoveSecret` without ever entering Luau props, synced drafts,
//! snapshots, or a disconnected outbox.

use std::{
    collections::{BTreeMap, BTreeSet},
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
use heiko_ui_plugin::wire_dto::agents::AgentData;
use heiko_ui_state::{
    pairing::ClientScope,
    route::Route,
    workspace::headless::HeadlessWorkspace,
};
use rune::El;
use serde_json::json;

use super::{
    ContentFrame,
    canonical_digest as digest,
    display_capped,
    plugin_helpers::{
        emit_plugin_act,
        is_desktop_local,
        plugin_input_text,
        read_overview,
    },
    secret_slot::{
        SecretEntryState,
        SecretFieldSpec,
        SecretSlotSpec,
        draw_secret_entry_slot,
        take_and_wipe_input,
        validate_no_control,
        validate_no_whitespace_or_control,
        wipe_input,
    },
};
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

#[derive(Clone, Debug, PartialEq, Eq)]
struct SessionMode {
    kind: KeyEntryMode,
    phase: EntryPhase,
}

/// Per-root trusted agent-keys entry state. Never serialized into Luau props,
/// plans, snapshots, synced CRDT fields, or disconnected outbox operations.
#[derive(Default)]
pub(super) struct KeyEntryState {
    inner: SecretEntryState<EntryScope, SessionMode>,
    /// Tracks `(agent, secret_name) -> status_revision` while a mutation is
    /// awaiting host refresh. Cleared automatically when `status_revision`
    /// changes or the agent disappears.
    pending: BTreeMap<(String, String), String>,
}

impl KeyEntryState {
    fn is_active_for(&self, scope: &EntryScope) -> bool {
        self.inner.is_active_for(scope)
    }

    fn active_entry_for(&self, scope: &EntryScope) -> Option<ActiveEntry> {
        self.inner.session().and_then(|session| {
            (&session.scope == scope).then(|| ActiveEntry {
                target: session.mode.kind.target_label(),
                phase: session.mode.phase,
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
        self.inner
            .matches_ticket(state, ticket, EntryScope::matches)
    }

    pub(super) fn reconcile(&mut self, state: &mut RuneShellState) {
        self.inner.reconcile(state, EntryScope::matches);
        let current_scope =
            state.with_workspace(|ws| EntryScope::capture(state, ws));
        self.pending.retain(|(agent, _), rev| {
            current_scope.as_ref().is_some_and(|scope| {
                scope.agent == *agent && scope.status_revision == *rev
            })
        });
    }

    pub(super) fn clear(&mut self, state: &mut RuneShellState) {
        self.inner.clear(state);
    }

    fn open(
        &mut self,
        state: &mut RuneShellState,
        scope: EntryScope,
        kind: KeyEntryMode,
    ) -> bool {
        self.inner
            .open(
                state,
                scope,
                SessionMode {
                    kind,
                    phase: EntryPhase::Editing,
                },
                &[NAME_INPUT_PREFIX, VALUE_INPUT_PREFIX],
            )
            .is_some()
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
        let session = guard.inner.session()?;
        if !session.scope.matches(state) {
            return None;
        }
        (
            session.ticket,
            session.mode.kind.clone(),
            session.field_keys[0].clone(),
            session.field_keys[1].clone(),
            session.error.clone(),
        )
    };

    let active_state = Arc::clone(entry_state);
    let is_active = move |s: &RuneShellState| {
        active_state
            .lock()
            .expect("agent keys entry state")
            .matches_ticket(s, ticket)
    };
    let cancel_state = Arc::clone(entry_state);
    let on_cancel = move |s: &mut RuneShellState| {
        cancel_state
            .lock()
            .expect("agent keys entry state")
            .inner
            .cancel_ticket(s, ticket);
    };

    match mode {
        KeyEntryMode::Set { fixed_name } => {
            let mut fields = Vec::new();
            let caption = if let Some(name) = fixed_name {
                Some(format!("Set key {name}"))
            } else {
                fields.push(SecretFieldSpec {
                    field_key: name_field_key,
                    dom_key: "agent-keys-name-input",
                    label: "Key name",
                    placeholder: "github",
                    max_len: MAX_NAME_BYTES,
                    secure: false,
                    submit_on_enter: false,
                });
                None
            };
            fields.push(SecretFieldSpec {
                field_key: value_field_key,
                dom_key: "agent-keys-value-input",
                label: "Secret value",
                placeholder: "Secret value, then Enter",
                max_len: MAX_VALUE_BYTES,
                secure: true,
                submit_on_enter: true,
            });
            let save_state = Arc::clone(entry_state);
            Some(draw_secret_entry_slot(
                state,
                frame.theme,
                SecretSlotSpec {
                    slot_key: "agent-keys-entry-slot",
                    caption,
                    fields,
                    error: error.as_deref(),
                    confirm_label: "Save key",
                    confirm_key: "agent-keys-save",
                    cancel_key: "agent-keys-cancel",
                },
                is_active,
                move |s| confirm_set(s, &save_state, ticket),
                on_cancel,
            ))
        }
        KeyEntryMode::ConfirmRemove { name } => {
            let remove_state = Arc::clone(entry_state);
            Some(draw_secret_entry_slot(
                state,
                frame.theme,
                SecretSlotSpec {
                    slot_key: "agent-keys-entry-slot",
                    caption: Some(format!("Remove key {name}?")),
                    fields: Vec::new(),
                    error: None,
                    confirm_label: "Confirm remove",
                    confirm_key: "agent-keys-confirm-remove",
                    cancel_key: "agent-keys-cancel",
                },
                is_active,
                move |s| confirm_remove(s, &remove_state, ticket),
                on_cancel,
            ))
        }
    }
}

fn confirm_set(
    state: &mut RuneShellState,
    entry_state: &Arc<Mutex<KeyEntryState>>,
    ticket: MountId,
) {
    let (agent, fixed_name, name_field_key, value_field_key, status_revision) = {
        let mut guard = entry_state.lock().expect("agent keys entry state");
        let extracted = {
            let Some(session) = guard.inner.session() else {
                return;
            };
            if session.ticket != ticket {
                return;
            }
            if !session.scope.matches(state) {
                None
            } else {
                let KeyEntryMode::Set { fixed_name } = &session.mode.kind
                else {
                    return;
                };
                Some((
                    session.scope.agent.clone(),
                    fixed_name.clone(),
                    session.field_keys[0].clone(),
                    session.field_keys[1].clone(),
                    session.scope.status_revision.clone(),
                ))
            }
        };
        let Some(extracted) = extracted else {
            guard.clear(state);
            return;
        };
        extracted
    };

    let raw_value = take_and_wipe_input(state, &value_field_key);
    let raw_name = match fixed_name {
        Some(name) => name,
        None => plugin_input_text(state, &name_field_key),
    };

    let Some(valid_name) =
        validate_no_whitespace_or_control(&raw_name, MAX_NAME_BYTES)
            .map(str::to_owned)
    else {
        set_retry_error(entry_state, ticket, INVALID_NAME_ERROR);
        return;
    };

    let Some(valid_value) =
        validate_no_control(&raw_value, MAX_VALUE_BYTES).map(str::to_owned)
    else {
        set_retry_error(entry_state, ticket, INVALID_VALUE_ERROR);
        return;
    };

    wipe_input(state, &name_field_key);
    wipe_input(state, &value_field_key);

    {
        let mut guard = entry_state.lock().expect("agent keys entry state");
        let _ = guard.inner.take_ticket(ticket);
        guard
            .pending
            .insert((agent.clone(), valid_name.clone()), status_revision);
    }

    emit_plugin_act(
        state,
        PLUGIN_NAME,
        json!({
            "act": "set_secret",
            "agent": agent,
            "name": valid_name,
            "value": valid_value,
        }),
    );
}

fn set_retry_error(
    entry_state: &Arc<Mutex<KeyEntryState>>,
    ticket: MountId,
    message: &str,
) {
    let mut guard = entry_state.lock().expect("agent keys entry state");
    if let Some(session) = guard.inner.session_mut()
        && session.ticket == ticket
    {
        session.mode.phase = EntryPhase::Retry;
        session.error = Some(message.to_owned());
    }
}

fn confirm_remove(
    state: &mut RuneShellState,
    entry_state: &Arc<Mutex<KeyEntryState>>,
    ticket: MountId,
) {
    let (agent, name, name_field_key, value_field_key, status_revision) = {
        let mut guard = entry_state.lock().expect("agent keys entry state");
        let extracted = {
            let Some(session) = guard.inner.session() else {
                return;
            };
            if session.ticket != ticket {
                return;
            }
            if !session.scope.matches(state) {
                None
            } else {
                let KeyEntryMode::ConfirmRemove { name } = &session.mode.kind
                else {
                    return;
                };
                Some((
                    session.scope.agent.clone(),
                    name.clone(),
                    session.field_keys[0].clone(),
                    session.field_keys[1].clone(),
                    session.scope.status_revision.clone(),
                ))
            }
        };
        let Some(extracted) = extracted else {
            guard.clear(state);
            return;
        };
        extracted
    };

    wipe_input(state, &name_field_key);
    wipe_input(state, &value_field_key);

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
        let _ = guard.inner.take_ticket(ticket);
        return;
    }

    {
        let mut guard = entry_state.lock().expect("agent keys entry state");
        let _ = guard.inner.take_ticket(ticket);
        guard
            .pending
            .insert((agent.clone(), name.clone()), status_revision);
    }

    emit_plugin_act(
        state,
        PLUGIN_NAME,
        json!({
            "act": "remove_secret",
            "agent": agent,
            "name": name,
        }),
    );
}

/// Enforces device and host-connection restrictions so disconnected or remote
/// clients cannot open secret entry or queue secret writes in a general outbox.
fn can_manage_keys(state: &RuneShellState) -> Result<(), &'static str> {
    if state.remote_page_connection() == Some(false) {
        return Err(OFFLINE_REASON);
    }
    if !is_desktop_local(state, true) {
        return Err(REMOTE_DEVICE_REASON);
    }
    Ok(())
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
    let overview = read_overview(workspace).unwrap_or_default();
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
    let mut seen = BTreeSet::new();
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
