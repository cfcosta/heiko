//! The window as phones mirror it (ADR 0046), the kernel's half: what
//! crosses to phones, what a phone may ask, and the window acting on it
//! as on its own. Whatever carries it to phones reaches the window only
//! through the [`App`] service this offers (heiko-phones).
//!
//! Nothing here touches the toolkit: the window's half, which answers
//! what phones ask from a workspace, is `host::attach`'s.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use heiko_agent::event::RunEvent;
use heiko_crdt::{
    canonical,
    dot::{DotContext, HlcClock},
    merkle::RootDigest,
};
use heiko_ui_plugin::{
    app::{App, Commit, Reply, Sink, Up},
    wire::{Built, ViewKey},
};
use heiko_ui_state::{
    class_a::ClassAState,
    class_b::ClassBMerkle,
    workspace::RunFlows,
};
use tokio::sync::mpsc;

pub use crate::host::attach::{answer_phone, app};
use crate::{
    phones::PhoneUp,
    update::{HostUpdate, computer_only},
    workspace::{Synced, WorkspaceEvent},
};

/// [`App`] on this computer: what plugins are given. What it is asked
/// waits for the window ([`Mirrored::attach`]).
pub struct Mirror {
    asks: mpsc::UnboundedSender<Ask>,
}

/// What the window is asked, on its own thread.
pub(crate) enum Ask {
    Mirrored(Option<Sink>),
    Snapshot(Reply),
    Event {
        device: String,
        event: WorkspaceEvent,
        commit: Option<Commit>,
    },
    Views {
        device: String,
        keys: Vec<ViewKey>,
    },
    DropViews {
        device: String,
        keys: Vec<ViewKey>,
    },
    MerkleProbe {
        device: String,
        domain: heiko_crdt::sync::Domain,
        prefixes: Vec<heiko_crdt::merkle::NibblePrefix>,
    },
    MerkleFetch {
        device: String,
        domain: heiko_crdt::sync::Domain,
        keys: Vec<Vec<u8>>,
    },
    SyncClassA {
        device: String,
        state: Box<heiko_ui_state::class_a::ClassAState>,
        commit: Option<Commit>,
    },
    Seen(String),
    Left(String),
}

/// The window's half of a [`Mirror`]: what it was asked, and where what
/// it applies goes.
pub struct Mirrored {
    pub(crate) asked: mpsc::UnboundedReceiver<Ask>,
}

impl Mirror {
    pub fn new() -> (Arc<Self>, Mirrored) {
        let (asks, asked) = mpsc::unbounded_channel();
        (Arc::new(Self { asks }), Mirrored { asked })
    }

    fn ask(&self, ask: Ask) {
        // A window that closed asks nothing more.
        let _ = self.asks.send(ask);
    }
}

impl App for Mirror {
    fn mirror(&self, sink: Option<Sink>) {
        self.ask(Ask::Mirrored(sink));
    }

    fn snapshot(&self, reply: Reply) {
        self.ask(Ask::Snapshot(reply));
    }

    fn up(&self, device: &str, body: Vec<u8>, commit: Commit) -> Up {
        let device = device.to_owned();
        match from_phone(body) {
            // The plugins' views a phone draws, built here for it, and
            // those it stopped drawing.
            Some(PhoneUp::Event(WorkspaceEvent::AskViews(keys))) => {
                self.ask(Ask::Views { device, keys });
                commit.confirm();
            }
            Some(PhoneUp::Event(WorkspaceEvent::DropViews(keys))) => {
                self.ask(Ask::DropViews { device, keys });
                commit.confirm();
            }
            Some(PhoneUp::Event(event)) => self.ask(Ask::Event {
                device,
                event,
                commit: Some(commit),
            }),
            Some(PhoneUp::MerkleProbe { domain, prefixes }) => {
                self.ask(Ask::MerkleProbe {
                    device,
                    domain,
                    prefixes,
                });
                commit.confirm();
            }
            Some(PhoneUp::MerkleFetch { domain, keys }) => {
                self.ask(Ask::MerkleFetch {
                    device,
                    domain,
                    keys,
                });
                commit.confirm();
            }
            Some(PhoneUp::SyncClassA(state)) => self.ask(Ask::SyncClassA {
                device,
                state,
                commit: Some(commit),
            }),
            Some(PhoneUp::Name(name)) => {
                self.ask(Ask::Seen(device));
                return Up::Renamed { name, commit };
            }
            None => commit.confirm(),
        }
        Up::Taken
    }

