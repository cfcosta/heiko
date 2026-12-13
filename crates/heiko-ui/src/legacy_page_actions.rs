//! Device-local bindings for the legacy read-only page transport.

use std::collections::BTreeMap;

use heiko_crdt::canonical;
use heiko_ui_plugin::{
    app::{ClientOrigin, ClientReply, ClientReplyError},
    wire::{
        Built,
        View,
        ViewKey,
        legacy_page::{Answer, Reply, Request},
    },
};
use heiko_ui_state::{
    plugins::registry,
    workspace::{Synced, WorkspaceEvent},
};
use serde_json::Value;

#[derive(Default, Debug)]
pub(crate) struct Bindings {
    devices: BTreeMap<String, Frame>,
}

#[derive(Debug)]
struct Frame {
    origin: ClientOrigin,
    key: ViewKey,
    revision: heiko_crdt::Hash,
    intents: BTreeMap<String, Value>,
}

pub struct Delivery {
    pub send: ClientReply,
    pub correlation: u64,
    pub body: Vec<u8>,
}

impl Delivery {
    pub async fn send(self) -> Result<(), ClientReplyError> {
        (self.send)(self.correlation, self.body).await
    }
}

impl Bindings {
    pub(crate) fn clear(&mut self) {
        self.devices.clear();
    }

    pub(crate) fn leave(&mut self, device: &str) {
        self.devices.remove(device);
    }

    pub(crate) fn drop_views(&mut self, device: &str, keys: &[ViewKey]) {
        if self
            .devices
            .get(device)
            .is_some_and(|frame| keys.contains(&frame.key))
        {
            self.leave(device);
        }
    }

    pub(crate) fn changed(&mut self, key: &ViewKey) {
        self.devices.retain(|_, frame| &frame.key != key);
    }

    pub(crate) fn handle(
        &mut self,
        origin: ClientOrigin,
        request: Request,
        send: ClientReply,
        synced: &Synced,
        subscribed: impl FnOnce(&str, &ViewKey) -> bool,
    ) -> (Option<Delivery>, Option<WorkspaceEvent>) {
        let device = origin.pairing.clone();
        let (correlation, key, answer, event) = match request {
            Request::Bind {
                correlation,
                key,
                base,
            } => {
                self.leave(&device);
                let answer = subscribed(&device, &key)
                    .then(|| self.bind(origin, &key, base, synced))
                    .flatten()
                    .unwrap_or(Answer::Unavailable);
                (correlation, key, answer, None)
            }
            Request::Invoke {
                correlation,
                key,
                handle,
            } => {
                let event = subscribed(&device, &key)
                    .then(|| self.invoke(&origin, &key, &handle, synced))
                    .flatten();
                let answer = if event.is_some() {
                    Answer::Accepted
                } else {
                    Answer::Unavailable
                };
                (correlation, key, answer, event)
            }
        };
        let reply = canonical::encode(&Reply {
            key: key.clone(),
            answer,
        })
        .ok()
        .filter(|body| body.len() <= heiko_remote::wire::MAX_CLIENT_REPLY);
        let body = if let Some(body) = reply {
            body
        } else {
            self.drop_views(&device, std::slice::from_ref(&key));
            let Ok(body) = canonical::encode(&Reply {
                key,
                answer: Answer::Unavailable,
            }) else {
                return (None, None);
            };
            body
        };
        (
            Some(Delivery {
                send,
                correlation,
                body,
            }),
            event,
        )
    }

    fn bind(
        &mut self,
        origin: ClientOrigin,
        key: &ViewKey,
        base: String,
        synced: &Synced,
    ) -> Option<Answer> {
        let View::Page { plugin, page, .. } = &key.view else {
            return None;
        };
        let erased = registry().get(plugin)?;
        let raw = crate::legacy_page::build_unprojected(synced, key);
        let revision = canonical::hash_value(&raw).ok()?;
        let Built::Page { tree, framed } = raw else {
            return None;
        };
        let readonly = Built::Page {
            tree: tree.clone().into_read_only(),
            framed,
        };
        if view_digest(&readonly)? != base {
            return None;
        }
        let mut intents = BTreeMap::new();
        let interactive =
            tree.with_bound_phone_controls(&mut |action, args| {
                let intent =
                    erased.bound_phone_page_action(page, action, args)?;
                let token = uuid::Uuid::new_v4().to_string();
                intents.insert(token.clone(), intent);
                Some(token)
            });
        if intents.is_empty() {
            return None;
        }
        self.devices.insert(
            origin.pairing.clone(),
            Frame {
                origin,
                key: key.clone(),
                revision,
                intents,
            },
        );
        Some(Answer::Bound {
            base,
            tree: interactive,
        })
    }

    fn invoke(
        &mut self,
        origin: &ClientOrigin,
        key: &ViewKey,
        handle: &str,
        synced: &Synced,
    ) -> Option<WorkspaceEvent> {
        let frame = self.devices.get_mut(&origin.pairing)?;
        if &frame.origin != origin || &frame.key != key {
            return None;
        }
        let intent = frame.intents.remove(handle)?;
        let revision = canonical::hash_value(
            &crate::legacy_page::build_unprojected(synced, key),
        )
        .ok()?;
        if frame.revision != revision {
            self.leave(&origin.pairing);
            return None;
        }
        let View::Page { plugin, .. } = &key.view else {
            return None;
        };
        for frame in self.devices.values_mut() {
            if frame.key.view.plugin() == Some(plugin.as_str()) {
                frame.intents.retain(|_, pending| pending != &intent);
            }
        }
        Some(WorkspaceEvent::PluginAct {
            plugin: plugin.clone(),
            action: intent,
            asker: None,
            setup_scope: None,
            request: None,
        })
    }
}

pub(crate) fn view_digest(built: &Built) -> Option<String> {
    canonical::hash_value(built)
        .ok()
        .map(|hash| canonical::hex_encode(&hash))
}

/// The old raw phone event is never a substitute for a bound page click.
pub(crate) fn requires_binding(event: &WorkspaceEvent) -> bool {
    use heiko_ui_state::plugins::PluginCall;
    let (plugin, intent) = match event {
        WorkspaceEvent::PluginAct { plugin, action, .. } => (plugin, action),
        WorkspaceEvent::PluginCall {
            plugin,
            call: PluginCall::Action { args, .. },
            ..
        } => (plugin, args),
        _ => return false,
    };
    registry()
        .get(plugin)
        .is_some_and(|plugin| plugin.requires_phone_page_binding(intent))
}
