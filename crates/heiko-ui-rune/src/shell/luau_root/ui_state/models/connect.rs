//! The page that connects a model (ADR 0098), in the first run and as "Add a
//! provider", and the connected providers on the Models screen.
//!
//! The catalog of providers ships with heiko. A key is typed in the trusted
//! native slot below and never enters this view.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use heiko_ai::providers::{self, Provider};
use heiko_ui_client::binding::MountId;
use heiko_ui_plugin::{
    OwnerId,
    credentials::{Edit, KeyValue, Target},
    keys::{Act, Connect, Data, NAME as PLUGIN_NAME, Place, To},
};
use heiko_ui_state::{
    route::Route,
    setup::SetupStep,
    workspace::headless::HeadlessWorkspace,
};
use serde::Serialize;

use crate::{
    RuneShellState,
    shell::luau_root::{
        display_capped as capped,
        plugin_helpers::{
            emit_plugin_act,
            is_desktop_local,
            plugin_input_text,
            plugin_scope_denied,
        },
        secret_slot::{
            self,
            Progress,
            SecretEntryState,
            SecretFieldSpec,
            SecretScope,
            SecretSlotSpec,
            take_and_wipe_input,
        },
    },
};

pub(crate) const ENTRY_SLOT: &str = "native/provider-key-entry";
pub(crate) const SEARCH_SLOT: &str = "native/provider-search";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Placement {
    FirstRun,
    Page,
    Models,
}

fn placement_for(route: &Route) -> Option<Placement> {
    match route {
        Route::Setup(SetupStep::Connect) => Some(Placement::FirstRun),
        Route::Connect => Some(Placement::Page),
        Route::Models | Route::Accounts => Some(Placement::Models),
        _ => None,
    }
}

#[derive(Serialize)]
pub(crate) struct View {
    placement: Placement,
    /// Keys are typed on the computer that keeps them.
    editable: bool,
    /// The first run goes on: a model answers.
    can_continue: bool,
    total_providers: usize,
    total_models: usize,
    /// Those the search finds. Empty on the Models screen.
    providers: Vec<ProviderRow>,
    connected: Vec<ConnectedRow>,
    found: Vec<FoundRow>,
    attempt: Option<AttemptView>,
    entry: Option<EntryView>,
    searchable: bool,
    has_entry_slot: bool,
}

#[derive(Serialize)]
struct ProviderRow {
    id: &'static str,
    name: &'static str,
    models: usize,
    connected: bool,
}

#[derive(Serialize)]
struct ConnectedRow {
    id: String,
    name: String,
    models: u32,
    address: Option<String>,
}

#[derive(Serialize)]
struct FoundRow {
    id: String,
    name: String,
    /// The variable of heiko's environment that holds the key.
    variable: Option<String>,
    /// How many models a server running here has.
    models: Option<u32>,
}

#[derive(Serialize)]
struct AttemptView {
    /// None for a server the person gave an address of.
    id: Option<String>,
    name: String,
    /// None while heiko is trying it.
    error: Option<String>,
}

/// Whose key the open form takes.
#[derive(Serialize)]
struct EntryView {
    name: &'static str,
    /// None for another address, whose models heiko does not know yet.
    models: Option<usize>,
}

/// What the form connects to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    Provider(&'static str),
    Address,
}

impl Form {
    fn provider(self) -> Option<&'static Provider> {
        match self {
            Self::Provider(id) => providers::provider(id),
            Self::Address => None,
        }
    }
}

#[derive(PartialEq)]
pub(crate) struct EntryScope {
    route: Route,
    owner: OwnerId,
    form: Form,
}

impl EntryScope {
    fn open(
        state: &RuneShellState,
        ws: &HeadlessWorkspace,
        form: Form,
    ) -> Option<Self> {
        (editable(state, ws)
            && matches!(
                placement_for(ws.route()),
                Some(Placement::FirstRun | Placement::Page)
            ))
        .then(|| Self {
            route: ws.route().clone(),
            owner: ws.owner,
            form,
        })
    }
}

impl SecretScope for EntryScope {
    fn matches(&self, state: &RuneShellState) -> bool {
        state.with_workspace(|ws| {
            Self::open(state, ws, self.form).as_ref() == Some(self)
        })
    }
}