    fn left(&self, device: &str) {
        self.ask(Ask::Left(device.to_owned()));
    }
}

/// Interval between periodic BLAKE3 root heartbeats while mirrored.
pub(crate) const HEARTBEAT_INTERVAL: std::time::Duration =
    std::time::Duration::from_secs(30);

/// The phones heard from, and the plugins' views each draws, each as it
/// was last built (ADR 0046): which phones are sent a view, which views
/// are built again after a change, and which phones a heartbeat goes to.
/// Toolkit-free, so the window ([`Mirrored`]) and `heiko serve` keep
/// phones alike.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PhoneViewSubscriptions {
    /// The phones heard from since they last left.
    devices: BTreeSet<String>,
    /// Each view a phone draws, as last built, and the phones that draw
    /// it. A view no phone draws is dropped.
    views: BTreeMap<ViewKey, (Built, BTreeSet<String>)>,
}

impl PhoneViewSubscriptions {
    /// `device` was heard from.
    pub fn see(&mut self, device: &str) {
        if !self.devices.contains(device) {
            self.devices.insert(device.to_owned());
        }
    }

    /// `device` asks for `keys`: each is built with `build`, kept to
    /// build again after a change, and answered to `device`.
    pub fn ask(
        &mut self,
        device: &str,
        keys: Vec<ViewKey>,
        mut build: impl FnMut(&ViewKey) -> Built,
    ) -> HostUpdate {
        self.see(device);
        let answers: Vec<(ViewKey, Built)> = keys
            .into_iter()
            .map(|key| {
                let built = build(&key);
                let (kept, by) = self
                    .views
                    .entry(key.clone())
                    .or_insert_with(|| (built.clone(), BTreeSet::new()));
                kept.clone_from(&built);
                by.insert(device.to_owned());
                (key, built)
            })
            .collect();
        HostUpdate::Views { answers }
    }

    /// `device` no longer draws `keys`: each is built again only for
    /// the phones that still do.
    pub fn drop_views(&mut self, device: &str, keys: &[ViewKey]) {
        self.see(device);
        for key in keys {
            if let Some((_, by)) = self.views.get_mut(key) {
                by.remove(device);
                if by.is_empty() {
                    self.views.remove(key);
                }
            }
        }
    }

    /// `device` left: no view is built for it any more, and it asks
    /// again for what it draws when it comes back.
    pub fn leave(&mut self, device: &str) {
        self.devices.remove(device);
        self.views.retain(|_, (_, by)| {
            by.remove(device);
            !by.is_empty()
        });
    }

    /// No phone is connected: every phone and view is forgotten.
    pub fn forget_all(&mut self) {
        self.devices.clear();
        self.views.clear();
    }

    /// Builds every view phones draw again with `build`, and gives the
    /// answers that changed since each was last built, if any did: a
    /// view built the same is not sent again.
    pub fn rebuild(
        &mut self,
        mut build: impl FnMut(&ViewKey) -> Built,
    ) -> Option<HostUpdate> {
        let answers: Vec<(ViewKey, Built)> = self
            .views
            .iter_mut()
            .filter_map(|(key, (kept, _))| {
                let built = build(key);
                (*kept != built).then(|| {
                    kept.clone_from(&built);
                    (key.clone(), built)
                })
            })
            .collect();
        (!answers.is_empty()).then_some(HostUpdate::Views { answers })
    }

    /// The views `device` draws, as last built, without what plugins
    /// only the computer may reach put in them: what its view cache
    /// holds.
    pub fn views_for(&self, device: &str) -> BTreeMap<ViewKey, Built> {
        let drawn: BTreeMap<ViewKey, Built> = self
            .views
            .iter()
            .filter(|(_, (_, by))| by.contains(device))
            .map(|(key, (built, _))| (key.clone(), built.clone()))
            .collect();
        heiko_ui_state::class_b::strip_views_for_phones(&drawn)
    }

