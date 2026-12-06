//! The phone's side (decision 0013): in place of a host, a remote pairs
//! with the heiko on a computer, applies what that heiko's host applies, and
//! sends up what the person does here.
//!
//! The network runs on the remote's own tokio runtime; what it learns
//! comes back to GPUI over a channel, as the host's run events do.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use gpui::{App, Entity, Task, WeakEntity};
use heiko_crdt::canonical;
use heiko_remote::{
    Address,
    ClientError,
    Credentials,
    DotContext,
    Down,
    FeedCursor,
    Fingerprint,
    PairingCode,
    PairingSecret,
    Refusal,
    ReplicaId,
    Sender,
    client,
    outbox::Outbox,
};
use tokio::{
    runtime::Runtime,
    sync::{Notify, mpsc, watch},
    task::AbortHandle,
};

use crate::{
    blobs::{BLOBS_DIR, BlobCache},
    class_a::PersistedClassA,
    class_b::PersistedReplica,
    pairing::{Computer, PairRequest, PairStep, PairingUpdate, Progress},
    phones::PhoneUp,
    update::HostUpdate,
    workspace::{Workspace, WorkspaceEvent},
};

/// Tries in a row before the phone says it cannot reach the computer;
/// it keeps trying after.
const TRIES: u32 = 3;

/// What the phone brings that heiko-ui cannot do itself.
#[derive(Clone)]
pub struct Platform {
    /// An app-private directory for the phone's credentials.
    pub dir: PathBuf,
    /// Opens the camera and reads a QR code: its text, None if the
    /// person backed out, or what went wrong, in words. Runs off the UI
    /// thread and may block.
    pub scan: Arc<dyn Fn() -> Result<Option<String>, String> + Send + Sync>,
    /// The phone's name, for the computer's list.
    pub name: String,
}

/// What the network learned, for the UI thread.
enum News {
    Pairing(PairingUpdate),
    Apply(HostUpdate),
    /// The camera closed without a code.
    ScanCancelled,
    Paired(Credentials, client::Connection, std::io::Result<()>),
    Connected(Sender, Computer, DotContext),
    /// The computer took the requests up to this one.
    Taken(u64),
    /// The connection closed; the session connects again.
    Disconnected,
    Revoked(Credentials),
}

/// Who news is from: the session or the pairing attempt it numbers.
/// News from one the phone stopped is dropped as it arrives, so a
/// session aborted for another computer, or a pairing cancelled, says
/// nothing after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum From {
    Session(u64),
    Pairing(u64),
}

/// What a session or a pairing attempt tells the UI thread.
#[derive(Clone)]
struct Tell {
    news: mpsc::UnboundedSender<(From, News)>,
    from: From,
}

impl Tell {
    fn send(&self, news: News) {
        let _ = self.news.send((self.from, news));
    }
}

struct State {
    runtime: Runtime,
    platform: Platform,
    news: mpsc::UnboundedSender<(From, News)>,
    /// The session's and pairing attempt's going on: news from any
    /// other is stale.
    numbers: Numbers,
    credentials: Option<Credentials>,
    /// The connection's sender while connected.
    sender: Option<Sender>,
    /// What the person asked here that the computer has not taken: sent
    /// again on each connection, until it is.
    outbox: Outbox,
    /// A typed address and code, until the certificate is compared.
    typed: Option<(Address, PairingSecret)>,
    /// A pairing under way, to stop on Cancel.
    pairing: Option<AbortHandle>,
    /// The session with the paired computer.
    session: Option<AbortHandle>,
    /// Wakes a session waiting to try again.
    retry: Arc<Notify>,
    /// Coalesced background disk writer for `replica.cbor` and `outbox.cbor`
    /// so the GPUI UI thread never blocks on `fsync` (ADR 0028).
    disk: DiskSaver,
    _news: Option<Task<()>>,
}

struct CoalescedWriter<T> {
    tx: Option<watch::Sender<Option<T>>>,
    done: Option<std::sync::mpsc::Receiver<()>>,
}

impl<T> Default for CoalescedWriter<T> {
    fn default() -> Self {
        Self {
            tx: None,
            done: None,
        }
    }
}

impl<T: Clone + Send + Sync + 'static> CoalescedWriter<T> {
    fn start<F, Fut>(runtime: &Runtime, write: F) -> Self
    where
        F: Fn(T) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send,
    {
        let (tx, mut rx) = watch::channel::<Option<T>>(None);
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            while rx.changed().await.is_ok() {
                let next = rx.borrow_and_update().clone();
                if let Some(value) = next {
                    write(value).await;
                }
            }
            if rx.has_changed().unwrap_or(false) {
                let next = rx.borrow_and_update().clone();
                if let Some(value) = next {
                    write(value).await;
                }
            }
            let _ = done_tx.send(());
        });
        Self {
            tx: Some(tx),
            done: Some(done_rx),
        }
    }

    fn save(&self, value: T) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Some(value));
        }
    }

    fn flush(&mut self) {
        self.tx.take();
        if let Some(done) = self.done.take() {
            let _ = done.recv_timeout(Duration::from_secs(2));
        }
    }
}

trait UpSink: Send + 'static {
    fn send_up(&self, up: heiko_remote::Up);
}

impl UpSink for Sender {
    fn send_up(&self, up: heiko_remote::Up) {
        let _ = self.send(up);
    }
}

#[cfg(test)]
impl UpSink for std::sync::mpsc::Sender<heiko_remote::Up> {
    fn send_up(&self, up: heiko_remote::Up) {
        let _ = self.send(up);
    }
}

struct OutboxWrite<S: UpSink = Sender> {
    snapshot: Outbox,
    /// Frames transmitted ONLY after `snapshot` is durably persisted to
    /// `outbox.cbor`, preventing counter reuse across a crash before flush.
    then_send: Option<(S, Vec<heiko_remote::Up>)>,
}

struct OutboxWriter<S: UpSink = Sender> {
    tx: Option<mpsc::UnboundedSender<OutboxWrite<S>>>,
    done: Option<std::sync::mpsc::Receiver<()>>,
}