/// The key, and up to two parts of an address.
const FIELDS: usize = 3;
const PREFIXES: [&str; FIELDS] = [
    "__heiko-provider-key-",
    "__heiko-provider-first-",
    "__heiko-provider-second-",
];
const MAX_TEXT: usize = 512;

pub(crate) type KeyEntryState = SecretEntryState<EntryScope, FIELDS>;

fn editable(state: &RuneShellState, ws: &HeadlessWorkspace) -> bool {
    is_desktop_local(state, true)
        && !plugin_scope_denied(state, ws, PLUGIN_NAME)
        && secret_slot::progress(state, &Target::Provider) != Progress::Pending
}

fn data(ws: &HeadlessWorkspace) -> Data {
    ws.synced
        .catalog
        .plugin_data
        .get(PLUGIN_NAME)
        .map(|value| value.get::<Data>().clone())
        .unwrap_or_default()
}

pub(crate) fn capture(
    state: &RuneShellState,
    ws: &HeadlessWorkspace,
) -> Option<View> {
    let placement = placement_for(ws.route())?;
    if plugin_scope_denied(state, ws, PLUGIN_NAME) {
        return None;
    }
    let data = data(ws);
    let listed = placement != Placement::Models;
    let filter = state.provider_filter.text().trim().to_lowercase();
    let all = providers::providers();
    let form = state
        .secret_entries
        .provider
        .lock()
        .expect("provider key editor")
        .session()
        .map(|session| &session.scope)
        // Not `active_session`: it would lock the workspace held here.
        .filter(|scope| {
            EntryScope::open(state, ws, scope.form).as_ref() == Some(*scope)
        })
        .map(|scope| scope.form);
    Some(View {
        placement,
        editable: editable(state, ws),
        can_continue: placement == Placement::FirstRun
            && ws.synced.catalog.models.access.signed_in,
        total_providers: all.len(),
        total_models: all.iter().map(|one| one.models.len()).sum(),
        providers: all
            .iter()
            .filter(|one| listed && one.name.to_lowercase().contains(&filter))
            .map(|one| ProviderRow {
                id: &one.id,
                name: &one.name,
                models: one.models.len(),
                connected: data.connected.iter().any(|c| c.id == one.id),
            })
            .collect(),
        connected: data
            .connected
            .iter()
            .map(|one| ConnectedRow {
                id: one.id.clone(),
                name: capped(&one.name, 80),
                models: one.models,
                address: one.address.as_deref().map(|a| capped(a, 120)),
            })
            .collect(),
        found: data
            .found
            .iter()
            .map(|one| {
                let (variable, models) = match &one.place {
                    Place::Variable { variable } => {
                        (Some(capped(variable, 80)), None)
                    }
                    Place::Running { models } => (None, Some(*models)),
                };
                FoundRow {
                    id: one.id.clone(),
                    name: capped(&one.name, 80),
                    variable,
                    models,
                }
            })
            .collect(),
        attempt: data.attempt.map(|one| AttemptView {
            id: one.id,
            name: capped(&one.name, 80),
            error: one.error.map(|error| capped(&error, 300)),
        }),
        entry: form.map(|form| match form.provider() {
            Some(provider) => EntryView {
                name: &provider.name,
                models: Some(provider.models.len()),
            },
            None => EntryView {
                name: "Another address",
                models: None,
            },
        }),
        searchable: listed && form.is_none(),
        has_entry_slot: form.is_some(),
    })
}

/// Opens the form of `provider`, or of another address.
pub(crate) fn open_entry(state: &mut RuneShellState, provider: Option<&str>) {
    let form = match provider {
        Some(id) => match providers::provider(id) {
            Some(provider) => Form::Provider(&provider.id),
            None => return,
        },
        None => Form::Address,
    };
    let Some(scope) =
        state.with_workspace(|ws| EntryScope::open(state, ws, form))
    else {
        return;
    };
    act(state, Act::Dismiss);
    Arc::clone(&state.secret_entries.provider)
        .lock()
        .expect("provider key editor")
        .open(state, scope, PREFIXES);
}

/// Asks the host for something that carries no secret.
pub(crate) fn act(state: &mut RuneShellState, act: Act) {
    if !state.with_workspace(|ws| {
        placement_for(ws.route()).is_some() && editable(state, ws)
    }) {
        return;
    }
    let known = state.with_workspace(|ws| {
        let data = data(ws);
        match &act {
            Act::Use { id } => data.found.iter().any(|one| &one.id == id),
            Act::Remove { id } => {
                data.connected.iter().any(|one| &one.id == id)
            }
            Act::Dismiss => data.attempt.is_some(),
            Act::Look => true,
        }
    });
    if known {
        emit_plugin_act(state, PLUGIN_NAME, serde_json::json!(act));
    }
}

