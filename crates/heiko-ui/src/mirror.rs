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
    DEFAULT_MERKLE_PUT_BUDGET,
    Hash,
    canonical,
    dot::{DotContext, HlcClock},
    merkle::RootDigest,
};
use heiko_ui_client::{
    operation::{Frozen, OperationId, Outcome, Status},
    release::chunks::{ChunkAnswer, ChunkRequest},
};
use heiko_ui_plugin::{
    app::{
        App,
        ClientDelivery,
        ClientOrigin,
        ClientReply,
        ClientRequest,
        ClientUp,
        Commit,
        ExecutedLookup,
        Reply,
        Sink,
        Up,
    },
    client_services::Origin,
    wire::{Built, ViewKey, legacy_page::Request as PageActionRequest},
};
use heiko_ui_state::{
    class_a::ClassAState,
    class_b::{ClassBMerkle, ClassBMerkleIndex, ClassBMerkleMetrics},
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
    ExecutedLookup(Option<ExecutedLookup>),
    Snapshot(Reply),
    LegacyPage {
        origin: ClientOrigin,
        request: PageActionRequest,
        reply: ClientReply,
    },
    ClientService(RemoteClientRequest),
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
        generation: u64,
        domain: heiko_crdt::sync::Domain,
        target_root: Hash,
        prefixes: Vec<heiko_crdt::merkle::NibblePrefix>,
    },
    MerkleFetch {
        device: String,
        generation: u64,
        domain: heiko_crdt::sync::Domain,
        target_root: Hash,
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

pub struct RemoteClientRequest {
    pub origin: Origin,
    pub connection: u64,
    pub delivery: Option<ClientDelivery>,
    pub request: RemoteClientService,
    pub commit: Commit,
    pub reply: ClientReply,
}

pub enum RemoteClientService {
    ReleaseChunk {
        correlation: u64,
        request: ChunkRequest,
        advertised: Result<u64, ChunkAnswer>,
    },
    Read {
        correlation: u64,
        query: Box<heiko_ui_client::remote::ClientQuery>,
    },
    Command(Frozen),
    Lookup {
        correlation: u64,
        project: String,
        operation: OperationId,
    },
    Consume {
        correlation: u64,
        project: String,
        operation: OperationId,
        status: Status,
    },
}

impl RemoteClientRequest {
    fn decode(up: ClientUp) -> Option<Self> {
        let (package, request) = match canonical::decode::<ClientRequest>(
            &up.body,
        )
        .ok()?
        {
            ClientRequest::ReleaseChunk {
                correlation,
                request,
            } if up.delivery.is_none() && request.has_identity_shape() => (
                request.package.clone(),
                RemoteClientService::ReleaseChunk {
                    correlation,
                    request,
                    advertised: Err(ChunkAnswer::Unavailable),
                },
            ),
            ClientRequest::Command { package, frozen }
                if up.delivery.is_some() =>
            {
                (
                    package,
                    RemoteClientService::Command(Frozen::decode(&frozen).ok()?),
                )
            }
            ClientRequest::Read {
                correlation,
                package,
                query,
            } if up.delivery.is_none() => (
                package,
                RemoteClientService::Read {
                    correlation,
                    query: Box::new(query),
                },
            ),
            ClientRequest::Lookup {
                correlation,
                package,
                project,
                operation,
            } if up.delivery.is_none() => (
                package,
                RemoteClientService::Lookup {
                    correlation,
                    project,
                    operation,
                },
            ),
            ClientRequest::Consume {
                correlation,
                package,
                project,
                operation,
                status,
            } if up.delivery.is_none()
                && matches!(&status, Status::Terminal { version: 1, outcome } if *outcome != Outcome::Accepted) =>
            {
                (
                    package,
                    RemoteClientService::Consume {
                        correlation,
                        project,
                        operation,
                        status,
                    },
                )
            }
            _ => return None,
        };
        Some(Self {
            origin: Origin {
                host: up.origin.host,
                principal: up.origin.pairing,
                package,
            },
            connection: up.origin.connection,
            delivery: up.delivery,
            request,
            commit: up.commit,
            reply: up.reply,
        })
    }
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

    fn set_executed_lookup(&self, lookup: Option<ExecutedLookup>) {
        self.ask(Ask::ExecutedLookup(lookup));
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
            Some(PhoneUp::MerkleProbe {
                generation,
                domain,
                target_root,
                prefixes,
            }) => {
                self.ask(Ask::MerkleProbe {
                    device,
                    generation,
                    domain,
                    target_root,
                    prefixes,
                });
                commit.confirm();
            }
            Some(PhoneUp::MerkleFetch {
                generation,
                domain,
                target_root,
                keys,
            }) => {
                self.ask(Ask::MerkleFetch {
                    device,
                    generation,
                    domain,
                    target_root,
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

    fn client_up(&self, up: ClientUp) {
        if up.delivery.is_none()
            && let Ok(request) =
                canonical::decode::<PageActionRequest>(&up.body)
        {
            self.ask(Ask::LegacyPage {
                origin: up.origin,
                request,
                reply: up.reply,
            });
            up.commit.confirm();
            return;
        }
        if let Some(request) = RemoteClientRequest::decode(up) {
            self.ask(Ask::ClientService(request));
        }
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
        let answers: Vec<_> = self
            .changed_views(|key| Some(build(key)))
            .map(|(key, built, _)| (key.clone(), built))
            .collect();
        (!answers.is_empty()).then_some(HostUpdate::Views { answers })
    }

    fn changed_views<'a>(
        &'a mut self,
        mut build: impl FnMut(&ViewKey) -> Option<Built> + 'a,
    ) -> impl Iterator<Item = (&'a ViewKey, Built, &'a BTreeSet<String>)> + 'a
    {
        self.views.iter_mut().filter_map(move |(key, (kept, by))| {
            let built = build(key)?;
            (*kept != built).then(|| {
                kept.clone_from(&built);
                (key, built, &*by)
            })
        })
    }

    fn subscribed(&self, device: &str, key: &ViewKey) -> bool {
        self.views
            .get(key)
            .is_some_and(|(_, devices)| devices.contains(device))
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
    /// A service request whose origin came from the authenticated carrier.
    pub client_service: Option<RemoteClientRequest>,
    pub(crate) page_reply: Option<crate::legacy_page_actions::Delivery>,
}

impl MirrorStep {
    /// Delivers a response through the authenticated connection that requested it.
    pub async fn send_page_reply(&mut self) {
        if let Some(delivery) = self.page_reply.take() {
            let _ = delivery.send().await;
        }
    }
}

/// Pure, toolkit-free, Tokio-free reactor unifying phone mirroring across
/// desktop (`host::attach`) and headless (`serve`) hosts (ADR 0046, ADR 0072).
///
/// Owns per-phone view subscriptions ([`PhoneViewSubscriptions`]) and mirrored
/// state; dispatches `Ask` / `PhoneUp` requests, answers Class B BLAKE3 Merkle
/// probes/fetches/heartbeats, and encodes [`Synced`] updates into
/// [`heiko_ui_plugin::app::Feed`]s without touching sockets, channels, or
/// timers.
#[derive(Default)]
pub struct MirrorReactor {
    phones: PhoneViewSubscriptions,
    page_bindings: crate::legacy_page_actions::Bindings,
    mirrored: bool,
    executed_lookup: Option<ExecutedLookup>,
    merkle_index: ClassBMerkleIndex,
}

impl std::fmt::Debug for MirrorReactor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MirrorReactor")
            .field("phones", &self.phones)
            .field("mirrored", &self.mirrored)
            .field("has_executed_lookup", &self.executed_lookup.is_some())
            .field("merkle_index", &self.merkle_index)
            .finish()
    }
}

impl MirrorReactor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn merkle_metrics(&self) -> &ClassBMerkleMetrics {
        self.merkle_index.metrics()
    }

    pub fn reset_merkle_metrics(&mut self) {
        self.merkle_index.reset_metrics();
    }

    pub fn is_mirrored(&self) -> bool {
        self.mirrored
    }

    /// Toggles mirroring on or off; turning mirroring off forgets all phone
    /// subscriptions and clears any executed-intent lookup.
    pub fn set_mirrored(&mut self, mirrored: bool) {
        self.mirrored = mirrored;
        if !mirrored {
            self.phones.forget_all();
            self.page_bindings.clear();
            self.executed_lookup = None;
            self.merkle_index = ClassBMerkleIndex::new();
        }
    }

    /// Registers a lookup for each device's durably persisted executed-intent
    /// frontier (canonical CBOR `DotContext`).
    pub fn set_executed_lookup(&mut self, lookup: Option<ExecutedLookup>) {
        self.executed_lookup = lookup;
    }

    pub fn phones(&self) -> &PhoneViewSubscriptions {
        &self.phones
    }

    pub fn phones_mut(&mut self) -> &mut PhoneViewSubscriptions {
        &mut self.phones
    }

    /// Waits for and applies one request from the attached app carrier.
    pub async fn dispatch_next(
        &mut self,
        mirror: &mut Mirrored,
        target: &mut impl MirrorTarget,
    ) -> Option<(Option<Option<Sink>>, MirrorStep)> {
        let ask = mirror.asked.recv().await?;
        Some(self.handle_ask(ask, target))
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

    /// What phones are sent once the window applied `update` (#85): the
    /// update itself, then what applying it derived (`mirror_updates`, such
    /// as a host-computed title or plugin fold). Every host — `heiko serve`,
    /// the desktop window, `Host::attach_headless` — publishes through this,
    /// so phones see the same frames whichever one runs.
    pub fn publish_update(
        &mut self,
        synced: &Synced,
        update: &HostUpdate,
        derived: Vec<HostUpdate>,
    ) -> Vec<heiko_ui_plugin::app::Feed> {
        let mut feeds: Vec<_> = self.feed_update(update).into_iter().collect();
        feeds.extend(self.encode_mirror_updates(derived));
        feeds.extend(self.refresh_legacy_pages(synced));
        feeds
    }

    /// [`Self::publish_update`] for a run's streamed `event`.
    pub fn publish_event(
        &self,
        event: &RunEvent,
        derived: Vec<HostUpdate>,
    ) -> Vec<heiko_ui_plugin::app::Feed> {
        let mut feeds: Vec<_> = self
            .feed_update_owned(HostUpdate::Event(event.clone()))
            .into_iter()
            .collect();
        feeds.extend(self.encode_mirror_updates(derived));
        feeds
    }

    /// Applies `update` to `synced` and returns what phones are sent
    /// ([`Self::publish_update`]) plus any `close_run` event produced by
    /// `Synced::apply_update`.
    pub fn apply_update(
        &mut self,
        synced: &mut Synced,
        flows: &mut RunFlows,
        hlc: &mut HlcClock,
        now: u64,
        update: &HostUpdate,
    ) -> (Vec<heiko_ui_plugin::app::Feed>, Option<WorkspaceEvent>) {
        let out = synced.apply_update(flows, hlc, now, update);
        (
            self.publish_update(synced, update, out.mirror_updates),
            out.close_run,
        )
    }

    /// Applies streamed `event` to `synced` and returns what phones are sent
    /// ([`Self::publish_event`]) plus any `close_run` event produced by
    /// `Synced::apply_event`.
    pub fn apply_event(
        &self,
        synced: &mut Synced,
        flows: &mut RunFlows,
        hlc: &mut HlcClock,
        now: u64,
        event: &RunEvent,
    ) -> (Vec<heiko_ui_plugin::app::Feed>, Option<WorkspaceEvent>) {
        let out = synced.apply_event(flows, hlc, now, event);
        (self.publish_event(event, out.mirror_updates), out.close_run)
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
    /// plugin views `device` is subscribed to, reusing the incremental index.
    pub fn class_b_merkle_for(
        &mut self,
        synced: &Synced,
        device: &str,
    ) -> ClassBMerkle {
        let views = self.phones.views_for(device);
        self.merkle_index.class_b_merkle_for(synced, device, &views)
    }

    /// Computes per-device `(device, generation, RootDigest)` triples for all
    /// connected heartbeat targets using the incremental Class B Merkle index,
    /// advertising each device's own durably executed intent frontier.
    pub fn root_digests(
        &mut self,
        synced: &Synced,
    ) -> Vec<(String, u64, RootDigest)> {
        let lookup = self.executed_lookup.clone();
        self.root_digests_with_executed(synced, move |device| {
            lookup
                .as_ref()
                .and_then(|f| f(device))
                .and_then(|bytes| canonical::decode::<DotContext>(&bytes).ok())
                .unwrap_or_default()
        })
    }

    /// Pure counterpart to [`Self::root_digests`] accepting an explicit
    /// per-device executed-intent frontier resolver.
    pub fn root_digests_with_executed(
        &mut self,
        synced: &Synced,
        mut executed_for: impl FnMut(&str) -> DotContext,
    ) -> Vec<(String, u64, RootDigest)> {
        let per_device = self
            .phones
            .heartbeat_targets()
            .into_iter()
            .map(|device| {
                let executed = executed_for(&device);
                let views = self.phones.views_for(&device);
                (device, executed, views)
            })
            .collect();
        self.merkle_index.root_digests_for_devices(
            synced,
            &synced.crdt,
            per_device,
        )
    }

    /// Encodes periodic `RootHeartbeat` feeds for all heartbeat targets when
    /// mirroring is active.
    pub fn heartbeat_feeds(
        &mut self,
        synced: &Synced,
    ) -> Vec<heiko_ui_plugin::app::Feed> {
        if !self.mirrored {
            return Vec::new();
        }
        self.root_digests(synced)
            .into_iter()
            .filter_map(|(device, generation, root)| {
                let body = to_phones_owned(HostUpdate::RootHeartbeat {
                    generation,
                    root,
                })?;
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
        self.page_bindings.leave(device);
        self.merkle_index.invalidate_device(device);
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
                self.push_views_reply(target.synced(), device, keys, &mut step);
                if let Some(commit) = commit {
                    commit.confirm();
                }
            }
            PhoneUp::Event(WorkspaceEvent::DropViews(keys)) => {
                self.phones.drop_views(device, &keys);
                self.page_bindings.drop_views(device, &keys);
                if let Some(commit) = commit {
                    commit.confirm();
                }
            }
            PhoneUp::Event(event)
                if crate::legacy_page_actions::requires_binding(&event) =>
            {
                if let Some(commit) = commit {
                    commit.confirm();
                }
            }
            PhoneUp::Event(event) => {
                self.phones.see(device);
                step.events.push((event, commit));
            }
            PhoneUp::MerkleProbe {
                generation,
                domain,
                target_root,
                prefixes,
            } => {
                self.push_merkle_probe_reply(
                    device,
                    generation,
                    domain,
                    target_root,
                    &prefixes,
                    target.synced(),
                    &mut step,
                );
                if let Some(commit) = commit {
                    commit.confirm();
                }
            }
            PhoneUp::MerkleFetch {
                generation,
                domain,
                target_root,
                keys,
            } => {
                self.push_merkle_fetch_reply(
                    device,
                    generation,
                    domain,
                    target_root,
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
            Ask::ExecutedLookup(lookup) => {
                self.set_executed_lookup(lookup);
            }
            Ask::Snapshot(reply) => {
                let bytes = self.snapshot(target.synced());
                step.snapshot = Some((reply, bytes));
            }
            Ask::LegacyPage {
                origin,
                request,
                reply,
            } => {
                let (delivery, event) = self.page_bindings.handle(
                    origin,
                    request,
                    reply,
                    target.synced(),
                    |device, key| self.phones.subscribed(device, key),
                );
                step.page_reply = delivery;
                step.events.extend(event.map(|event| (event, None)));
            }
            Ask::ClientService(mut request) => {
                if let RemoteClientService::ReleaseChunk {
                    request: chunk,
                    advertised,
                    ..
                } = &mut request.request
                {
                    *advertised = target
                        .synced()
                        .catalog
                        .client_release_for_phones()
                        .filter(|notice| notice.host == request.origin.host)
                        .ok_or(ChunkAnswer::Unavailable)
                        .and_then(|notice| chunk.advertised_size(&notice));
                }
                step.client_service = Some(request);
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
                self.push_views_reply(
                    target.synced(),
                    &device,
                    keys,
                    &mut step,
                );
            }
            Ask::DropViews { device, keys } => {
                self.phones.drop_views(&device, &keys);
                self.page_bindings.drop_views(&device, &keys);
            }
            Ask::MerkleProbe {
                device,
                generation,
                domain,
                target_root,
                prefixes,
            } => {
                self.push_merkle_probe_reply(
                    &device,
                    generation,
                    domain,
                    target_root,
                    &prefixes,
                    target.synced(),
                    &mut step,
                );
            }
            Ask::MerkleFetch {
                device,
                generation,
                domain,
                target_root,
                keys,
            } => {
                self.push_merkle_fetch_reply(
                    &device,
                    generation,
                    domain,
                    target_root,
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
            Ask::Left(device) => self.leave(&device),
        }
        (None, step)
    }

    fn push_views_reply(
        &mut self,
        synced: &Synced,
        device: &str,
        keys: Vec<ViewKey>,
        step: &mut MirrorStep,
    ) {
        let update = self
            .phones
            .ask(device, keys, |key| crate::legacy_page::build(synced, key));
        step.feeds
            .extend(Self::view_feed(device.to_owned(), update));
    }

    fn refresh_legacy_pages(
        &mut self,
        synced: &Synced,
    ) -> Vec<heiko_ui_plugin::app::Feed> {
        let mut devices = BTreeMap::<_, Vec<_>>::new();
        for (key, built, subscribers) in self.phones.changed_views(|key| {
            matches!(
                key.view,
                heiko_ui_plugin::wire::View::Page { .. }
                    | heiko_ui_plugin::wire::View::Title { .. }
            )
            .then(|| crate::legacy_page::build(synced, key))
        }) {
            self.page_bindings.changed(key);
            for device in subscribers {
                devices
                    .entry(device.clone())
                    .or_default()
                    .push((key.clone(), built.clone()));
            }
        }
        devices
            .into_iter()
            .filter_map(|(device, answers)| {
                Self::view_feed(device, HostUpdate::Views { answers })
            })
            .collect()
    }

    fn view_feed(
        device: String,
        update: HostUpdate,
    ) -> Option<heiko_ui_plugin::app::Feed> {
        to_phones_owned(update).map(|body| heiko_ui_plugin::app::Feed {
            body,
            transient: true,
            target: Some(device),
        })
    }

    fn push_fresh_heartbeat(
        &mut self,
        device: &str,
        synced: &Synced,
        step: &mut MirrorStep,
    ) {
        let executed = self
            .executed_lookup
            .as_ref()
            .and_then(|lookup| lookup(device))
            .and_then(|bytes| canonical::decode::<DotContext>(&bytes).ok())
            .unwrap_or_default();
        let views = self.phones.views_for(device);
        let digests = self.merkle_index.root_digests_for_devices(
            synced,
            &synced.crdt,
            vec![(device.to_owned(), executed, views)],
        );
        if let Some((_, generation, root)) = digests.into_iter().next()
            && let Some(body) =
                to_phones_owned(HostUpdate::RootHeartbeat { generation, root })
        {
            step.feeds.push(heiko_ui_plugin::app::Feed {
                body,
                transient: true,
                target: Some(device.to_owned()),
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_merkle_probe_reply(
        &mut self,
        device: &str,
        generation: u64,
        domain: heiko_crdt::sync::Domain,
        target_root: Hash,
        prefixes: &[heiko_crdt::merkle::NibblePrefix],
        synced: &Synced,
        step: &mut MirrorStep,
    ) {
        self.phones.see(device);
        let Some(answers) = self.merkle_index.answer_probe_pinned(
            device,
            generation,
            domain,
            target_root,
            prefixes,
        ) else {
            // Requested generation was evicted or mismatched: restart cleanly
            // with a fresh RootHeartbeat for the current generation.
            self.push_fresh_heartbeat(device, synced, step);
            return;
        };
        if let Some(body) = to_phones_owned(HostUpdate::MerkleReply {
            generation,
            domain,
            target_root,
            answers,
        }) {
            step.feeds.push(heiko_ui_plugin::app::Feed {
                body,
                transient: true,
                target: Some(device.to_owned()),
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_merkle_fetch_reply(
        &mut self,
        device: &str,
        generation: u64,
        domain: heiko_crdt::sync::Domain,
        target_root: Hash,
        keys: &[Vec<u8>],
        synced: &Synced,
        step: &mut MirrorStep,
    ) {
        self.phones.see(device);
        let Some((batches, deleted)) = self.merkle_index.answer_fetch_pinned(
            device,
            generation,
            domain,
            target_root,
            keys,
            DEFAULT_MERKLE_PUT_BUDGET,
        ) else {
            self.push_fresh_heartbeat(device, synced, step);
            return;
        };
        if batches.is_empty() {
            if !deleted.is_empty()
                && let Some(body) = to_phones_owned(HostUpdate::MerklePut {
                    generation,
                    domain,
                    target_root,
                    entries: Vec::new(),
                    chunks: Vec::new(),
                    deleted,
                })
            {
                step.feeds.push(heiko_ui_plugin::app::Feed {
                    body,
                    transient: true,
                    target: Some(device.to_owned()),
                });
            }
            return;
        }
        for batch in batches {
            if let Some(body) = to_phones_owned(HostUpdate::MerklePut {
                generation,
                domain,
                target_root,
                entries: batch.entries,
                chunks: batch.chunks,
                deleted: Vec::new(),
            }) {
                step.feeds.push(heiko_ui_plugin::app::Feed {
                    body,
                    transient: true,
                    target: Some(device.to_owned()),
                });
            }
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
        step.feeds
            .extend(self.refresh_legacy_pages(target.synced()));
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

/// What phones are sent of `update`, after removing computer-only
/// data (`HostUpdate::for_phones`).
pub fn to_phones(update: &HostUpdate) -> Option<Vec<u8>> {
    to_phones_owned(update.clone())
}

/// Owned counterpart to [`to_phones`], avoiding an extra clone when the caller
/// already holds an owned [`HostUpdate`] (such as `snapshot`).
pub fn to_phones_owned(update: HostUpdate) -> Option<Vec<u8>> {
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
            | HostUpdate::Setup(
                crate::setup::SetupUpdate::ReposLoading
                    | crate::setup::SetupUpdate::Repos(_)
                    | crate::setup::SetupUpdate::ReposFailed(_)
            )
            | HostUpdate::PluginReply { .. }
            | HostUpdate::PluginFetched { .. }
            | HostUpdate::Views { .. }
            | HostUpdate::Called { .. }
            | HostUpdate::MerkleReply { .. }
            | HostUpdate::MerklePut { .. }
            | HostUpdate::RootHeartbeat { .. }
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
        !event.from_phone()
            || event.plugin().is_some_and(computer_only)
            || crate::legacy_page_actions::requires_binding(event)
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

#[cfg(test)]
mod tests {
    use heiko_crdt::dot::{Dot, DotContext, ReplicaId};

    use super::*;

    #[test]
    fn paired_phone_receives_repo_choices_and_targeted_clone_progress() {
        use heiko_remote::wire::Down;
        use heiko_ui_state::remote::machine::decode_down;

        use crate::setup::{CloneState, RepoChoice, RepoClone, SetupUpdate};

        let choice = RepoChoice {
            name: "example/lib".into(),
            description: "Library".into(),
            branch: "main".into(),
            selected: false,
            available: true,
            remote_fingerprint: None,
            pushed_at: String::new(),
            remote: Some("https://forge.example/example/lib".into()),
        };
        let list = HostUpdate::Setup(SetupUpdate::Repos(vec![choice.clone()]));
        assert!(transient(&list));
        let delivered = decode_down(Down::Transient {
            body: canonical::bytes::ByteBuf(to_phones(&list).unwrap()),
        })
        .unwrap();
        let [HostUpdate::Setup(SetupUpdate::Repos(repos))] =
            delivered.as_slice()
        else {
            panic!("expected forge repository choices: {delivered:?}")
        };
        let [repo] = repos.as_slice() else {
            panic!("expected one forge repository choice");
        };
        assert_eq!(repo.name, choice.name);
        assert_eq!(repo.description, choice.description);
        assert_eq!(repo.remote, None);
        assert!(
            repo.remote_fingerprint
                .as_ref()
                .is_some_and(|fingerprint| fingerprint.len() == 64)
        );

        let clone = RepoClone {
            name: "example/lib".into(),
            state: CloneState::Ready,
            id: None,
        };
        assert!(
            to_phones(&HostUpdate::Setup(SetupUpdate::Clone(clone.clone())))
                .is_none()
        );
        let scoped = HostUpdate::Setup(SetupUpdate::CloneForProject {
            project: "project-7".into(),
            clone,
            request: Some(uuid::Uuid::new_v4()),
        });
        assert!(!transient(&scoped));
        let delivered = decode_down(Down::Message {
            seq: 1,
            body: canonical::bytes::ByteBuf(to_phones(&scoped).unwrap()),
        })
        .unwrap();
        assert_eq!(delivered, vec![scoped]);
    }

    /// Regression for #65: `MirrorReactor::heartbeat_feeds` must advertise
    /// each paired device's actual executed-intent frontier without leaking
    /// another device's intent state or advertising a false empty frontier.
    #[test]
    fn heartbeat_feeds_advertise_per_device_executed_intent_frontier() {
        let rep_a = ReplicaId::from_bytes([1; 16]);
        let rep_b = ReplicaId::from_bytes([2; 16]);
        let mut ctx_a = DotContext::new();
        ctx_a.insert(Dot::new(rep_a, 1));
        ctx_a.insert(Dot::new(rep_a, 2));
        let mut ctx_b = DotContext::new();
        ctx_b.insert(Dot::new(rep_b, 1));

        let cbor_a = canonical::encode(&ctx_a).unwrap();
        let cbor_b = canonical::encode(&ctx_b).unwrap();

        let mut reactor = MirrorReactor::new();
        reactor.set_mirrored(true);
        reactor.set_executed_lookup(Some(Arc::new(move |device: &str| {
            match device {
                "phone-a" => Some(cbor_a.clone()),
                "phone-b" => Some(cbor_b.clone()),
                _ => None,
            }
        })));
        reactor.see("phone-a");
        reactor.see("phone-b");

        let synced = Synced::default();
        let feeds = reactor.heartbeat_feeds(&synced);
        assert_eq!(feeds.len(), 2);

        let empty_hash = canonical::hash_value(&DotContext::new()).unwrap();
        let expected_a = canonical::hash_value(&ctx_a).unwrap();
        let expected_b = canonical::hash_value(&ctx_b).unwrap();

        for feed in feeds {
            assert!(feed.transient);
            let target = feed.target.expect("targeted heartbeat");
            let HostUpdate::RootHeartbeat { root, .. } =
                canonical::decode::<HostUpdate>(&feed.body).unwrap()
            else {
                panic!("expected RootHeartbeat");
            };
            assert_ne!(
                root.intents_ack, empty_hash,
                "heartbeat for {target} must not advertise empty frontier"
            );
            match target.as_str() {
                "phone-a" => {
                    assert_eq!(root.intents_ack, expected_a);
                    assert_ne!(root.intents_ack, expected_b);
                }
                "phone-b" => {
                    assert_eq!(root.intents_ack, expected_b);
                    assert_ne!(root.intents_ack, expected_a);
                }
                other => panic!("unexpected target {other}"),
            }
        }
    }

    /// Property test for #65: across arbitrary sets of executed intent
    /// counters for two distinct phones, each phone's heartbeat digest matches
    /// its own frontier hash and never reflects the other phone's intents.
    #[hegel::test(test_cases = 150)]
    fn per_phone_heartbeat_intents_ack_is_exact_and_isolated(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let rep_a = ReplicaId::from_bytes([10; 16]);
        let rep_b = ReplicaId::from_bytes([20; 16]);
        let counters_a: Vec<u64> = tc.draw(
            gs::vecs(gs::integers::<u64>().min_value(1).max_value(20))
                .max_size(8),
        );
        let counters_b: Vec<u64> = tc.draw(
            gs::vecs(gs::integers::<u64>().min_value(1).max_value(20))
                .max_size(8),
        );

        let mut ctx_a = DotContext::new();
        for c in counters_a {
            ctx_a.insert(Dot::new(rep_a, c));
        }
        let mut ctx_b = DotContext::new();
        for c in counters_b {
            ctx_b.insert(Dot::new(rep_b, c));
        }

        let mut reactor = MirrorReactor::new();
        reactor.set_mirrored(true);
        reactor.see("phone-a");
        reactor.see("phone-b");

        let synced = Synced::default();
        let digests =
            reactor.root_digests_with_executed(&synced, |dev| match dev {
                "phone-a" => ctx_a.clone(),
                "phone-b" => ctx_b.clone(),
                _ => DotContext::new(),
            });
        let map: BTreeMap<String, RootDigest> = digests
            .into_iter()
            .map(|(dev, _, root)| (dev, root))
            .collect();
        assert_eq!(
            map["phone-a"].intents_ack,
            canonical::hash_value(&ctx_a).unwrap()
        );
        assert_eq!(
            map["phone-b"].intents_ack,
            canonical::hash_value(&ctx_b).unwrap()
        );
        if ctx_a != ctx_b {
            assert_ne!(map["phone-a"].intents_ack, map["phone-b"].intents_ack);
        }
    }
}