impl<S: UpSink> Default for OutboxWriter<S> {
    fn default() -> Self {
        Self {
            tx: None,
            done: None,
        }
    }
}

impl<S: UpSink> OutboxWriter<S> {
    fn start(runtime: &Runtime, dir: PathBuf) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<OutboxWrite<S>>();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            while let Some(first) = rx.recv().await {
                let mut latest = first.snapshot;
                let mut to_send = Vec::new();
                if let Some(batch) = first.then_send {
                    to_send.push(batch);
                }
                while let Ok(more) = rx.try_recv() {
                    latest = more.snapshot;
                    if let Some(batch) = more.then_send {
                        to_send.push(batch);
                    }
                }
                match latest.store_async(&dir).await {
                    Ok(()) => {
                        for (sender, frames) in to_send {
                            for frame in frames {
                                sender.send_up(frame);
                            }
                        }
                    }
                    Err(error) => {
                        eprintln!("heiko: could not save outbox: {error}");
                    }
                }
            }
            let _ = done_tx.send(());
        });
        Self {
            tx: Some(tx),
            done: Some(done_rx),
        }
    }

    fn save_and_send(
        &self,
        snapshot: Outbox,
        then_send: Option<(S, Vec<heiko_remote::Up>)>,
    ) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(OutboxWrite {
                snapshot,
                then_send,
            });
        } else if let Some((sender, frames)) = then_send {
            for frame in frames {
                sender.send_up(frame);
            }
        }
    }

    fn flush(&mut self) {
        self.tx.take();
        if let Some(done) = self.done.take() {
            let _ = done.recv_timeout(Duration::from_secs(2));
        }
    }
}

#[derive(Default)]
struct DiskSaver {
    replica: CoalescedWriter<PersistedReplica>,
    outbox: OutboxWriter,
}

impl DiskSaver {
    fn start(runtime: &Runtime, dir: PathBuf) -> Self {
        let replica_dir = dir.clone();
        let replica =
            CoalescedWriter::start(runtime, move |r: PersistedReplica| {
                let dir = replica_dir.clone();
                async move {
                    let _ = r.store_async(&dir).await;
                }
            });
        let outbox = OutboxWriter::start(runtime, dir);
        Self { replica, outbox }
    }

    fn save_replica(&self, replica: PersistedReplica) {
        self.replica.save(replica);
    }

    fn save_outbox(&self, outbox: Outbox) {
        self.outbox.save_and_send(outbox, None);
    }

    fn save_outbox_and_send(
        &self,
        outbox: Outbox,
        then_send: Option<(Sender, Vec<heiko_remote::Up>)>,
    ) {
        self.outbox.save_and_send(outbox, then_send);
    }

    fn flush(&mut self) {
        self.replica.flush();
        self.outbox.flush();
    }
}

/// The numbers of the session and the pairing attempt going on.
#[derive(Debug, Default)]
struct Numbers {
    session: u64,
    pairing: u64,
}

impl Numbers {
    /// Whether news `from` comes from the session or pairing attempt
    /// still going.
    fn current(&self, from: From) -> bool {
        match from {
            From::Session(number) => number == self.session,
            From::Pairing(number) => number == self.pairing,
        }
    }

    /// A new session, in place of any other.
    fn session(&mut self) -> From {
        self.session += 1;
        From::Session(self.session)
    }

    /// A new pairing attempt, in place of any other.
    fn pairing(&mut self) -> From {
        self.pairing += 1;
        From::Pairing(self.pairing)
    }
}

/// File name of the phone's persisted credentials (canonical binary CBOR).
pub const CREDENTIALS_FILE: &str = "remote.cbor";

/// Where the phone keeps its credentials.
fn credentials_path(dir: &Path) -> PathBuf {
    dir.join(CREDENTIALS_FILE)
}

/// The credentials the phone kept in `dir`, if it paired.
pub fn load(dir: &Path) -> Option<Credentials> {
    let path = credentials_path(dir);
    let bytes = std::fs::read(&path).ok()?;
    match canonical::decode(&bytes) {
        Ok(credentials) => Some(credentials),
        Err(error) => {
            heiko_ai::files::backup_corrupt(&path, &error);
            None
        }
    }
}

/// Keeps `credentials` in `dir`, or forgets them. They take the old
/// ones' place in one rename, owner-only: a phone killed while it writes
/// keeps the old ones or the new, never half of either.
pub fn store(
    dir: &Path,
    credentials: Option<&Credentials>,
) -> std::io::Result<()> {
    let path = credentials_path(dir);
    match credentials {
        Some(credentials) => {
            let bytes = canonical::encode(credentials)
                .map_err(|error| std::io::Error::other(error.to_string()))?;
            heiko_ai::files::write_private(&path, &bytes)
        }
        None => match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(error)
            }
            _ => Ok(()),
        },
    }
}

/// Async counterpart to [`store`], running through tokio's files so the
/// UI thread never blocks on disk I/O or `sync_all`.
pub async fn store_async(
    dir: &Path,
    credentials: Option<&Credentials>,
) -> std::io::Result<()> {
    let path = credentials_path(dir);
    match credentials {
        Some(credentials) => {
            let bytes = canonical::encode(credentials)
                .map_err(|error| std::io::Error::other(error.to_string()))?;
            heiko_ai::files::write_private_async(&path, &bytes).await
        }
        None => match tokio::fs::remove_file(path).await {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(error)
            }
            _ => Ok(()),
        },
    }
}

fn computer(credentials: &Credentials) -> Computer {
    Computer {
        name: credentials.host.clone(),
        address: credentials.address.clone(),
        fingerprint: credentials.fingerprint,
        via: heiko_remote::reach(&credentials.address.host).map(str::to_owned),
    }
}