    /// The views phones draw, each with the phones that draw it.
    pub fn subscribers(&self) -> BTreeMap<ViewKey, BTreeSet<String>> {
        self.views
            .iter()
            .map(|(key, (_, by))| (key.clone(), by.clone()))
            .collect()
    }

    /// The phones a heartbeat goes to: those heard from, and those that
    /// draw a view.
    pub fn heartbeat_targets(&self) -> BTreeSet<String> {
        let mut targets = self.devices.clone();
        for (_, by) in self.views.values() {
            targets.extend(by.iter().cloned());
        }
        targets
    }
}

/// Host state backed by [`Synced`] that [`MirrorReactor`] reads and updates.
pub trait MirrorTarget {
    fn synced(&self) -> &Synced;
    fn apply_class_a(&mut self, state: Box<ClassAState>);
}

/// Pure side effects emitted by [`MirrorReactor`].
#[derive(Default)]
pub struct MirrorStep {
    /// Encoded feeds to deliver to phones via the active mirror sink.
    pub feeds: Vec<heiko_ui_plugin::app::Feed>,
    /// Snapshot reply callback and encoded snapshot payloads, if an
    /// [`Ask::Snapshot`] was handled.
    pub snapshot: Option<(Reply, Vec<Vec<u8>>)>,
    /// Workspace events (with optional durability [`Commit`] handles) to
    /// forward to the host driver.
    pub events: Vec<(WorkspaceEvent, Option<Commit>)>,
}

/// Pure, toolkit-free, Tokio-free reactor unifying phone mirroring across
/// desktop (`host::attach`) and headless (`serve`) hosts (ADR 0046, ADR 0072).
///
/// Owns per-phone view subscriptions ([`PhoneViewSubscriptions`]) and mirrored
/// state; dispatches `Ask` / `PhoneUp` requests, answers Class B BLAKE3 Merkle
/// probes/fetches/heartbeats, and encodes [`Synced`] updates into
/// [`heiko_ui_plugin::app::Feed`]s without touching sockets, channels, or
/// timers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MirrorReactor {
    phones: PhoneViewSubscriptions,
    mirrored: bool,
}

