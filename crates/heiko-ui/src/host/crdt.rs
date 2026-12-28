//! Host-side Class A causal delta-CRDT state (`crdt.cbor`), merging edits from
//! both the desktop window and phones by [`Hlc`] timestamp rather than arrival
//! order (ADR 0072 Phase 3).

use heiko_crdt::{
    canonical,
    dot::{Hlc, ReplicaId, WallNanos},
    egwalker::DraftSlot,
    store::JoinSemilattice as _,
    types::CausalLwwMap,
};
use heiko_ui_plugin::UiEvent;
use heiko_ui_state::{
    WorkspaceEvent,
    class_a::{ClassAState, is_draft_key, wall_nanos_at},
};
use serde_json::Value;

use super::*;

pub(crate) fn crdt_wall_nanos_at(time: std::time::SystemTime) -> WallNanos {
    wall_nanos_at(time)
}

fn now_wall() -> WallNanos {
    crdt_wall_nanos_at(std::time::SystemTime::now())
}

/// Unknown disk formats fail in the decoder, before a replica can be used.
#[derive(Clone, minicbor::Encode, minicbor::Decode)]
#[cbor(index_only)]
enum Format {
    #[n(1)]
    V1,
}

#[derive(Clone, minicbor::Encode, minicbor::Decode)]
pub(super) struct Replica {
    #[n(0)]
    format: Format,
    #[n(1)]
    pub(super) state: ClassAState,
    #[n(2)]
    hlc: heiko_crdt::dot::HlcClock,
}

/// Joins an incoming causal delta into `persisted`, or mints a local CRDT
/// delta via `fallback` when no causal delta accompanied the event.
fn merge_incoming(
    persisted: &mut Replica,
    incoming: Option<(Hlc, Option<ClassAState>)>,
    fallback: impl FnOnce(&mut ClassAState, ReplicaId, Hlc) -> ClassAState,
) -> ClassAState {
    match incoming {
        Some((stamp, Some(delta))) => {
            let now = now_wall();
            persisted.hlc.receive_wall(stamp, now);
            if let Some(max) = delta.max_hlc() {
                persisted.hlc.receive_wall(max, now);
            }
            persisted.state.join(delta.clone());
            delta
        }
        Some((stamp, None)) => {
            persisted.hlc.receive_wall(stamp, now_wall());
            let replica = persisted.hlc.replica();
            fallback(&mut persisted.state, replica, stamp)
        }
        None => {
            let stamp = persisted.hlc.tick_wall(now_wall());
            let replica = persisted.hlc.replica();
            fallback(&mut persisted.state, replica, stamp)
        }
    }
}

impl Host {
    /// Where the host's Class A CRDT state is persisted: `crdt.cbor` beside
    /// `repositories.json`.
    fn crdt_path(config: &HostConfig) -> PathBuf {
        config.repository_list.with_file_name("crdt.cbor")
    }

    pub(super) async fn load_crdt(
        config: &HostConfig,
    ) -> anyhow::Result<Replica> {
        let path = Self::crdt_path(config);
        Ok(
            match read_saved(&path, "sync state", canonical::decode::<Replica>)
                .await?
            {
                // Dots minted since the saved snapshot may have reached a
                // peer. Preserve time but never reuse the old counter space.
                Some(saved) => Replica {
                    hlc: saved.hlc.with_fresh_replica(),
                    ..saved
                },
                None => Replica {
                    format: Format::V1,
                    state: ClassAState::new(),
                    hlc: heiko_crdt::dot::HlcClock::new(ReplicaId::random()),
                },
            },
        )
    }

    /// Snapshot of the host's Class A CRDT state.
    pub fn crdt_state(&self) -> ClassAState {
        self.crdt.lock().expect("not poisoned").state.clone()
    }

    /// Persists `crdt.cbor` atomically in save order (ADR 0028).
    pub async fn save_crdt(&self) -> anyhow::Result<()> {
        let path = Self::crdt_path(&self.config);
        self.crdt_saving
            .save(
                || self.crdt.lock().expect("not poisoned").clone(),
                async move |persisted| {
                    let bytes = canonical::encode(&persisted)?;
                    super::write_atomic(&path, &bytes).await
                },
            )
            .await
    }

