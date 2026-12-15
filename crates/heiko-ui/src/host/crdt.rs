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
    class_a::{ClassAState, PersistedClassA, is_draft_key, wall_nanos_at},
};
use serde_json::Value;

use super::*;

pub(crate) fn crdt_wall_nanos_at(time: std::time::SystemTime) -> WallNanos {
    wall_nanos_at(time)
}

fn now_wall() -> WallNanos {
    crdt_wall_nanos_at(std::time::SystemTime::now())
}

#[derive(minicbor::Encode, minicbor::Decode)]
struct StoredHostClassA {
    #[n(0)]
    version: u32,
    #[n(1)]
    state: ClassAState,
    #[n(2)]
    hlc: heiko_crdt::dot::HlcClock,
    #[n(3)]
    effect_host: Option<ReplicaId>,
}

impl StoredHostClassA {
    fn from_parts(
        class_a: PersistedClassA,
        effect_host: Option<ReplicaId>,
    ) -> Self {
        Self {
            version: class_a.version,
            state: class_a.state,
            hlc: class_a.hlc,
            effect_host,
        }
    }

    fn into_parts(self) -> (PersistedClassA, Option<ReplicaId>) {
        (
            PersistedClassA {
                version: self.version,
                state: self.state,
                hlc: self.hlc,
            },
            self.effect_host,
        )
    }
}