impl MirrorReactor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_mirrored(&self) -> bool {
        self.mirrored
    }

    /// Toggles mirroring on or off; turning mirroring off forgets all phone
    /// subscriptions.
    pub fn set_mirrored(&mut self, mirrored: bool) {
        self.mirrored = mirrored;
        if !mirrored {
            self.phones.forget_all();
        }
    }

    pub fn phones(&self) -> &PhoneViewSubscriptions {
        &self.phones
    }

    pub fn phones_mut(&mut self) -> &mut PhoneViewSubscriptions {
        &mut self.phones
    }

    /// Encodes a phone-safe snapshot of `synced`.
    pub fn snapshot(&self, synced: &Synced) -> Vec<Vec<u8>> {
        snapshot(synced)
    }

    /// Encodes a host update for broadcast to phones when mirroring is active.
    pub fn feed_update(
        &self,
        update: &HostUpdate,
    ) -> Option<heiko_ui_plugin::app::Feed> {
        if !self.mirrored {
            return None;
        }
        to_phones(update).map(|body| heiko_ui_plugin::app::Feed {
            body,
            transient: transient(update),
            target: None,
        })
    }

    /// Owned counterpart to [`Self::feed_update`].
    pub fn feed_update_owned(
        &self,
        update: HostUpdate,
    ) -> Option<heiko_ui_plugin::app::Feed> {
        if !self.mirrored {
            return None;
        }
        let is_transient = transient(&update);
        to_phones_owned(update).map(|body| heiko_ui_plugin::app::Feed {
            body,
            transient: is_transient,
            target: None,
        })
    }

    /// Applies `update` to `synced` and returns any echoed mirror feeds plus
    /// any `close_run` event produced by `Synced::apply_update`.
    pub fn apply_update(
        &self,
        synced: &mut Synced,
        flows: &mut RunFlows,
        hlc: &mut HlcClock,
        now: u64,
        update: &HostUpdate,
    ) -> (Vec<heiko_ui_plugin::app::Feed>, Option<WorkspaceEvent>) {
        let out = synced.apply_update(flows, hlc, now, update);
        let feeds = self.encode_mirror_updates(out.mirror_updates);
        (feeds, out.close_run)
    }

    /// Applies streamed `event` to `synced` and returns any echoed mirror feeds
    /// plus any `close_run` event produced by `Synced::apply_event`.
    pub fn apply_event(
        &self,
        synced: &mut Synced,
        flows: &mut RunFlows,
        hlc: &mut HlcClock,
        now: u64,
        event: &RunEvent,
    ) -> (Vec<heiko_ui_plugin::app::Feed>, Option<WorkspaceEvent>) {
        let out = synced.apply_event(flows, hlc, now, event);
        let feeds = self.encode_mirror_updates(out.mirror_updates);
        (feeds, out.close_run)
    }

    fn encode_mirror_updates(
        &self,
        updates: Vec<HostUpdate>,
    ) -> Vec<heiko_ui_plugin::app::Feed> {
        if !self.mirrored {
            return Vec::new();
        }
        updates
            .into_iter()
            .filter_map(|echoed| self.feed_update_owned(echoed))
            .collect()
    }

    /// Builds `device`'s Class B BLAKE3 Merkle view of `synced` scoped to the
    /// plugin views `device` is subscribed to.
    pub fn class_b_merkle_for(
        &self,
        synced: &Synced,
        device: &str,
    ) -> ClassBMerkle {
        let views = self.phones.views_for(device);
        ClassBMerkle::from_synced(synced, &views)
    }

    /// Computes per-device 5-domain BLAKE3 root digests for all connected
    /// heartbeat targets.
    pub fn root_digests(&self, synced: &Synced) -> Vec<(String, RootDigest)> {
        let views_by_device = self
            .phones
            .heartbeat_targets()
            .into_iter()
            .map(|device| {
                let views = self.phones.views_for(&device);
                (device, views)
            })
            .collect();
        ClassBMerkle::root_digests_for_devices(
            synced.clone(),
            &synced.crdt,
            &DotContext::new(),
            views_by_device,
        )
    }

    /// Encodes periodic `RootHeartbeat` feeds for all heartbeat targets when
    /// mirroring is active.
    pub fn heartbeat_feeds(
        &self,
        synced: &Synced,
    ) -> Vec<heiko_ui_plugin::app::Feed> {
        if !self.mirrored {
            return Vec::new();
        }
        self.root_digests(synced)
            .into_iter()
            .filter_map(|(device, root)| {
                let body = to_phones_owned(HostUpdate::RootHeartbeat(root))?;
                Some(heiko_ui_plugin::app::Feed {
                    body,
                    transient: true,
                    target: Some(device),
                })
            })
            .collect()
    }

    /// Marks `device` as heard from.
    pub fn see(&mut self, device: &str) {
        self.phones.see(device);
    }

    /// Removes `device` and its view subscriptions.
    pub fn leave(&mut self, device: &str) {
        self.phones.leave(device);
    }

    /// Pure dispatch for a decoded [`PhoneUp`] from `device`, returning feeds
    /// and host-driver events without channels or async tasks.
    pub fn handle_phone_up(
        &mut self,
        device: &str,
        up: PhoneUp,
        commit: Option<Commit>,
        target: &mut impl MirrorTarget,
    ) -> MirrorStep {
        let mut step = MirrorStep::default();
        match up {
            PhoneUp::Event(WorkspaceEvent::AskViews(keys)) => {
                self.push_views_reply(device, keys, &mut step);
                if let Some(commit) = commit {
                    commit.confirm();
                }
            }
            PhoneUp::Event(WorkspaceEvent::DropViews(keys)) => {
                self.phones.drop_views(device, &keys);
                if let Some(commit) = commit {
                    commit.confirm();
                }
            }
            PhoneUp::Event(event) => {
                self.phones.see(device);
                step.events.push((event, commit));
            }
            PhoneUp::MerkleProbe { domain, prefixes } => {
                self.push_merkle_probe_reply(
                    device,
                    domain,
                    &prefixes,
                    target.synced(),
                    &mut step,
                );
                if let Some(commit) = commit {
                    commit.confirm();
                }
            }
            PhoneUp::MerkleFetch { domain, keys } => {
                self.push_merkle_fetch_reply(
                    device,
                    domain,
                    &keys,
                    target.synced(),
                    &mut step,
                );
                if let Some(commit) = commit {
                    commit.confirm();
                }
            }
            PhoneUp::SyncClassA(state) => {
                self.push_sync_class_a(
                    device, state, commit, target, &mut step,
                );
            }
            PhoneUp::Name(_) => {
                self.phones.see(device);
                if let Some(commit) = commit {
                    commit.confirm();
                }
            }
        }
        step
    }

    /// Unified `Ask` dispatch shared by desktop (`host::attach`) and headless
    /// (`serve`). Returns `(Some(next_sink), step)` on `Ask::Mirrored(next)`.
    pub(crate) fn handle_ask(
        &mut self,
        ask: Ask,
        target: &mut impl MirrorTarget,
    ) -> (Option<Option<Sink>>, MirrorStep) {
        let mut step = MirrorStep::default();
        match ask {
            Ask::Mirrored(next) => {
                self.set_mirrored(next.is_some());
                return (Some(next), step);
            }
            Ask::Snapshot(reply) => {
                let bytes = self.snapshot(target.synced());
                step.snapshot = Some((reply, bytes));
            }
            Ask::Seen(device) => self.phones.see(&device),
            Ask::Event {
                device,
                event,
                commit,
            } => {
                self.phones.see(&device);
                step.events.push((event, commit));
            }
            Ask::Views { device, keys } => {
                self.push_views_reply(&device, keys, &mut step);
            }
            Ask::DropViews { device, keys } => {
                self.phones.drop_views(&device, &keys);
            }
            Ask::MerkleProbe {
                device,
                domain,
                prefixes,
            } => {
                self.push_merkle_probe_reply(
                    &device,
                    domain,
                    &prefixes,
                    target.synced(),
                    &mut step,
                );
            }
            Ask::MerkleFetch {
                device,
                domain,
                keys,
            } => {
                self.push_merkle_fetch_reply(
                    &device,
                    domain,
                    &keys,
                    target.synced(),
                    &mut step,
                );
            }
            Ask::SyncClassA {
                device,
                state,
                commit,
            } => {
                self.push_sync_class_a(
                    &device, state, commit, target, &mut step,
                );
            }
            Ask::Left(device) => self.phones.leave(&device),
        }
        (None, step)
    }

    fn push_views_reply(
        &mut self,
        device: &str,
        keys: Vec<ViewKey>,
        step: &mut MirrorStep,
    ) {
        let answers = self.phones.ask(device, keys, |_| Built::Nothing);
        if let Some(body) = to_phones(&answers) {
            step.feeds.push(heiko_ui_plugin::app::Feed {
                body,
                transient: true,
                target: Some(device.to_owned()),
            });
        }
    }

    fn push_merkle_probe_reply(
        &mut self,
        device: &str,
        domain: heiko_crdt::sync::Domain,
        prefixes: &[heiko_crdt::merkle::NibblePrefix],
        synced: &Synced,
        step: &mut MirrorStep,
    ) {
        self.phones.see(device);
        let answers = self
            .class_b_merkle_for(synced, device)
            .answer_probe(domain, prefixes);
        if let Some(body) =
            to_phones_owned(HostUpdate::MerkleReply { domain, answers })
        {
            step.feeds.push(heiko_ui_plugin::app::Feed {
                body,
                transient: true,
                target: Some(device.to_owned()),
            });
        }
    }

    fn push_merkle_fetch_reply(
        &mut self,
        device: &str,
        domain: heiko_crdt::sync::Domain,
        keys: &[Vec<u8>],
        synced: &Synced,
        step: &mut MirrorStep,
    ) {
        self.phones.see(device);
        let (entries, deleted) = self
            .class_b_merkle_for(synced, device)
            .answer_fetch(domain, keys);
        if let Some(body) = to_phones_owned(HostUpdate::MerklePut {
            domain,
            entries,
            deleted,
        }) {
            step.feeds.push(heiko_ui_plugin::app::Feed {
                body,
                transient: true,
                target: Some(device.to_owned()),
            });
        }
    }

    fn push_sync_class_a(
        &mut self,
        device: &str,
        state: Box<ClassAState>,
        commit: Option<Commit>,
        target: &mut impl MirrorTarget,
        step: &mut MirrorStep,
    ) {
        self.phones.see(device);
        step.events
            .push((WorkspaceEvent::SyncClassA(state.clone()), commit));
        target.apply_class_a(state);
        if let Some(body) = to_phones_owned(HostUpdate::ClassADelta(Box::new(
            target.synced().crdt.clone(),
        ))) {
            step.feeds.push(heiko_ui_plugin::app::Feed {
                body,
                transient: true,
                target: Some(device.to_owned()),
            });
        }
    }
}