    /// Merges a UI state edit into `Host.crdt`, projects the winning value
    /// into `Host.ui_state` (and `slots` for slot picks), and returns the
    /// minimal [`ClassAState`] delta to broadcast to every device.
    pub fn apply_ui_crdt(
        &self,
        event: &UiEvent,
        incoming: Option<(Hlc, Option<ClassAState>)>,
    ) -> ClassAState {
        let key = (event.plugin.clone(), event.key.clone());
        let is_draft = is_draft_key(&event.plugin, &event.key)
            && matches!(
                event.value.as_ref().filter(|v| !v.is_null()),
                None | Some(Value::String(_))
            );
        let (changed, winning_value, broadcast) = {
            let mut guard = self.crdt.lock().expect("not poisoned");
            if is_draft {
                let before_slot = guard.state.drafts.get(&key).cloned();
                let before_value = before_slot
                    .as_ref()
                    .and_then(DraftSlot::as_str)
                    .map(|s| Value::String(s.to_owned()));
                let mut delta =
                    merge_incoming(&mut guard, incoming, |s, r, t| {
                        s.set_ui(
                            &event.plugin,
                            &event.key,
                            event.value.clone(),
                            r,
                            t,
                        )
                    });
                let after_slot = guard.state.drafts.get(&key);
                // Fast path: when `delta` is a direct linear extension of
                // `before_slot` (or a brand-new newer epoch), `delta` alone
                // brings every connected peer to `after_slot`. On concurrent
                // edits or stale epochs, include `after_slot` so peers
                // converge immediately in one round-trip.
                let linear_extension = DraftSlot::is_linear_extension(
                    before_slot.as_ref(),
                    delta.drafts.get(&key),
                    after_slot,
                );
                if !linear_extension && let Some(slot) = after_slot {
                    let mut drafts = std::collections::BTreeMap::new();
                    drafts.insert(key.clone(), slot.clone());
                    delta.join(ClassAState {
                        drafts,
                        ..ClassAState::default()
                    });
                }
                let value = after_slot
                    .and_then(DraftSlot::as_str)
                    .map(|s| Value::String(s.to_owned()));
                (value != before_value, value, delta)
            } else {
                let before = guard.state.ui.get(&key).cloned();
                let mut delta =
                    merge_incoming(&mut guard, incoming, |s, r, t| {
                        s.set_ui(
                            &event.plugin,
                            &event.key,
                            event.value.clone(),
                            r,
                            t,
                        )
                    });
                let after = guard.state.ui.get(&key).cloned();
                // Ensure broadcast carries the winning entry for `key` too so
                // any peer holding a stale edit converges immediately.
                let winner = ClassAState {
                    ui: CausalLwwMap::from_delta(
                        guard.state.ui.entry_delta(&key),
                    ),
                    ..ClassAState::default()
                };
                delta.join(winner);
                let value = after.as_ref().and_then(|v| v.value()).cloned();
                (after != before, value, delta)
            }
        };
        let projected = UiEvent {
            plugin: event.plugin.clone(),
            key: event.key.clone(),
            value: winning_value.clone(),
        };
        self.ui_state
            .lock()
            .expect("not poisoned")
            .apply(&projected);
        if changed && event.plugin == heiko_ui_plugin::slots::PICKS {
            self.slots.lock().expect("not poisoned").pick(
                &event.key,
                winning_value.as_ref().and_then(Value::as_str),
            );
            self.catalog_changed();
        }
        broadcast
    }

    /// The winning toggle is the only persisted record of sidebar visibility.
    pub fn mark_closed_crdt(
        &self,
        run: &RunId,
        closed: bool,
        incoming: Option<(Hlc, Option<ClassAState>)>,
    ) -> ClassAState {
        let mut guard = self.crdt.lock().expect("not poisoned");
        let mut delta = merge_incoming(&mut guard, incoming, |s, r, t| {
            s.set_closed(run, closed, r, t)
        });
        // Echo the winner even when a stale phone supplied a losing toggle.
        delta.join(ClassAState {
            closed: CausalLwwMap::from_delta(
                guard.state.closed.entry_delta(run),
            ),
            ..ClassAState::default()
        });
        delta
    }

