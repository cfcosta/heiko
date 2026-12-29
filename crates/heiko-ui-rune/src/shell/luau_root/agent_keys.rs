//! Key names and save progress are visible to the client. Only this
//! desktop widget sees the input buffer, bound to a route and mount.

use std::sync::{Arc, Mutex};

use heiko_ui_client::{binding::MountId, bridge::KeyIntent};
use heiko_ui_plugin::{
    agents::{
        Agent,
        AgentId,
        KeyEdit,
        SecretName,
        management::{AgentPage, AgentPlacement, AgentSection},
    },
    credentials::{Edit, KeyValue, Target},
};
use heiko_ui_state::{route::Route, workspace::headless::HeadlessWorkspace};
use rune::El;
use serde::Serialize;

use super::{
    plugin_helpers::{is_desktop_local, plugin_input_text, read_overview},
    secret_slot::{
        self,
        SecretEntryState,
        SecretFieldSpec,
        SecretScope,
        SecretSlotSpec,
        draw_secret_entry_slot,
        take_and_wipe_input,
    },
};
use crate::{RuneShellState, shell::ContentFrame, state::submission::Save};

pub(crate) const SLOT: &str = "native/agent-keys-entry";
pub(crate) type KeyEntryState = SecretEntryState<EntryScope, 2>;

#[derive(Serialize)]
pub(super) struct View {
    agent: AgentId,
    agent_name: String,
    placement: AgentPlacement,
    #[serde(skip_serializing_if = "Option::is_none")]
    offline_reason: Option<&'static str>,
    secrets: Vec<Row>,
    has_entry_slot: bool,
}

#[derive(Serialize)]
struct Row {
    name: SecretName,
    is_set: bool,
    save: secret_slot::Progress,
}

fn with_editor_agent<T>(
    state: &RuneShellState,
    read: impl FnOnce(&HeadlessWorkspace, AgentPlacement, &Agent) -> T,
) -> Option<T> {
    let (placement, id) =
        AgentPage::current(state)?.section(AgentSection::Keys)?;
    state.with_workspace(|ws| {
        let agent = read_overview(ws)?.owner(id.scope())?;
        Some(read(ws, placement, agent))
    })
}

pub(super) fn capture(state: &RuneShellState) -> Option<View> {
    with_editor_agent(state, |ws, placement, agent| {
        let offline_reason = if state.remote_connection() == Some(false) {
            Some("Connect to the host to manage agent keys.")
        } else if !is_desktop_local(state, true) {
            Some("Manage agent keys on the computer hosting this agent.")
        } else {
            None
        };
        let mut names = agent.secrets.clone();
        for target in state.key_saves.keys() {
            if let Target::Agent(id, name) = target
                && *id == agent.id
            {
                names.insert(name.clone());
            }
        }
        let secrets = names
            .into_iter()
            .map(|name| {
                let is_set = agent.secrets.contains(&name);
                let save = secret_slot::progress(
                    state,
                    &Target::Agent(agent.id, name.clone()),
                );
                Row { name, is_set, save }
            })
            .collect();
        let has_entry_slot = offline_reason.is_none()
            && state
                .secret_entries
                .agent_keys
                .lock()
                .expect("agent key editor")
                .session()
                .is_some_and(|s| s.scope.live(state, ws, agent));
        View {
            agent: agent.id,
            agent_name: agent.name.clone(),
            placement,
            offline_reason,
            secrets,
            has_entry_slot,
        }
    })
}

#[derive(PartialEq)]
pub(crate) struct EntryScope {
    route: Route,
    agent: AgentId,
    intent: KeyIntent,
}

impl EntryScope {
    fn live(
        &self,
        state: &RuneShellState,
        ws: &HeadlessWorkspace,
        agent: &Agent,
    ) -> bool {
        if &self.route != ws.route() || self.agent != agent.id {
            return false;
        }
        let (name, expected) = match &self.intent {
            KeyIntent::New {} => return true,
            KeyIntent::Add { name } => (name, false),
            KeyIntent::Replace { name } | KeyIntent::Remove { name } => {
                (name, true)
            }
        };
        let save = state
            .key_saves
            .get(&Target::Agent(self.agent, name.clone()));
        let present = agent
            .secrets
            .contains(name)
            .then_some(true)
            .or_else(|| save.map(|_| false));
        present == Some(expected) && !save.is_some_and(Save::pending)
    }