/// What phones are sent of `update`: all but onboarding, which stays
/// on the computer, and what plugins only the computer may reach keep
/// (`HostUpdate::for_phones`).
pub fn to_phones(update: &HostUpdate) -> Option<Vec<u8>> {
    if matches!(update, HostUpdate::Setup(_)) {
        return None;
    }
    to_phones_owned(update.clone())
}

/// Owned counterpart to [`to_phones`], avoiding an extra clone when the caller
/// already holds an owned [`HostUpdate`] (such as `snapshot`).
pub fn to_phones_owned(update: HostUpdate) -> Option<Vec<u8>> {
    if matches!(update, HostUpdate::Setup(_)) {
        return None;
    }
    canonical::encode_wire(&update.for_phones()?)
        .inspect_err(|error| {
            eprintln!("heiko-ui: cannot send an update: {error}")
        })
        .ok()
}

/// Whether `update` answers a request, which a phone that missed it
/// asks again: an image's bytes, a plugin's reply. Not kept for phones
/// that come back, so the feed holds no image.
pub fn transient(update: &HostUpdate) -> bool {
    matches!(
        update,
        HostUpdate::Picture { .. }
            | HostUpdate::PluginReply { .. }
            | HostUpdate::PluginFetched { .. }
            | HostUpdate::Views { .. }
            | HostUpdate::Called { .. }
            | HostUpdate::MerkleReply { .. }
            | HostUpdate::MerklePut { .. }
            | HostUpdate::RootHeartbeat(..)
            | HostUpdate::ProjectWorkspaceFileDiff { .. }
    )
}