    /// Merges a `SetDefaultModel` or `HideModel` edit into `Host.crdt`,
    /// projects winning model settings into `Host.settings`, and returns the
    /// minimal [`ClassAState`] delta to broadcast.
    pub fn apply_model_crdt(
        &self,
        event: &WorkspaceEvent,
        incoming: Option<(Hlc, Option<ClassAState>)>,
    ) -> ClassAState {
        let mut guard = self.crdt.lock().expect("not poisoned");
        let mut delta =
            merge_incoming(&mut guard, incoming, |s, r, t| match event {
                WorkspaceEvent::SetDefaultModel { agent, choice, .. } => {
                    s.set_model_default(agent, choice.clone(), r, t)
                }
                WorkspaceEvent::HideModel { id, hidden, .. } => {
                    s.set_model_hidden(id, *hidden, r, t)
                }
                _ => ClassAState::default(),
            });
        let winner = match event {
            WorkspaceEvent::SetDefaultModel { agent, .. } => ClassAState {
                model_defaults: CausalLwwMap::from_delta(
                    guard.state.model_defaults.entry_delta(agent),
                ),
                ..ClassAState::default()
            },
            WorkspaceEvent::HideModel { id, .. } => ClassAState {
                model_hidden: CausalLwwMap::from_delta(
                    guard.state.model_hidden.entry_delta(id),
                ),
                ..ClassAState::default()
            },
            _ => ClassAState::default(),
        };
        delta.join(winner);
        let mut settings = self.settings.lock().expect("not poisoned");
        guard.state.project_model_settings(&mut settings.models);
        delta
    }

    /// Joins a remote peer's Class A CRDT state into `Host.crdt` during
    /// heartbeat reconciliation, advancing the host HLC and returning
    /// `(changed, full_joined_state)` so the host can persist and reply.
    pub fn merge_class_a_crdt(
        &self,
        remote: ClassAState,
    ) -> (bool, ClassAState) {
        let mut guard = self.crdt.lock().expect("not poisoned");
        let before = guard.state.root_hash();
        if let Some(max) = remote.max_hlc() {
            guard.hlc.receive_wall(max, now_wall());
        }
        guard.state.join(remote);
        let changed = guard.state.root_hash() != before;
        let joined = guard.state.clone();
        drop(guard);
        if changed {
            {
                let mut ui = self.ui_state.lock().expect("not poisoned");
                joined.project_ui(&mut ui);
            }
            {
                let mut slots = self.slots.lock().expect("not poisoned");
                for ((plugin, key), value) in joined.ui.iter() {
                    if plugin == heiko_ui_plugin::slots::PICKS {
                        slots.pick(
                            key,
                            value.value().and_then(serde_json::Value::as_str),
                        );
                    }
                }
            }
            {
                let mut settings = self.settings.lock().expect("not poisoned");
                joined.project_model_settings(&mut settings.models);
            }
            self.catalog_changed();
        }
        (changed, joined)
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use super::*;

    #[test]
    fn restart_preserves_drafts_and_time_under_a_fresh_replica() {
        use heiko_ui_state::class_a::COMPOSER_DRAFT_PLUGIN as PLUGIN;
        let dir = tempfile::tempdir().unwrap();
        let config = crate::test_support::test_host_config(dir.path());
        let open = || {
            crate::test_support::test_host_with_config(
                crate::test_support::multi_thread_runtime(),
                config.clone(),
            )
        };
        let host = open();
        let value = Value::String("unsent".into());
        host.apply_ui_crdt(
            &UiEvent {
                plugin: PLUGIN.into(),
                key: "draft.new.personal".into(),
                value: Some(value.clone()),
            },
            None,
        );
        let before = host.crdt.lock().unwrap().hlc.last();
        host.block_on(host.save_crdt()).unwrap();
        drop(host);
        let reopened = open();
        let after = reopened.crdt.lock().unwrap().hlc.last();
        assert_eq!(
            (after.millis, after.logical),
            (before.millis, before.logical)
        );
        assert_ne!(after.replica, before.replica);
        assert_eq!(
            reopened.ui_state().get(PLUGIN, "draft.new.personal"),
            Some(&value)
        );
    }
}
