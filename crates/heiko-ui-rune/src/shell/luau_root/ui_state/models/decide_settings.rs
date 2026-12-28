//! Decision service key page and safe usage summary projection, action
//! handling, and trusted native key-entry slot.

use std::sync::{Arc, Mutex};

use heiko_ui_client::binding::MountId;
use heiko_ui_plugin::{
    OwnerId,
    decide::{Data, NAME as PLUGIN_NAME},
};
use heiko_ui_state::{route::Route, workspace::headless::HeadlessWorkspace};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    RuneShellState,
    shell::luau_root::{
        display_capped,
        plugin_helpers::{emit_plugin_act, is_desktop_local},
        secret_slot::{SecretEntryState, SecretScope, take_and_wipe_input},
    },
};

pub(crate) const KEY_PAGE: &str = "key";
pub(crate) const SLOT: &str = "native/decide-key-entry";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Placement {
    Models,
    KeyPage,
}

#[derive(Serialize)]
pub(crate) struct View {
    placement: Placement,
    #[serde(flatten)]
    data: Data,
    editable: bool,
    has_key_slot: bool,
}

pub(crate) const MAX_KEY_BYTES: usize = 4096;
const KEY_INPUT_PREFIX: &str = "__heiko-decide-key-entry-";
const INVALID_KEY_ERROR: &str =
    "Enter a valid TypeSafe key without spaces or control characters.";

#[derive(PartialEq)]
pub(crate) struct EntryScope {
    route: Route,
    owner: OwnerId,
}

fn status(workspace: &HeadlessWorkspace) -> &Data {
    workspace
        .synced
        .catalog
        .plugin_data
        .get(PLUGIN_NAME)
        .map(|value| value.get())
        .unwrap_or(&Data::Unreadable)
}

impl EntryScope {
    fn for_add(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
    ) -> Option<Self> {
        (is_desktop_local(state, true)
            && placement_for(workspace.route()).is_some()
            && matches!(status(workspace), Data::Unconfigured))
        .then(|| Self {
            route: workspace.route().clone(),
            owner: workspace.project,
        })
    }
}

impl SecretScope for EntryScope {
    fn matches(&self, state: &RuneShellState) -> bool {
        state.with_workspace(|ws| {
            Self::for_add(state, ws).as_ref() == Some(self)
        })
    }
}

pub(crate) type KeyEntryState = SecretEntryState<EntryScope, 1>;

pub(crate) fn open_entry(state: &mut RuneShellState) {
    if let Some(scope) =
        state.with_workspace(|ws| EntryScope::for_add(state, ws))
    {
        Arc::clone(&state.decide_key_entry)
            .lock()
            .expect("decide key editor")
            .open(state, scope, [KEY_INPUT_PREFIX]);
    }
}

pub(crate) fn forget(state: &mut RuneShellState) {
    if is_desktop_local(state, true)
        && state.with_workspace(|ws| {
            placement_for(ws.route()).is_some()
                && matches!(status(ws), Data::Configured { .. })
        })
    {
        emit_plugin_act(
            state,
            PLUGIN_NAME,
            json!({ "do": "key", "key": Value::Null }),
        );
    }
}

pub(crate) fn capture(
    state: &RuneShellState,
    ws: &HeadlessWorkspace,
) -> Option<View> {
    let placement = placement_for(ws.route())?;
    let has_key_slot = EntryScope::for_add(state, ws).is_some_and(|scope| {
        state
            .decide_key_entry
            .lock()
            .expect("decide key editor")
            .is_active_for(&scope)
    });
    let mut data = status(ws).clone();
    if let Data::Configured { stats } | Data::Provided { stats } = &mut data {
        stats.model = display_capped(&stats.model, 80);
    }
    Some(View {
        placement,
        data,
        editable: is_desktop_local(state, true)
            && matches!(
                status(ws),
                Data::Unconfigured | Data::Configured { .. }
            ),
        has_key_slot,
    })
}

pub(crate) fn active_entry_spec(
    state: &RuneShellState,
    entry_state: &Arc<Mutex<KeyEntryState>>,
) -> Option<(MountId, String, Option<String>)> {
    entry_state
        .lock()
        .expect("decide key entry state")
        .active_session(state, |s| {
            (s.ticket, s.field_keys[0].clone(), s.error.clone())
        })
}

pub(crate) fn confirm_key(
    state: &mut RuneShellState,
    entry_state: &Arc<Mutex<KeyEntryState>>,
    ticket: MountId,
) {
    let Some(valid_key) = entry_state
        .lock()
        .expect("decide key entry state")
        .submit(state, ticket, |state, _, [field]| {
            let raw = take_and_wipe_input(state, field);
            let token = raw.trim();
            if token.is_empty()
                || token.len() > MAX_KEY_BYTES
                || token.chars().any(|c| c.is_control() || c.is_whitespace())
            {
                return Err(INVALID_KEY_ERROR);
            }
            Ok(token.to_owned())
        })
    else {
        return;
    };
    emit_plugin_act(
        state,
        PLUGIN_NAME,
        json!({ "do": "key", "key": valid_key }),
    );
}

fn placement_for(route: &Route) -> Option<Placement> {
    match route {
        Route::Models | Route::Accounts => Some(Placement::Models),
        Route::Plugin { plugin, page, .. }
            if plugin == PLUGIN_NAME && page == KEY_PAGE =>
        {
            Some(Placement::KeyPage)
        }
        _ => None,
    }
}