/// Connects `workspace` to the computer this phone paired with, or opens
/// pairing if it has none.
pub fn connect(
    platform: Platform,
    workspace: &Entity<Workspace>,
    cx: &mut App,
) {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            workspace.update(cx, |ws, cx| {
                ws.show_alert(
                    "heiko could not start its network",
                    error.to_string(),
                    cx,
                )
            });
            return;
        }
    };
    // The phone draws plugins' views as the computer builds them (ADR
    // 0046).
    workspace.update(cx, |ws, _| ws.draw_remote_views());
    let (news, mut arrivals) = mpsc::unbounded_channel();
    let credentials = load(&platform.dir);
    let mut outbox = Outbox::load(&platform.dir);
    // The app closed between a pairing and its news: what it kept is
    // another computer's, and none of it merges into this one's.
    let switched = credentials
        .as_ref()
        .is_some_and(|creds| outbox.bind_host(creds.host_id));
    let blobs = BlobCache::open(platform.dir.join(BLOBS_DIR));
    let persisted_replica = (!switched)
        .then(|| PersistedReplica::load(&platform.dir))
        .flatten();
    workspace.update(cx, |ws, cx| {
        ws.set_blob_cache(blobs);
        if let Some(replica) = persisted_replica {
            ws.restore_replica(replica, cx);
        } else {
            // A fresh replica id: the outbox may still hold dots this
            // phone minted under an earlier one.
            ws.restore_class_a(PersistedClassA::new(ReplicaId::random()), cx);
        }
    });
    let unsent = outbox.len();
    let name = platform.name.clone();
    let disk = DiskSaver::start(&runtime, platform.dir.clone());
    let state = Rc::new(RefCell::new(State {
        runtime,
        platform,
        news,
        numbers: Numbers::default(),
        credentials: credentials.clone(),
        sender: None,
        outbox,
        typed: None,
        pairing: None,
        session: None,
        retry: Arc::default(),
        disk,
        _news: None,
    }));

    if switched {
        let kept = state.borrow().outbox.clone();
        state.borrow().disk.save_outbox(kept);
        persist_replica(&state, workspace, cx);
    }

    let (reader, entity) = (state.clone(), workspace.downgrade());
    let task = cx.spawn(async move |cx| {
        while let Some((from, news)) = arrivals.recv().await {
            if !reader.borrow().numbers.current(from) {
                continue;
            }
            if cx.update(|cx| arrive(&reader, &entity, news, cx)).is_none() {
                return;
            }
        }
    });
    state.borrow_mut()._news = Some(task);

    let events = Rc::downgrade(&state);
    cx.subscribe(workspace, move |workspace, event: &WorkspaceEvent, cx| {
        if let Some(state) = events.upgrade() {
            act(&state, &workspace, event, cx)
        }
    })
    .detach();
    // The remote lives as long as its window: once the window is gone,
    // the phone reaches its computer no more.
    let stopping = Rc::downgrade(&state);
    cx.observe_release(workspace, move |_, _| {
        if let Some(state) = stopping.upgrade() {
            stop(&state);
        }
    })
    .detach();

    workspace.update(cx, |ws, cx| {
        ws.set_phone_name(name, cx);
        match &credentials {
            Some(credentials) => {
                ws.update_pairing(
                    PairingUpdate::Reaching {
                        address: credentials.address.clone(),
                    },
                    cx,
                );
                if unsent > 0 {
                    ws.update_pairing(PairingUpdate::Unsent(unsent), cx);
                }
            }
            None => ws.start_pairing(PairStep::Welcome, cx),
        }
    });
    if let Some(credentials) = credentials {
        start_session(&state, credentials, None);
    }
}

/// Stops the session, any pairing and the news from them, so the
/// remote's state, and its runtime with it, can go.
fn stop(state: &Rc<RefCell<State>>) {
    let mut state = state.borrow_mut();
    for work in [state.session.take(), state.pairing.take()]
        .into_iter()
        .flatten()
    {
        work.abort();
    }
    state.sender = None;
    let mut disk = std::mem::take(&mut state.disk);
    disk.flush();
    let news = state._news.take();
    drop(state);
    drop(news);
}