/// Joins an incoming causal delta into `persisted`, or mints a local CRDT
/// delta via `fallback` when no causal delta accompanied the event.
fn merge_incoming(
    persisted: &mut PersistedClassA,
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
    /// `projects.json`.
    fn crdt_path(config: &HostConfig) -> PathBuf {
        config.project_list.with_file_name("crdt.cbor")
    }

    /// Loads `crdt.cbor`, or initializes a fresh replica if absent/unreadable
    /// (backing up corrupt files to `crdt.cbor.corrupt`).
    pub(super) async fn load_crdt(
        config: &HostConfig,
    ) -> (PersistedClassA, ReplicaId) {
        let path = Self::crdt_path(config);
        let fresh = || {
            let replica = ReplicaId::random();
            (PersistedClassA::new(replica), replica)
        };
        match tokio::fs::read(&path).await {
            Ok(bytes) => match canonical::decode::<StoredHostClassA>(&bytes) {
                Ok(persisted)
                    if persisted.version
                        == heiko_ui_state::class_a::FORMAT_VERSION =>
                {
                    let (class_a, effect_host) = persisted.into_parts();
                    let host =
                        effect_host.unwrap_or_else(|| class_a.hlc.replica());
                    (class_a.reopened(), host)
                }
                Ok(persisted) => {
                    let error = format!(
                        "unsupported crdt.cbor format version {}",
                        persisted.version
                    );
                    heiko_ai::files::backup_corrupt_async(&path, &error).await;
                    fresh()
                }
                Err(error) => {
                    heiko_ai::files::backup_corrupt_async(&path, &error).await;
                    fresh()
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fresh()
            }
            Err(error) => {
                eprintln!("heiko-ui: cannot read {}: {error}", path.display());
                fresh()
            }
        }
    }

    /// The Class A replica which mints dots for this host process.
    pub fn replica_id(&self) -> ReplicaId {
        self.replica_id
    }

    /// Snapshot of the host's Class A CRDT state.
    pub fn crdt_state(&self) -> ClassAState {
        self.crdt.lock().expect("not poisoned").state.clone()
    }

    /// Persists `crdt.cbor` atomically in save order (ADR 0028).
    pub async fn save_crdt(&self) -> anyhow::Result<()> {
        let path = Self::crdt_path(&self.config);
        let effect_host = self.effect_host;
        self.crdt_saving
            .save(
                || self.crdt.lock().expect("not poisoned").clone(),
                async move |persisted| {
                    let bytes =
                        canonical::encode(&StoredHostClassA::from_parts(
                            persisted,
                            Some(effect_host),
                        ))?;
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
                let value = after.clone().flatten();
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

    /// Merges a `CloseRun` (`closed = true`) or `Say` (`closed = false`)
    /// toggle into `Host.crdt`, updates `Host.list.closed` with the winning
    /// boolean, and returns `(winning_closed, broadcast_delta)`.
    pub fn mark_closed_crdt(
        &self,
        run: &RunId,
        closed: bool,
        incoming: Option<(Hlc, Option<ClassAState>)>,
    ) -> anyhow::Result<(bool, ClassAState)> {
        let key = run.0.to_string();
        let (winning_closed, broadcast) = {
            let mut guard = self.crdt.lock().expect("not poisoned");
            let mut delta = merge_incoming(&mut guard, incoming, |s, r, t| {
                s.set_closed(run, closed, r, t)
            });
            let winner = ClassAState {
                closed: CausalLwwMap::from_delta(
                    guard.state.closed.entry_delta(&key),
                ),
                ..ClassAState::default()
            };
            delta.join(winner);
            let now_closed = guard.state.is_closed(run).unwrap_or(closed);
            (now_closed, delta)
        };
        self.mark_closed(run, winning_closed)?;
        Ok((winning_closed, broadcast))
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
        guard.state.project_model_settings(&mut settings);
        delta
    }

    /// Merges a keyed plugin run-state record into `Host.crdt`. Returns
    /// `(won, broadcast_delta)` where `won` is `true` iff this record is the
    /// new HLC winner and should be stored and folded; stale offline records
    /// return `won = false` so they never overwrite newer state.
    pub fn apply_plugin_record_crdt(
        &self,
        run: &RunId,
        plugin: &str,
        subkey: &str,
        body: &Value,
        incoming: Option<(Hlc, Option<ClassAState>)>,
    ) -> (bool, ClassAState) {
        let key = (run.0.to_string(), plugin.to_owned(), subkey.to_owned());
        let mut guard = self.crdt.lock().expect("not poisoned");
        let prev_stamp = guard
            .state
            .plugin_records
            .get_with_stamp(&key)
            .map(|(stamp, _)| stamp);
        let mut delta = merge_incoming(&mut guard, incoming, |s, r, t| {
            s.set_plugin_record(run, plugin, subkey, body.clone(), r, t)
        });
        let new_stamp = guard
            .state
            .plugin_records
            .get_with_stamp(&key)
            .map(|(stamp, _)| stamp);
        let winner = ClassAState {
            plugin_records: CausalLwwMap::from_delta(
                guard.state.plugin_records.entry_delta(&key),
            ),
            ..ClassAState::default()
        };
        delta.join(winner);
        let won = new_stamp.is_some() && new_stamp != prev_stamp;
        (won, delta)
    }

    /// Merges a `HideProject` edit into `Host.crdt` and returns the delta
    /// to broadcast.
    pub fn hide_project_crdt(
        &self,
        project: &str,
        incoming: Option<(Hlc, Option<ClassAState>)>,
    ) -> ClassAState {
        let mut guard = self.crdt.lock().expect("not poisoned");
        merge_incoming(&mut guard, incoming, |s, r, _| {
            s.hide_project(project, r)
        })
    }

    /// Removes `project` from `Host.crdt.hidden_projects` when a project
    /// hidden before is listed again, returning the delta to broadcast.
    pub fn show_project_crdt(&self, project: &str) -> ClassAState {
        let mut guard = self.crdt.lock().expect("not poisoned");
        guard.state.show_project(project)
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
                            value.as_ref().and_then(serde_json::Value::as_str),
                        );
                    }
                }
            }
            {
                let mut settings = self.settings.lock().expect("not poisoned");
                joined.project_model_settings(&mut settings);
            }
            {
                let mut cat = self.catalog_state();
                let list = &mut cat.list;
                let mut closed: std::collections::HashSet<RunId> = list
                    .closed
                    .iter()
                    .map(|id| RunId(id.clone().into()))
                    .collect();
                joined.project_closed(&mut closed);
                let mut ids: Vec<String> =
                    closed.into_iter().map(|id| id.0.to_string()).collect();
                ids.sort();
                list.closed = ids;
                // A project another interface hid while this one was
                // away is hidden here too.
                let hidden: Vec<ProjectId> = list
                    .projects
                    .iter()
                    .filter(|project| {
                        joined.hidden_projects.contains(&project.id.0)
                    })
                    .map(|project| project.id.clone())
                    .collect();
                for id in hidden {
                    list.hide_project(&id, true);
                }
            }
            self.catalog_changed();
            self.notify_all_project_megamerges();
        }
        (changed, joined)
    }
}