    fn read(
        state: &mut RuneShellState,
        scope: &Self,
        [name_field, value_field]: &[String; 2],
    ) -> Result<(AgentId, SecretName, KeyEdit), &'static str> {
        // Consume the secret even when the name needs correction.
        let raw = take_and_wipe_input(state, value_field);
        let (name, edit) = match &scope.intent {
            KeyIntent::New {} => {
                let name =
                    SecretName::try_from(plugin_input_text(state, name_field))?;
                if state
                    .key_saves
                    .is_pending(&Target::Agent(scope.agent, name.clone()))
                {
                    return Err("A change to this key is still pending.");
                }
                if with_editor_agent(state, |_, _, agent| {
                    agent.secrets.contains(&name)
                }) == Some(true)
                {
                    return Err(
                        "This key is set. Choose Replace to change it.",
                    );
                }
                (
                    name,
                    KeyEdit::Add {
                        value: KeyValue::parse(&raw)?,
                    },
                )
            }
            KeyIntent::Add { name } => (
                name.clone(),
                KeyEdit::Add {
                    value: KeyValue::parse(&raw)?,
                },
            ),
            KeyIntent::Replace { name } => (
                name.clone(),
                KeyEdit::Replace {
                    value: KeyValue::parse(&raw)?,
                },
            ),
            KeyIntent::Remove { name } => (name.clone(), KeyEdit::Remove),
        };
        Ok((scope.agent, name, edit))
    }
}

impl SecretScope for EntryScope {
    fn matches(&self, state: &RuneShellState) -> bool {
        is_desktop_local(state, true)
            && with_editor_agent(state, |ws, _, agent| {
                self.live(state, ws, agent)
            }) == Some(true)
    }
}

pub(super) fn begin(
    state: &mut RuneShellState,
    agent: AgentId,
    intent: KeyIntent,
) {
    let scope = EntryScope {
        route: state.route(),
        agent,
        intent,
    };
    if scope.matches(state) {
        let entry = Arc::clone(&state.secret_entries.agent_keys);
        entry.lock().expect("agent key editor").open(
            state,
            scope,
            ["__heiko-agent-keys-name-", "__heiko-agent-keys-value-"],
        );
    }
}

fn confirm(
    state: &mut RuneShellState,
    entry: &Mutex<KeyEntryState>,
    ticket: MountId,
) {
    let Some((agent, name, edit)) = entry
        .lock()
        .expect("agent key editor")
        .submit(state, ticket, EntryScope::read)
    else {
        return;
    };
    secret_slot::submit(state, Edit::Agent { agent, name, edit });
}

pub(super) fn draw(
    state: &RuneShellState,
    frame: &ContentFrame<'_>,
    entry: &Arc<Mutex<KeyEntryState>>,
) -> Option<El> {
    let (ticket, intent, [name_field, value_field], error) = entry
        .lock()
        .expect("agent key editor")
        .active_session(state, |s| {
            (
                s.ticket,
                s.scope.intent.clone(),
                s.field_keys.clone(),
                s.error.clone(),
            )
        })?;
    let mut fields = Vec::new();
    let caption = match &intent {
        KeyIntent::New {} => {
            fields.push(SecretFieldSpec {
                field_key: name_field,
                dom_key: "agent-keys-name-input",
                label: "Key name",
                placeholder: "github",
                max_len: SecretName::MAX_BYTES,
                secure: false,
                submit_on_enter: false,
            });
            None
        }
        KeyIntent::Add { name } => Some(format!("Set key {}", name.as_str())),
        KeyIntent::Replace { name } => {
            Some(format!("Replace key {}", name.as_str()))
        }
        KeyIntent::Remove { name } => {
            Some(format!("Remove key {}?", name.as_str()))
        }
    };
    let (confirm_label, confirm_key) =
        if matches!(intent, KeyIntent::Remove { .. }) {
            ("Confirm remove", "agent-keys-confirm-remove")
        } else {
            fields.push(SecretFieldSpec {
                field_key: value_field,
                dom_key: "agent-keys-value-input",
                label: "Secret value",
                placeholder: "Secret value, then Enter",
                max_len: KeyValue::MAX_BYTES,
                secure: true,
                submit_on_enter: true,
            });
            ("Save key", "agent-keys-save")
        };
    let saved = Arc::clone(entry);
    Some(draw_secret_entry_slot(
        state,
        frame.theme,
        entry,
        ticket,
        SecretSlotSpec {
            slot_key: "agent-keys-entry-slot",
            caption,
            fields,
            error,
            confirm_label,
            confirm_key,
            cancel_key: "agent-keys-cancel",
        },
        move |state| confirm(state, &saved, ticket),
    ))
}