/// Applies what the network learned. None once the workspace is gone.
fn arrive(
    state: &Rc<RefCell<State>>,
    workspace: &WeakEntity<Workspace>,
    news: News,
    cx: &mut App,
) -> Option<()> {
    let workspace = workspace.upgrade()?;
    match news {
        News::Pairing(update) => {
            workspace.update(cx, |ws, cx| ws.update_pairing(update, cx))
        }
        News::Apply(HostUpdate::RootHeartbeat(host_root)) => {
            let (local_root, crdt_snapshot) = {
                let ws = workspace.read(cx);
                let local = ws.class_b_merkle();
                let root = local.root_digest(ws.crdt(), &DotContext::new());
                let crdt = (root.crdt_state != host_root.crdt_state)
                    .then(|| ws.crdt().clone());
                (root, crdt)
            };
            if let Some(crdt) = crdt_snapshot {
                send(state, PhoneUp::SyncClassA(Box::new(crdt)));
            }
            let mut probes = Vec::new();
            if local_root.catalog != host_root.catalog {
                probes.push(heiko_crdt::sync::Domain::Catalog);
            }
            if local_root.runs != host_root.runs {
                probes.push(heiko_crdt::sync::Domain::Runs);
            }
            if local_root.views != host_root.views {
                probes.push(heiko_crdt::sync::Domain::Views);
            }
            for domain in probes {
                send(
                    state,
                    PhoneUp::MerkleProbe {
                        domain,
                        prefixes: vec![heiko_crdt::merkle::NibblePrefix::root()],
                    },
                );
            }
        }
        News::Apply(HostUpdate::MerkleReply { domain, answers }) => {
            let mut merkle = workspace.read(cx).class_b_merkle();
            let step = heiko_crdt::sync::reconcile_merkle_reply(
                merkle.map_mut(domain),
                &answers,
            );
            if !step.deleted_keys.is_empty() {
                workspace.update(cx, |ws, cx| {
                    let _ = ws.apply_merkle_domain(domain, &merkle, cx);
                });
                persist_replica(state, &workspace, cx);
            }
            if !step.next_probes.is_empty() {
                send(
                    state,
                    PhoneUp::MerkleProbe {
                        domain,
                        prefixes: step.next_probes,
                    },
                );
            }
            if !step.fetch_keys.is_empty() {
                send(
                    state,
                    PhoneUp::MerkleFetch {
                        domain,
                        keys: step.fetch_keys,
                    },
                );
            }
        }
        News::Apply(HostUpdate::MerklePut {
            domain,
            entries,
            deleted,
        }) => {
            let mut merkle = workspace.read(cx).class_b_merkle();
            merkle.apply_put(domain, entries, &deleted);
            workspace.update(cx, |ws, cx| {
                let _ = ws.apply_merkle_domain(domain, &merkle, cx);
            });
            persist_replica(state, &workspace, cx);
        }
        News::Apply(update) => {
            let persist = matches!(
                update,
                HostUpdate::Snapshot(_)
                    | HostUpdate::ClassADelta(_)
                    | HostUpdate::Views { .. }
                    | HostUpdate::Catalog(_)
                    | HostUpdate::History(_)
                    | HostUpdate::Run(_)
                    | HostUpdate::PluginRecord { .. }
                    | HostUpdate::PluginFolded { .. }
            );
            workspace.update(cx, |ws, cx| ws.apply(update, cx));
            if persist {
                persist_replica(state, &workspace, cx);
            }
        }
        News::ScanCancelled => workspace.update(cx, |ws, cx| {
            ws.update_pairing(PairingUpdate::Progress(Progress::Idle), cx);
            ws.back(cx);
        }),
        News::Paired(credentials, connection, stored) => {
            let computer = computer(&credentials);
            let (switched, unsent) = {
                let mut state = state.borrow_mut();
                state.credentials = Some(credentials.clone());
                // Re-pairing with the same computer preserves pending
                // requests (pruning any already executed); switching to a
                // different computer drops the old computer's requests.
                let switched = state.outbox.bind_host(credentials.host_id);
                state.outbox.acknowledge(connection.executed());
                state.disk.save_outbox(state.outbox.clone());
                (switched, state.outbox.len())
            };
            if switched {
                workspace.update(cx, |ws, _| ws.reset_crdt());
                persist_replica(state, &workspace, cx);
            }
            start_session(state, credentials, Some(connection));
            workspace.update(cx, |ws, cx| {
                ws.update_pairing(PairingUpdate::Paired(computer), cx);
                ws.update_pairing(PairingUpdate::Unsent(unsent), cx);
                if let Err(error) = stored {
                    ws.show_alert(
                        "Paired, but heiko could not save it",
                        format!("The phone will pair again next time: {error}"),
                        cx,
                    );
                }
            });
        }
        News::Connected(sender, computer, executed) => {
            let unsent = {
                let mut state = state.borrow_mut();
                state.sender = Some(sender.clone());
                state.outbox.acknowledge(&executed);
                // What the computer did not take yet, again, in order,
                // transmitted only after `outbox.cbor` is durably persisted.
                let pending: Vec<_> = state.outbox.pending().collect();
                let then_send =
                    (!pending.is_empty()).then_some((sender, pending));
                state
                    .disk
                    .save_outbox_and_send(state.outbox.clone(), then_send);
                state.outbox.len()
            };
            workspace.update(cx, |ws, cx| {
                ws.update_pairing(PairingUpdate::Connected(computer), cx);
                ws.update_pairing(PairingUpdate::Unsent(unsent), cx);
            });
        }
        News::Taken(up) => {
            {
                let mut state = state.borrow_mut();
                state.outbox.taken(up);
                state.disk.save_outbox(state.outbox.clone());
            }
            show_unsent(state, &workspace, cx);
        }
        News::Disconnected => state.borrow_mut().sender = None,
        News::Revoked(credentials) => {
            // Keep the durable outbox (tagged with `target_host`) so
            // re-pairing with the same computer delivers unexecuted requests
            // once without duplicating executed ones; pairing with another
            // computer drops them via `bind_host`.
            let mut state = state.borrow_mut();
            state.credentials = None;
            state.sender = None;
            drop(state);
            workspace.update(cx, |ws, cx| {
                ws.update_pairing(PairingUpdate::Unsent(0), cx);
                ws.start_pairing(PairStep::Welcome, cx);
                ws.show_alert(
                    format!("{} no longer knows this phone", credentials.host),
                    "It was revoked on the computer. Pair it again with a new \
                     code.",
                    cx,
                );
            });
        }
    }
    Some(())
}

/// Schedules coalesced async persistence of the phone's offline replica
/// (`replica.cbor`) off the GPUI UI thread (ADR 0028).
fn persist_replica(
    state: &Rc<RefCell<State>>,
    workspace: &Entity<Workspace>,
    cx: &App,
) {
    let replica = workspace.read(cx).persisted_replica();
    state.borrow().disk.save_replica(replica);
}

/// Sends `up` to the computer.
///
/// Ephemeral read-only queries (`AskViews`, `DropViews`, `Picture`,
/// `PluginFetch`, `MerkleProbe`, `MerkleFetch`) go directly over the active
/// connection without touching `Outbox` or host `phones.cbor`. Durable intents
/// and Class A deltas are queued in `Outbox` and persisted asynchronously so
/// edits made while offline survive restarts (ADR 0072).
fn send(state: &Rc<RefCell<State>>, up: PhoneUp) {
    let Some(body) = to_computer(&up) else { return };
    let mut state = state.borrow_mut();
    if up.is_ephemeral() {
        if let Some(sender) = &state.sender {
            let _ = sender.send(heiko_remote::Up::Ephemeral { body });
        }
        return;
    }
    let up = state.outbox.push(body);
    let then_send = state.sender.clone().map(|sender| (sender, vec![up]));
    // Persist `outbox.cbor` before transmitting `up` on the wire so a crash
    // before disk flush can never cause a counter already executed by the
    // host to be reused offline on restart.
    state
        .disk
        .save_outbox_and_send(state.outbox.clone(), then_send);
}

/// Says how many requests wait for the computer.
fn show_unsent(
    state: &Rc<RefCell<State>>,
    workspace: &Entity<Workspace>,
    cx: &mut App,
) {
    let unsent = state.borrow().outbox.len();
    workspace.update(cx, |ws, cx| {
        ws.update_pairing(PairingUpdate::Unsent(unsent), cx)
    });
}

