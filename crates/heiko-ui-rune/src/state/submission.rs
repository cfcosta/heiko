//! Tracked writes to an owner's local issue tracker. Preserve the exact
//! submitted draft on failure. Only a matching success releases it.

use std::{collections::HashMap, hash::Hash};

use heiko_ui_client::operation::OperationId;
use heiko_ui_plugin::OwnerId;
use heiko_ui_state::{plugins::Origin, route::PROJECT_PARAM};
use serde_json::Value;

use crate::{
    RuneShellState,
    plugins::{self, ActionRefusal},
};

#[derive(Clone)]
pub(crate) struct Save<T> {
    pub draft: T,
    pub status: Status,
}

#[derive(Clone)]
pub(crate) enum Status {
    Pending {
        plugin: &'static str,
        request: OperationId,
    },
    Failed(String),
}

pub(crate) fn dispatch(
    state: &mut RuneShellState,
    owner: OwnerId,
    plugin: &'static str,
    action: &str,
    args: &Value,
) -> Result<OperationId, ActionRefusal> {
    let mut origin = Origin::default();
    origin
        .params
        .insert(PROJECT_PARAM.to_owned(), owner.to_string());
    plugins::dispatch_tracked_plugin_action(
        state,
        plugin,
        action,
        args,
        &origin,
        OperationId::new(),
    )
}

impl<T> Save<T> {
    pub fn send(
        state: &mut RuneShellState,
        owner: OwnerId,
        plugin: &'static str,
        action: &str,
        args: &Value,
        draft: T,
    ) -> Self {
        let status = match dispatch(state, owner, plugin, action, args) {
            Ok(request) => Status::Pending { plugin, request },
            Err(_) => Status::Failed(
                "The issue save request was not sent.".to_owned(),
            ),
        };
        Self { draft, status }
    }
    pub fn pending(&self) -> bool {
        matches!(self.status, Status::Pending { .. })
    }
    pub fn finish<K: Eq + Hash>(
        saves: &mut HashMap<K, Self>,
        receipt: &heiko_ui_plugin::client_surface::PluginActionFinished,
    ) -> Option<(K, T)> {
        let matches = |_: &K, save: &mut Save<T>| {
            let Status::Pending { plugin, request } = save.status else {
                return false;
            };
            if plugin != receipt.plugin || request != receipt.request {
                return false;
            }
            if let Some(message) = &receipt.error {
                save.status = Status::Failed(message.to_owned());
                return false;
            }
            true
        };
        saves
            .extract_if(matches)
            .next()
            .map(|(key, save)| (key, save.draft))
    }
}