/// What a phone that needs everything is sent: what `synced` holds.
pub fn snapshot(synced: &Synced) -> Vec<Vec<u8>> {
    to_phones_owned(HostUpdate::Snapshot(Box::new(synced.clone())))
        .into_iter()
        .collect()
}

/// What a phone sent, if it is something a phone may ask. Nothing of a
/// plugin only the computer may reach gets through: no request to it,
/// and none of its entries in a phone's Class A state.
pub fn from_phone(body: Vec<u8>) -> Option<PhoneUp> {
    let blocked = |event: &WorkspaceEvent| {
        !event.from_phone() || event.plugin().is_some_and(computer_only)
    };
    match canonical::decode::<PhoneUp>(&body) {
        Ok(PhoneUp::Event(ref event)) if blocked(event) => None,
        Ok(PhoneUp::SyncClassA(mut state)) => {
            state.strip_for_phones(computer_only);
            Some(PhoneUp::SyncClassA(state))
        }
        Ok(PhoneUp::Event(WorkspaceEvent::SyncClassA(mut state))) => {
            state.strip_for_phones(computer_only);
            Some(PhoneUp::Event(WorkspaceEvent::SyncClassA(state)))
        }
        Ok(up) => Some(up),
        Err(error) => {
            eprintln!("heiko-ui: a phone sent what heiko cannot read: {error}");
            None
        }
    }
}