/// What the phone sends the computer of `up`.
pub fn to_computer(up: &PhoneUp) -> Option<heiko_remote::Payload> {
    heiko_remote::Payload::encode_wire(up)
        .inspect_err(|error| {
            eprintln!("heiko: cannot send to the computer: {error}")
        })
        .ok()
}

/// The updates in what the computer sent, to apply in order. Onboarding
/// is the computer's own.
pub fn updates(down: Down) -> Vec<HostUpdate> {
    let bodies = match down {
        Down::Snapshot { bodies, .. } => bodies,
        Down::Message { body, .. } | Down::Transient { body } => vec![body],
        Down::Ack { .. } => Vec::new(),
    };
    bodies
        .into_iter()
        .filter_map(|body| {
            body.decode::<HostUpdate>()
                .inspect_err(|error| {
                    eprintln!(
                        "heiko: the computer sent what this phone cannot read: \
                         {error}"
                    )
                })
                .ok()
        })
        .filter(|update| !matches!(update, HostUpdate::Setup(_)))
        .collect()
}

/// What the person did on the phone.
fn act(
    state: &Rc<RefCell<State>>,
    workspace: &Entity<Workspace>,
    event: &WorkspaceEvent,
    cx: &mut App,
) {
    let WorkspaceEvent::Pair(request) = event else {
        if !event.from_phone() {
            return;
        }
        // Sent now, or once the phone reaches the computer again.
        if event.class_a_stamp().is_some() {
            persist_replica(state, workspace, cx);
        }
        send(state, PhoneUp::Event(event.clone()));
        show_unsent(state, workspace, cx);
        return;
    };
    match request.clone() {
        PairRequest::Scan => scan(state),
        PairRequest::Typed { address, secret } => {
            state.borrow_mut().typed = Some((address.clone(), secret));
            spawn_pairing(state, |tell| async move {
                let update = match client::probe(&address).await {
                    Ok(fingerprint) => Progress::Compare {
                        address,
                        fingerprint,
                    },
                    Err(error) => Progress::Failed(failure(&error)),
                };
                tell.send(News::Pairing(PairingUpdate::Progress(update)));
            });
        }
        PairRequest::Trust(fingerprint) => {
            let typed = state.borrow_mut().typed.take();
            if let Some((address, secret)) = typed {
                pair(state, address, fingerprint, secret);
            }
        }
        PairRequest::Name(name) => {
            send(state, PhoneUp::Name(name));
            show_unsent(state, workspace, cx);
        }
        PairRequest::Retry => state.borrow().retry.notify_one(),
        PairRequest::Cancel => {
            let mut state = state.borrow_mut();
            // What it was about to say goes with it.
            state.numbers.pairing();
            if let Some(pairing) = state.pairing.take() {
                pairing.abort();
            }
        }
    }
}

/// Starts a pairing attempt in place of any other: `work` tells the UI
/// thread what it learns, as long as it is the attempt going on.
fn spawn_pairing<F: Future<Output = ()> + Send + 'static>(
    state: &Rc<RefCell<State>>,
    work: impl FnOnce(Tell) -> F,
) {
    let mut state = state.borrow_mut();
    if let Some(earlier) = state.pairing.take() {
        earlier.abort();
    }
    let tell = Tell {
        news: state.news.clone(),
        from: state.numbers.pairing(),
    };
    state.pairing = Some(state.runtime.spawn(work(tell)).abort_handle());
}

/// Reads a pairing code with the camera, then pairs with it.
fn scan(state: &Rc<RefCell<State>>) {
    let (scan, name, dir, replica) = {
        let state = state.borrow();
        (
            state.platform.scan.clone(),
            state.platform.name.clone(),
            state.platform.dir.clone(),
            state.outbox.replica(),
        )
    };
    spawn_pairing(state, |news| async move {
        let read = tokio::task::spawn_blocking(move || scan()).await;
        let progress = |progress| {
            news.send(News::Pairing(PairingUpdate::Progress(progress)));
        };
        let text = match read {
            Ok(Ok(Some(text))) => text,
            Ok(Ok(None)) => {
                news.send(News::ScanCancelled);
                return;
            }
            Ok(Err(error)) => return progress(Progress::Failed(error)),
            Err(error) => {
                return progress(Progress::Failed(error.to_string()));
            }
        };
        let code = match text.parse::<PairingCode>() {
            Ok(code) => code,
            Err(_) => {
                return progress(Progress::Failed(
                    "That is not a heiko pairing code. On your computer, open \
                     heiko › Phones and show the code."
                        .into(),
                ));
            }
        };
        progress(Progress::Connecting {
            address: code.address.clone(),
        });
        paired(
            &news,
            &dir,
            replica,
            &code.address,
            code.fingerprint,
            &code.secret,
            &name,
        )
        .await;
    });
}

/// Pairs with a typed address whose certificate the person compared.
fn pair(
    state: &Rc<RefCell<State>>,
    address: Address,
    fingerprint: Fingerprint,
    secret: PairingSecret,
) {
    let (name, dir, replica) = {
        let state = state.borrow();
        (
            state.platform.name.clone(),
            state.platform.dir.clone(),
            state.outbox.replica(),
        )
    };
    spawn_pairing(state, |news| async move {
        paired(&news, &dir, replica, &address, fingerprint, &secret, &name)
            .await;
    });
}

async fn paired(
    news: &Tell,
    dir: &Path,
    replica: ReplicaId,
    address: &Address,
    fingerprint: Fingerprint,
    secret: &PairingSecret,
    name: &str,
) {
    news.send(News::Pairing(PairingUpdate::Progress(Progress::Pairing {
        address: address.clone(),
        fingerprint,
    })));
    let news_of =
        match client::pair(address, fingerprint, secret, name, replica).await {
            Ok((connection, credentials)) => {
                let stored = store_async(dir, Some(&credentials)).await;
                News::Paired(credentials, connection, stored)
            }
            Err(error) => News::Pairing(PairingUpdate::Progress(
                Progress::Failed(failure(&error)),
            )),
        };
    news.send(news_of);
}