fn text_field(
    field_key: &str,
    dom_key: &'static str,
    label: &'static str,
    placeholder: &'static str,
) -> SecretFieldSpec {
    SecretFieldSpec {
        field_key: field_key.to_owned(),
        dom_key,
        label,
        placeholder,
        max_len: MAX_TEXT,
        secure: false,
        submit_on_enter: false,
    }
}

/// The open form, as the native slot draws it.
pub(in crate::shell::luau_root) fn entry_spec(
    state: &RuneShellState,
    entry: &Arc<Mutex<KeyEntryState>>,
) -> Option<(MountId, SecretSlotSpec)> {
    entry
        .lock()
        .expect("provider key entry state")
        .active_session(state, |session| {
            let [key, first, second] = &session.field_keys;
            let mut fields = Vec::new();
            let optional = match session.scope.form.provider() {
                Some(provider) => {
                    for (field, (dom, at)) in provider.fields.iter().zip([
                        ("provider-first-input", first),
                        ("provider-second-input", second),
                    ]) {
                        fields.push(text_field(
                            at,
                            dom,
                            &field.label,
                            &field.label,
                        ));
                    }
                    false
                }
                None => {
                    fields.push(text_field(
                        first,
                        "provider-first-input",
                        "Name",
                        "Name, like Office server",
                    ));
                    fields.push(text_field(
                        second,
                        "provider-second-input",
                        "Address",
                        "http://localhost:8080/v1",
                    ));
                    true
                }
            };
            fields.push(SecretFieldSpec {
                field_key: key.clone(),
                dom_key: "provider-key-input",
                label: "API key",
                placeholder: if optional {
                    "API key, if it needs one"
                } else {
                    "Paste your API key"
                },
                max_len: KeyValue::MAX_BYTES,
                secure: true,
                submit_on_enter: true,
            });
            (
                session.ticket,
                SecretSlotSpec {
                    slot_key: "provider-key-entry-slot",
                    caption: None,
                    fields,
                    error: session.error.clone(),
                    confirm_label: "Connect",
                    confirm_key: "provider-key-save",
                    cancel_key: "provider-key-cancel",
                },
            )
        })
}

pub(crate) fn confirm(
    state: &mut RuneShellState,
    entry: &Arc<Mutex<KeyEntryState>>,
    ticket: MountId,
) {
    let submitted = entry.lock().expect("provider key entry state").submit(
        state,
        ticket,
        |state, scope, [key, first, second]| {
            let written = |at: &String| {
                let text = plugin_input_text(state, at).trim().to_owned();
                (!text.is_empty()).then_some(text)
            };
            // What is not secret comes first: the key is wiped once read.
            let (to, needs_key) = match scope.form {
                Form::Provider(id) => {
                    let provider = providers::provider(id)
                        .ok_or("heiko does not know this provider.")?;
                    let fields = provider
                        .fields
                        .iter()
                        .zip([first, second])
                        .map(|(field, at)| {
                            Some((field.name.clone(), written(at)?))
                        })
                        .collect::<Option<BTreeMap<_, _>>>()
                        .ok_or("Fill in every field.")?;
                    (
                        To::Provider {
                            id: id.to_owned(),
                            fields,
                        },
                        true,
                    )
                }
                Form::Address => (
                    To::Server {
                        name: written(first).ok_or("Give it a name.")?,
                        address: written(second).ok_or("Enter its address.")?,
                    },
                    false,
                ),
            };
            let raw = take_and_wipe_input(state, key);
            let key = if raw.trim().is_empty() && !needs_key {
                None
            } else {
                Some(KeyValue::parse(&raw)?)
            };
            Ok(Connect { to, key })
        },
    );
    if let Some(connect) = submitted {
        secret_slot::submit(state, Edit::Provider { connect });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A provider that needs more would lose a field without a word.
    #[test]
    fn the_form_has_room_for_every_provider() {
        for provider in providers::providers() {
            assert!(provider.fields.len() < FIELDS, "{}", provider.name);
        }
    }
}