/// What went wrong, as the person can act on it.
fn failure(error: &ClientError) -> String {
    match error {
        ClientError::CertificateMismatch { .. } => {
            "The computer's certificate is not the one in the code, so heiko \
             stopped before sending it."
                .into()
        }
        ClientError::Refused(Refusal::BadSecret) => {
            "The code was used or has expired. Show a new one on your \
             computer."
                .into()
        }
        ClientError::Refused(Refusal::Version { .. }) => {
            "This phone and your computer run different versions of heiko. \
             Update both."
                .into()
        }
        error if error.is_unreachable() => format!(
            "{error}. Is Allow phones on, and is this phone on the same \
             network or VPN?"
        ),
        error => error.to_string(),
    }
}

/// What went wrong when reconnecting to an already-paired computer.
fn reconnect_failure(error: &ClientError) -> String {
    match error {
        ClientError::CertificateMismatch { .. } => {
            "The computer's certificate changed, so heiko stopped before \
             connecting. Pair again if you reset heiko on your computer."
                .into()
        }
        _ => failure(error),
    }
}

/// Follows the paired computer: applies what it sends, and connects
/// again when the connection drops, from the last message applied.
fn start_session(
    state: &Rc<RefCell<State>>,
    credentials: Credentials,
    first: Option<client::Connection>,
) {
    let mut state = state.borrow_mut();
    if let Some(earlier) = state.session.take() {
        earlier.abort();
    }
    state.sender = None;
    let news = Tell {
        news: state.news.clone(),
        from: state.numbers.session(),
    };
    let (retry, dir, replica) = (
        state.retry.clone(),
        state.platform.dir.clone(),
        state.outbox.replica(),
    );
    let work = async move {
        let computer = computer(&credentials);
        let mut first = first;
        let mut last_seq: Option<FeedCursor> = None;
        let mut failures = 0u32;
        loop {
            let connected = match first.take() {
                Some(connection) => Ok(connection),
                None => client::resume(&credentials, replica, last_seq).await,
            };
            match connected {
                Ok(mut connection) => {
                    failures = 0;
                    news.send(News::Connected(
                        connection.sender(),
                        computer.clone(),
                        connection.executed().clone(),
                    ));
                    loop {
                        match connection.recv().await {
                            Ok(Some(Down::Ack { up })) => {
                                news.send(News::Taken(up));
                            }
                            Ok(Some(down)) => {
                                let cursor = down
                                    .seq()
                                    .map(|seq| connection.cursor(seq));
                                for update in updates(down) {
                                    news.send(News::Apply(update));
                                }
                                if let Some(cursor) = cursor {
                                    last_seq = Some(cursor);
                                }
                            }
                            Ok(None) => break,
                            Err(error) => {
                                if matches!(error, ClientError::Cbor(_)) {
                                    eprintln!(
                                        "heiko: wire decode error from \
                                         computer: {error}"
                                    );
                                }
                                break;
                            }
                        }
                    }
                    news.send(News::Disconnected);
                }
                Err(ClientError::Refused(Refusal::UnknownToken)) => {
                    let _ = store_async(&dir, None).await;
                    news.send(News::Revoked(credentials));
                    return;
                }
                Err(
                    error @ (ClientError::CertificateMismatch { .. }
                    | ClientError::Refused(Refusal::Version { .. })),
                ) => {
                    failures += 1;
                    news.send(News::Pairing(PairingUpdate::Rejected {
                        computer: computer.clone(),
                        tries: failures,
                        reason: reconnect_failure(&error),
                    }));
                }
                Err(_) => {
                    failures += 1;
                    // Past the third, each failure says so again, for
                    // a person who asked to try again.
                    if failures >= TRIES {
                        news.send(News::Pairing(PairingUpdate::Unreachable {
                            computer: computer.clone(),
                            tries: failures,
                        }));
                    }
                }
            }
            // Waits longer each time, up to half a minute, or until the
            // person asks to try again.
            let wait = Duration::from_secs(1 << failures.min(5));
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = retry.notified() => {}
            }
        }
    };
    state.session = Some(state.runtime.spawn(work).abort_handle());
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    use heiko_remote::Fingerprint;

    use super::*;

    /// What a session the phone replaced says, as when it paired with
    /// another computer, is dropped: that it was revoked would forget the
    /// new pairing. So is what a pairing attempt it cancelled or replaced
    /// was about to say.
    #[test]
    fn news_from_a_session_or_pairing_gone_is_dropped() {
        let mut numbers = Numbers::default();
        let old = numbers.session();
        assert!(numbers.current(old));
        let probe = numbers.pairing();
        let new = numbers.session();
        assert!(!numbers.current(old), "the replaced session");
        assert!(numbers.current(new) && numbers.current(probe));
        let typed = numbers.pairing();
        assert!(!numbers.current(probe), "the replaced attempt");
        numbers.pairing();
        assert!(!numbers.current(typed), "the cancelled attempt");
    }

    /// What a reader sees while the phone writes its credentials over and
    /// over is what a kill at that moment leaves: always whole.
    #[test]
    fn credentials_are_never_seen_half_written() {
        let dir = tempfile::tempdir().unwrap();
        let credentials = Credentials {
            version: 1,
            host_id: ReplicaId::from_bytes([3; 16]),
            host: "desk".into(),
            address: "127.0.0.1:7443".parse().unwrap(),
            fingerprint: Fingerprint([7; 32]),
            device: "d".repeat(22),
            token: "t".repeat(43),
        };
        store(dir.path(), Some(&credentials)).unwrap();
        let writing = Arc::new(AtomicBool::new(true));
        let writer = {
            let (dir, writing) = (dir.path().to_owned(), writing.clone());
            let credentials = credentials.clone();
            std::thread::spawn(move || {
                while writing.load(Ordering::SeqCst) {
                    store(&dir, Some(&credentials)).unwrap();
                }
            })
        };
        let torn = (0..2_000)
            .filter(|_| load(dir.path()).as_ref() != Some(&credentials))
            .count();
        writing.store(false, Ordering::SeqCst);
        writer.join().unwrap();
        assert_eq!(torn, 0, "a reader saw credentials half-written");
    }

    /// Regression: `OutboxWriter` must durably persist `outbox.cbor` BEFORE
    /// delivering `Up::Up { id, .. }` to the network sender, so a crash right
    /// after transmission can never reuse `id` on an offline restart.
    #[test]
    fn outbox_writer_persists_before_transmitting_up_frames() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let mut writer = OutboxWriter::<
            std::sync::mpsc::Sender<heiko_remote::Up>,
        >::start(&runtime, dir.path().to_owned());
        let mut outbox = Outbox::load(dir.path());
        let (tx, rx) = std::sync::mpsc::channel();
        let sender = tx;

        for i in 1..=5u64 {
            let body = heiko_remote::Payload::encode_wire(&i).unwrap();
            let up = outbox.push(body);
            writer.save_and_send(
                outbox.clone(),
                Some((sender.clone(), vec![up])),
            );
            let sent = rx
                .recv_timeout(Duration::from_secs(2))
                .expect("timed out waiting for Up");
            let heiko_remote::Up::Up { id, .. } = sent else {
                panic!("expected Up::Up");
            };
            assert_eq!(id, i);
            // The moment `Up { id }` appears on the wire, a fresh reload from
            // disk MUST already advance past `id`.
            let mut reloaded = Outbox::load(dir.path());
            let next = reloaded
                .push(heiko_remote::Payload::encode_wire(&99u64).unwrap());
            let heiko_remote::Up::Up { id: next_id, .. } = next else {
                panic!("expected Up::Up");
            };
            assert!(
                next_id > id,
                "reloaded outbox reused counter {next_id} <= {id}"
            );
        }
        writer.flush();
    }

    #[hegel::test(test_cases = 100)]
    fn outbox_preserves_monotonic_ids_across_acks_clears_and_reloads(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let dir = tempfile::tempdir().unwrap();
        let mut outbox = Outbox::load(dir.path());
        let mut highest_id = 0u64;
        let mut expected_pending: Vec<u64> = Vec::new();
        let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(20));

        for step in 0..steps {
            match tc.draw(gs::integers::<u8>().max_value(3)) {
                0 | 1 => {
                    let body =
                        heiko_remote::Payload::encode_wire(&(step as u64))
                            .unwrap();
                    let up = outbox.push(body);
                    let heiko_remote::Up::Up { id, .. } = up else {
                        panic!("expected Up::Up");
                    };
                    assert!(
                        id > highest_id,
                        "Up id must strictly increase ({id} <= {highest_id})"
                    );
                    highest_id = id;
                    expected_pending.push(id);
                }
                2 => {
                    // Out-of-order or duplicate ack.
                    let ack_id = tc
                        .draw(gs::integers::<u64>().max_value(highest_id + 2));
                    outbox.taken(ack_id);
                    expected_pending.retain(|id| *id > ack_id);
                }
                _ => {
                    // Persist and reload from disk (simulated crash/restart).
                    outbox.store(dir.path()).unwrap();
                    outbox = Outbox::load(dir.path());
                }
            }
            let actual_pending: Vec<u64> = outbox
                .pending()
                .map(|u| match u {
                    heiko_remote::Up::Up { id, .. } => id,
                    other => panic!("unexpected pending frame {other:?}"),
                })
                .collect();
            assert_eq!(actual_pending, expected_pending);
        }
    }

    #[hegel::test(test_cases = 60)]
    fn multi_phone_outbox_and_crdt_converge_under_drops_duplicates_and_reordering(
        tc: hegel::TestCase,
    ) {
        use std::collections::BTreeMap;

        use hegel::generators as gs;
        use heiko_crdt::{
            HlcClock,
            JoinSemilattice,
            NibblePrefix,
            dot::{Dot, DotContext, ReplicaId},
            sync::{Domain, reconcile_merkle_reply},
        };
        use heiko_remote::outbox::Outbox;

        use crate::{class_a::ClassAState, class_b::ClassBMerkle};

        let phone_count =
            tc.draw(gs::integers::<usize>().min_value(2).max_value(3));
        let host_id = ReplicaId::random();
        let mut host_crdt = ClassAState::new();
        let mut host_executed = DotContext::new();
        let mut host_class_b = ClassBMerkle::default();
        let mut execution_counts: BTreeMap<(ReplicaId, u64), usize> =
            BTreeMap::new();

        struct PhoneSim {
            outbox: Outbox,
            clock: HlcClock,
            crdt: ClassAState,
            class_b: ClassBMerkle,
            pushed_ids: Vec<u64>,
        }

        let mut phones: Vec<PhoneSim> = (0..phone_count)
            .map(|_| {
                let replica = ReplicaId::random();
                let mut outbox = Outbox::with_replica(replica);
                outbox.bind_host(host_id);
                PhoneSim {
                    outbox,
                    clock: HlcClock::new(replica),
                    crdt: ClassAState::new(),
                    class_b: ClassBMerkle::default(),
                    pushed_ids: Vec::new(),
                }
            })
            .collect();

        // Adversarial in-flight network bags.
        let mut up_bag: Vec<(ReplicaId, u64, Vec<u8>)> = Vec::new();
        let mut ack_bag: Vec<(usize, DotContext)> = Vec::new();
        let mut crdt_bag: Vec<(Option<usize>, ClassAState)> = Vec::new();

        let steps = tc.draw(gs::integers::<usize>().min_value(5).max_value(25));
        for step in 0..steps {
            match tc.draw(gs::integers::<u8>().max_value(4)) {
                0 | 1 => {
                    // A phone submits a new Outbox command and edits a Class A
                    // CRDT key concurrently.
                    let p = tc.draw(
                        gs::integers::<usize>().max_value(phone_count - 1),
                    );
                    let key = format!("k{}", step % 4);
                    let val = serde_json::json!(format!("p{p}-s{step}"));
                    let replica = phones[p].outbox.replica();
                    let ts = phones[p].clock.tick(1_000 + step as u64);
                    phones[p].crdt.set_ui(
                        "heiko-goal",
                        &key,
                        Some(val),
                        replica,
                        ts,
                    );
                    let body = heiko_remote::Payload::encode_wire(&(
                        p as u64,
                        step as u64,
                    ))
                    .unwrap();
                    let heiko_remote::Up::Up { id, body } =
                        phones[p].outbox.push(body)
                    else {
                        panic!("expected Up::Up");
                    };
                    phones[p].pushed_ids.push(id);
                    // Possibly duplicate or drop in-flight.
                    let copies = tc.draw(gs::integers::<usize>().max_value(2));
                    for _ in 0..copies {
                        up_bag.push((replica, id, body.as_ref().to_vec()));
                    }
                    if tc.draw(gs::booleans()) {
                        let snap = phones[p].crdt.clone();
                        crdt_bag.push((None, snap));
                    }
                }
                2 if !up_bag.is_empty() => {
                    // Deliver a random (reordered) Up frame to the host.
                    let idx = tc.draw(
                        gs::integers::<usize>().max_value(up_bag.len() - 1),
                    );
                    let (replica, id, bytes) = up_bag.remove(idx);
                    let dot = Dot {
                        replica,
                        counter: id,
                    };
                    if !host_executed.contains(dot) {
                        host_executed.insert(dot);
                        *execution_counts.entry((replica, id)).or_insert(0) +=
                            1;
                        // Reflect the executed command in Class B Runs domain.
                        let run_key = format!("{replica:?}-{id}");
                        host_class_b.runs.insert(run_key.into_bytes(), bytes);
                    }
                    // Queue an ack (maybe duplicated or dropped later).
                    if let Some(p_idx) = phones
                        .iter()
                        .position(|ph| ph.outbox.replica() == replica)
                        && tc.draw(gs::booleans())
                    {
                        ack_bag.push((p_idx, host_executed.clone()));
                    }
                }
                3 if !ack_bag.is_empty() => {
                    // Deliver a random (reordered/stale) ack to a phone.
                    let idx = tc.draw(
                        gs::integers::<usize>().max_value(ack_bag.len() - 1),
                    );
                    let (p_idx, executed) = ack_bag.remove(idx);
                    phones[p_idx].outbox.acknowledge(&executed);
                }
                4 if !crdt_bag.is_empty() => {
                    // Deliver a reordered Class A CRDT delta to host or a phone.
                    let idx = tc.draw(
                        gs::integers::<usize>().max_value(crdt_bag.len() - 1),
                    );
                    let (target, delta) = crdt_bag.remove(idx);
                    match target {
                        None => {
                            host_crdt.join(delta);
                            let snap = host_crdt.clone();
                            for p_idx in 0..phone_count {
                                if tc.draw(gs::booleans()) {
                                    crdt_bag.push((Some(p_idx), snap.clone()));
                                }
                            }
                        }
                        Some(p_idx) => {
                            phones[p_idx].crdt.join(delta);
                        }
                    }
                }
                _ => {
                    // Randomly drop an in-flight frame to simulate packet loss.
                    if !up_bag.is_empty() {
                        up_bag.pop();
                    }
                }
            }

            // At-most-once execution invariant holds at every step.
            for (&dot_key, &count) in &execution_counts {
                assert_eq!(
                    count, 1,
                    "command {dot_key:?} executed {count} times under duplicates/reordering"
                );
            }
        }

        // Quiescence phase: every phone replays its durable pending outbox
        // and syncs Class A + Class B with the host.
        for phone in &mut phones {
            let replica = phone.outbox.replica();
            for frame in phone.outbox.pending() {
                if let heiko_remote::Up::Up { id, body } = frame {
                    let dot = Dot {
                        replica,
                        counter: id,
                    };
                    if !host_executed.contains(dot) {
                        host_executed.insert(dot);
                        *execution_counts.entry((replica, id)).or_insert(0) +=
                            1;
                        let run_key = format!("{replica:?}-{id}");
                        host_class_b.runs.insert(
                            run_key.into_bytes(),
                            body.as_ref().to_vec(),
                        );
                    }
                }
            }
            phone.outbox.acknowledge(&host_executed);
            assert!(
                phone.outbox.pending().next().is_none(),
                "phone still had pending outbox entries after ack"
            );
            host_crdt.join(phone.crdt.clone());
        }

        // Verify exact-once execution for every pushed command across all phones.
        for phone in &phones {
            let replica = phone.outbox.replica();
            for &id in &phone.pushed_ids {
                assert_eq!(
                    execution_counts.get(&(replica, id)),
                    Some(&1),
                    "pushed command ({replica:?}, {id}) not executed exactly once"
                );
            }
        }

        // Broadcast converged Class A and sync Class B via Merkle probes to
        // every phone, verifying convergence and bounded termination.
        for phone in &mut phones {
            phone.crdt.join(host_crdt.clone());
            assert_eq!(phone.crdt, host_crdt);

            for domain in [Domain::Catalog, Domain::Runs, Domain::Views] {
                let mut probes = vec![NibblePrefix::root()];
                let mut rounds = 0usize;
                while !probes.is_empty() {
                    rounds += 1;
                    assert!(
                        rounds <= 32,
                        "Merkle sync oscillated on {domain:?}"
                    );
                    let answers = host_class_b.answer_probe(domain, &probes);
                    let step = reconcile_merkle_reply(
                        phone.class_b.map_mut(domain),
                        &answers,
                    );
                    if !step.fetch_keys.is_empty() {
                        let (entries, deleted) =
                            host_class_b.answer_fetch(domain, &step.fetch_keys);
                        phone.class_b.apply_put(domain, entries, &deleted);
                    }
                    probes = step.next_probes;
                }
            }
            assert_eq!(
                phone.class_b.catalog.root(),
                host_class_b.catalog.root()
            );
            assert_eq!(phone.class_b.runs.root(), host_class_b.runs.root());
            assert_eq!(phone.class_b.views.root(), host_class_b.views.root());
        }
    }
}
