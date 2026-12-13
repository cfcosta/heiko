//! Pure-Tokio channel driver (`remote::drive` / [`RemoteChannels`]) with zero
//! UI-toolkit dependency (ADR 0028, symmetric to `Host::drive`).
//!
//! Runs [`RemoteMachine`] on a dedicated Tokio runtime, executing network
//! handshakes (`heiko_remote::client`), camera QR scans, and coalesced
//! background CBOR persistence (`remote.cbor`, `outbox.cbor`, `replica.cbor`)
//! while streaming toolkit-free [`RemoteOut`] updates over an `mpsc` channel.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use heiko_crdt::canonical;
use heiko_remote::{
    ClientError,
    Credentials,
    Sender,
    client,
    outbox::{ClientScope, Outbox},
};
use heiko_ui_client::{
    PackageId,
    operation::Frozen,
    release::{
        Notice,
        chunks::{ChunkReply, ChunkRequest},
    },
};
use tokio::{
    runtime::Runtime,
    sync::{Semaphore, mpsc, oneshot, watch},
    task::AbortHandle,
};

use super::{
    ReleaseChunkError,
    machine::{
        DriverCommand,
        From,
        MachineEvent,
        MachineStep,
        PairedSession,
        RemoteMachine,
        RemoteOut,
        SaveId,
        SessionFailure,
        failure_message,
    },
};
use crate::{
    blobs::{BLOBS_DIR, BlobCache},
    class_b::{PersistedReplica, REPLICA_FILE},
    client_operations::Observation,
    pairing::PairRequest,
    phones::PhoneUp,
    workspace::WorkspaceEvent,
};

/// Platform capabilities supplied by the host environment (mobile app shell,
/// desktop preview, or headless driver).
#[derive(Clone)]
pub struct Platform {
    /// App-private directory for persisted credentials, durable outbox,
    /// offline replica, and BLAKE3 blob cache.
    pub dir: PathBuf,
    /// Opens the camera and reads a QR pairing code (`Ok(None)` when the
    /// person backs out). Runs inside `spawn_blocking` off the UI thread.
    pub scan: Arc<dyn Fn() -> Result<Option<String>, String> + Send + Sync>,
    /// Display name of this phone in the computer's device list.
    pub name: String,
}

/// File name of the phone's persisted credentials (canonical binary CBOR).
pub const CREDENTIALS_FILE: &str = "remote.cbor";

fn credentials_path(dir: &Path) -> PathBuf {
    dir.join(CREDENTIALS_FILE)
}

/// Loads persisted [`Credentials`] from `dir/remote.cbor`, backing up corrupt
/// files to `remote.cbor.corrupt`.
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

/// Atomically stores or deletes `credentials` in `dir/remote.cbor` with
/// owner-only permissions.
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

/// Async counterpart to [`store`] so neither the UI thread nor async workers
/// block on synchronous filesystem I/O or `sync_all`.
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

// ---------------------------------------------------------------------------
// Coalesced Background Persistence (`replica.cbor` & `outbox.cbor`)
// ---------------------------------------------------------------------------

enum ReplicaOp {
    Save(Box<PersistedReplica>),
    Delete(oneshot::Sender<()>),
}

#[derive(Default)]
struct ReplicaWriter {
    tx: Option<mpsc::UnboundedSender<ReplicaOp>>,
    done: Option<std::sync::mpsc::Receiver<()>>,
}

impl ReplicaWriter {
    fn start(runtime: &Runtime, dir: PathBuf) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<ReplicaOp>();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            while let Some(first) = rx.recv().await {
                let mut latest_save: Option<Box<PersistedReplica>> = None;
                let mut deletes: Vec<oneshot::Sender<()>> = Vec::new();
                match first {
                    ReplicaOp::Save(replica) => latest_save = Some(replica),
                    ReplicaOp::Delete(ack) => deletes.push(ack),
                }
                while let Ok(more) = rx.try_recv() {
                    match more {
                        ReplicaOp::Save(replica) => latest_save = Some(replica),
                        ReplicaOp::Delete(ack) => {
                            // Supersede any earlier queued snapshot from the
                            // previous computer before deleting `replica.cbor`.
                            latest_save = None;
                            deletes.push(ack);
                        }
                    }
                }
                if !deletes.is_empty() {
                    let _ =
                        tokio::fs::remove_file(dir.join(REPLICA_FILE)).await;
                    for ack in deletes {
                        let _ = ack.send(());
                    }
                }
                if let Some(replica) = latest_save {
                    let _ = replica.store_async(&dir).await;
                }
            }
            let _ = done_tx.send(());
        });
        Self {
            tx: Some(tx),
            done: Some(done_rx),
        }
    }

    fn save(&self, replica: PersistedReplica) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(ReplicaOp::Save(Box::new(replica)));
        }
    }

    fn delete(&self) -> Option<oneshot::Receiver<()>> {
        let tx = self.tx.as_ref()?;
        let (ack_tx, ack_rx) = oneshot::channel();
        tx.send(ReplicaOp::Delete(ack_tx)).ok()?;
        Some(ack_rx)
    }

    fn flush(&mut self) {
        self.tx.take();
        if let Some(done) = self.done.take() {
            let _ = done.recv_timeout(Duration::from_secs(2));
        }
    }
}

/// Reports a finished outbox write back to the machine.
pub(crate) type SaveReport =
    Arc<dyn Fn(SaveId, Result<(), String>) + Send + Sync>;

/// Background `outbox.cbor` writer: the file half of
/// [`DriverCommand::SaveOutbox`]. It stores snapshots in order, coalescing
/// those queued behind a write into the newest, and reports each write it
/// made as [`MachineEvent::OutboxSaved`] for the newest [`SaveId`] it
/// covered. What to send after a write is the machine's decision.
#[derive(Default)]
pub(crate) struct OutboxWriter {
    tx: Option<mpsc::UnboundedSender<(SaveId, Outbox)>>,
    done: Option<std::sync::mpsc::Receiver<()>>,
}

impl OutboxWriter {
    pub(crate) fn start(
        runtime: &Runtime,
        dir: PathBuf,
        report: SaveReport,
    ) -> Self {
        Self::start_with_store(
            runtime,
            move |latest| {
                let dir = dir.clone();
                async move { latest.store_async(&dir).await }
            },
            report,
        )
    }

    pub(crate) fn start_with_store<F, Fut>(
        runtime: &Runtime,
        mut store: F,
        report: SaveReport,
    ) -> Self
    where
        F: FnMut(Outbox) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = std::io::Result<()>> + Send,
    {
        let (tx, mut rx) = mpsc::unbounded_channel::<(SaveId, Outbox)>();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            while let Some(first) = rx.recv().await {
                let (mut save, mut latest) = first;
                while let Ok(more) = rx.try_recv() {
                    (save, latest) = more;
                }
                let result = store(latest).await.map_err(|error| {
                    eprintln!("heiko: could not save outbox: {error}");
                    error.to_string()
                });
                report(save, result);
            }
            let _ = done_tx.send(());
        });
        Self {
            tx: Some(tx),
            done: Some(done_rx),
        }
    }

    pub(crate) fn save(&self, save: SaveId, snapshot: Outbox) {
        if let Some(tx) = &self.tx {
            let _ = tx.send((save, snapshot));
        }
    }

    pub(crate) fn flush(&mut self) {
        self.tx.take();
        if let Some(done) = self.done.take() {
            let _ = done.recv_timeout(Duration::from_secs(2));
        }
    }
}

#[derive(Default)]
struct DiskSaver {
    replica: ReplicaWriter,
    outbox: OutboxWriter,
}

impl DiskSaver {
    fn start(runtime: &Runtime, dir: PathBuf, report: SaveReport) -> Self {
        let replica = ReplicaWriter::start(runtime, dir.clone());
        let outbox = OutboxWriter::start(runtime, dir, report);
        Self { replica, outbox }
    }

    fn save_replica(&self, replica: PersistedReplica) {
        self.replica.save(replica);
    }

    fn delete_replica(&self) -> Option<oneshot::Receiver<()>> {
        self.replica.delete()
    }

    fn save_outbox(&self, save: SaveId, outbox: Outbox) {
        self.outbox.save(save, outbox);
    }

    fn flush(&mut self) {
        self.replica.flush();
        self.outbox.flush();
    }
}

// ---------------------------------------------------------------------------
// Public Toolkit-Free Channel Driver API (`remote::drive` / `RemoteChannels`)
// ---------------------------------------------------------------------------

enum RemoteIn {
    Event(WorkspaceEvent),
    SendUp(PhoneUp),
    ClientSubmit {
        scope: ClientScope,
        package: PackageId,
        operation: Frozen,
    },
    ClientObserved(Observation),
    LegacyPage {
        scope: ClientScope,
        request: heiko_ui_plugin::wire::legacy_page::Request,
    },
    ClientRead {
        scope: ClientScope,
        input: super::ClientReadInput,
    },
    ReleaseChunk {
        id: u64,
        scope: ClientScope,
        notice: Notice,
        request: ChunkRequest,
        reply: oneshot::Sender<Result<ChunkReply, ReleaseChunkError>>,
    },
    CancelReleaseChunk {
        id: u64,
    },
    SaveReplica(Box<PersistedReplica>),
    Forget,
}

/// Cloneable command sender feeding frontend events into a running [`drive`]
/// loop.
#[derive(Clone)]
pub struct RemoteEventsTx {
    tx: mpsc::UnboundedSender<RemoteIn>,
    release_sequence: Arc<AtomicU64>,
    release_permits: Arc<Semaphore>,
}

struct CancelReleaseChunk {
    tx: mpsc::UnboundedSender<RemoteIn>,
    id: Option<u64>,
}

impl Drop for CancelReleaseChunk {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            let _ = self.tx.send(RemoteIn::CancelReleaseChunk { id });
        }
    }
}

impl RemoteEventsTx {
    /// Enqueues a [`WorkspaceEvent`] (including `WorkspaceEvent::Pair`).
    pub fn send(&self, event: WorkspaceEvent) {
        let _ = self.tx.send(RemoteIn::Event(event));
    }

    /// Enqueues a [`PairRequest`].
    pub fn pair(&self, request: PairRequest) {
        self.send(WorkspaceEvent::Pair(request));
    }

    /// Enqueues an outbound [`PhoneUp`] (e.g. Class A / Class B anti-entropy
    /// reconciliation queries).
    pub fn send_up(&self, up: PhoneUp) {
        let _ = self.tx.send(RemoteIn::SendUp(up));
    }

    pub fn submit_client(
        &self,
        scope: ClientScope,
        package: PackageId,
        operation: Frozen,
    ) -> bool {
        self.tx
            .send(RemoteIn::ClientSubmit {
                scope,
                package,
                operation,
            })
            .is_ok()
    }

    pub fn observe_client(&self, observation: Observation) {
        let _ = self.tx.send(RemoteIn::ClientObserved(observation));
    }

    pub fn legacy_page(
        &self,
        scope: ClientScope,
        request: heiko_ui_plugin::wire::legacy_page::Request,
    ) {
        let _ = self.tx.send(RemoteIn::LegacyPage { scope, request });
    }

    pub fn client_read(
        &self,
        scope: ClientScope,
        input: super::ClientReadInput,
    ) {
        let _ = self.tx.send(RemoteIn::ClientRead { scope, input });
    }

    /// Reads exactly one release range on the authenticated ephemeral channel.
    /// Dropping the future retires its in-flight correlation.
    pub async fn release_chunk(
        &self,
        scope: ClientScope,
        notice: Notice,
        request: ChunkRequest,
    ) -> Result<ChunkReply, ReleaseChunkError> {
        let _permit = self
            .release_permits
            .try_acquire()
            .map_err(|_| ReleaseChunkError::Busy)?;
        let id = self
            .release_sequence
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |sequence| {
                sequence.checked_add(1)
            })
            .map_err(|_| ReleaseChunkError::Busy)?;
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(RemoteIn::ReleaseChunk {
                id,
                scope,
                notice,
                request,
                reply,
            })
            .map_err(|_| ReleaseChunkError::Disconnected)?;
        let mut cancel = CancelReleaseChunk {
            tx: self.tx.clone(),
            id: Some(id),
        };
        match tokio::time::timeout(Duration::from_secs(10), rx).await {
            Ok(result) => {
                cancel.id = None;
                result.unwrap_or(Err(ReleaseChunkError::Disconnected))
            }
            Err(_) => Err(ReleaseChunkError::TimedOut),
        }
    }

    /// Enqueues a [`PersistedReplica`] snapshot for coalesced background
    /// persistence to `replica.cbor`.
    pub fn save_replica(&self, replica: PersistedReplica) {
        let _ = self.tx.send(RemoteIn::SaveReplica(Box::new(replica)));
    }

    /// Unpairs from the current computer, deleting persisted credentials and
    /// wiping pending outbox entries while preserving monotonic sequence IDs.
    pub fn forget(&self) {
        let _ = self.tx.send(RemoteIn::Forget);
    }
}

struct RunningRuntime {
    stop_tx: watch::Sender<bool>,
    done_rx: std::sync::mpsc::Receiver<()>,
    runtime: Runtime,
}

impl RunningRuntime {
    fn shutdown(self) {
        let _ = self.stop_tx.send(true);
        if tokio::runtime::Handle::try_current().is_ok() {
            // Dropping a `tokio::runtime::Runtime` directly inside another
            // Tokio runtime's async context panics; hand the wait + drop to a
            // short plain OS thread so dropping `RemoteChannels` inside
            // `#[tokio::test]` or an async task is always safe.
            let _ = std::thread::spawn(move || {
                let _ = self.done_rx.recv_timeout(Duration::from_secs(3));
                drop(self.runtime);
            })
            .join();
        } else {
            let _ = self.done_rx.recv_timeout(Duration::from_secs(3));
            drop(self.runtime);
        }
    }
}

/// Lifecycle handle owning the remote driver's background Tokio runtime and
/// tasks. Calling [`Self::stop`] or dropping this handle aborts network tasks,
/// closes live sockets, and flushes pending CBOR disk writes.
#[derive(Clone)]
pub struct RemoteHandle {
    inner: Arc<Mutex<Option<RunningRuntime>>>,
}

impl RemoteHandle {
    /// Runs frontend disk work on the driver's background runtime.
    pub fn runtime_handle(&self) -> Option<tokio::runtime::Handle> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .map(|running| running.runtime.handle().clone())
    }

    /// Stops all background tasks, closes active connections, flushes pending
    /// outbox/replica writes, and shuts down the driver runtime. Idempotent.
    pub fn stop(&self) {
        let running = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(running) = running {
            running.shutdown();
        }
    }
}

impl Drop for RemoteHandle {
    fn drop(&mut self) {
        // When the last clone of `RemoteHandle` drops, ensure the driver stops
        // cleanly if `stop()` was not already called explicitly.
        if Arc::strong_count(&self.inner) == 1 {
            self.stop();
        }
    }
}

/// Channels and lifecycle handle connecting any frontend (Rune or headless
/// or a headless Tokio client) to a running [`drive`] loop.
pub struct RemoteChannels {
    /// Sender for [`WorkspaceEvent`]s, [`PairRequest`]s, anti-entropy
    /// [`PhoneUp`]s, and replica persistence snapshots.
    pub events_tx: RemoteEventsTx,
    /// Stream of toolkit-free [`RemoteOut`] updates from the remote driver.
    pub updates_rx: mpsc::UnboundedReceiver<RemoteOut>,
    /// Content-addressed BLAKE3 disk blob cache opened at `platform.dir/blobs`.
    pub blobs: BlobCache,
    /// Lifecycle handle cancelling background tasks and flushing disk state on
    /// [`RemoteHandle::stop`] or drop.
    pub handle: RemoteHandle,
}

enum InternalEvent {
    Machine(MachineEvent),
    Paired {
        from: From,
        paired: Box<PairedSession>,
        connection: Box<client::Connection>,
    },
    Connected {
        from: From,
        conn_id: u64,
        connection: Box<client::Connection>,
    },
}

struct DriverActor {
    handle: tokio::runtime::Handle,
    platform: Platform,
    machine: RemoteMachine,
    disk: DiskSaver,
    out_tx: mpsc::UnboundedSender<RemoteOut>,
    internal_tx: mpsc::UnboundedSender<InternalEvent>,
    next_conn_id: Arc<AtomicU64>,
    pairing_task: Option<AbortHandle>,
    session_task: Option<AbortHandle>,
    save_retry_task: Option<AbortHandle>,
    lookup_retry_task: Option<AbortHandle>,
    release_replies:
        BTreeMap<u64, oneshot::Sender<Result<ChunkReply, ReleaseChunkError>>>,
    active_sender: Option<(u64, Sender)>,
    pending_paired: Option<(u64, client::Connection)>,
}

impl DriverActor {
    fn alloc_conn_id(&self) -> u64 {
        self.next_conn_id.fetch_add(1, Ordering::Relaxed)
    }

    async fn handle_in(&mut self, msg: RemoteIn) {
        match msg {
            RemoteIn::Event(event) => {
                let step = self.machine.handle(MachineEvent::Workspace(event));
                self.apply_step(step).await;
            }
            RemoteIn::SendUp(up) => {
                let step = self.machine.handle(MachineEvent::SendUp(up));
                self.apply_step(step).await;
            }
            RemoteIn::ClientSubmit {
                scope,
                package,
                operation,
            } => {
                let step = self.machine.handle(MachineEvent::ClientSubmit {
                    scope,
                    package,
                    operation,
                });
                self.apply_step(step).await;
            }
            RemoteIn::ClientObserved(observation) => {
                let step = self
                    .machine
                    .handle(MachineEvent::ClientObserved(observation));
                self.apply_step(step).await;
            }
            RemoteIn::LegacyPage { scope, request } => {
                let step = self
                    .machine
                    .handle(MachineEvent::LegacyPage { scope, request });
                self.apply_step(step).await;
            }
            RemoteIn::ClientRead { scope, input } => {
                let step = self
                    .machine
                    .handle(MachineEvent::ClientRead { scope, input });
                self.apply_step(step).await;
            }
            RemoteIn::ReleaseChunk {
                id,
                scope,
                notice,
                request,
                reply,
            } => {
                self.release_replies.insert(id, reply);
                let step = self.machine.handle(MachineEvent::ReleaseChunk {
                    id,
                    scope,
                    notice,
                    request,
                });
                self.apply_step(step).await;
            }
            RemoteIn::CancelReleaseChunk { id } => {
                let step = self
                    .machine
                    .handle(MachineEvent::CancelReleaseChunk { id });
                self.apply_step(step).await;
            }
            RemoteIn::SaveReplica(replica) => {
                self.disk.save_replica(*replica);
            }
            RemoteIn::Forget => {
                let step = self.machine.handle(MachineEvent::Forget);
                self.apply_step(step).await;
            }
        }
    }

    async fn handle_internal(&mut self, internal: InternalEvent) {
        match internal {
            InternalEvent::Machine(event) => {
                let step = self.machine.handle(event);
                self.apply_step(step).await;
            }
            InternalEvent::Paired {
                from,
                paired,
                connection,
            } => {
                let conn_id = paired.conn_id;
                let services = connection.client_services();
                self.pending_paired = Some((conn_id, *connection));
                let step = self.machine.handle(MachineEvent::PairFinished {
                    from,
                    result: Ok(*paired),
                });
                self.apply_step(step).await;
                if self.machine.active_connection() == Some(conn_id) {
                    let negotiated = self.machine.handle(
                        MachineEvent::SessionCapabilities { conn_id, services },
                    );
                    self.apply_step(negotiated).await;
                }
                // Drop `connection` immediately if `PairFinished` was rejected
                // as stale instead of activated.
                self.pending_paired = None;
            }
            InternalEvent::Connected {
                from,
                conn_id,
                connection,
            } => {
                let executed = connection.executed().clone();
                let services = connection.client_services();
                let step =
                    self.machine.handle(MachineEvent::SessionConnected {
                        from,
                        conn_id,
                        executed,
                    });
                if self.machine.active_connection() == Some(conn_id) {
                    self.activate_connection(from, conn_id, *connection);
                }
                self.apply_step(step).await;
                if self.machine.active_connection() == Some(conn_id) {
                    let negotiated = self.machine.handle(
                        MachineEvent::SessionCapabilities { conn_id, services },
                    );
                    self.apply_step(negotiated).await;
                }
            }
        }
    }

    fn activate_connection(
        &mut self,
        from: From,
        conn_id: u64,
        connection: client::Connection,
    ) {
        if let Some(earlier) = self.session_task.take() {
            earlier.abort();
        }
        self.active_sender = Some((conn_id, connection.sender()));
        let internal_tx = self.internal_tx.clone();
        self.session_task = Some(
            self.handle
                .spawn(run_connection_reader(
                    from,
                    conn_id,
                    connection,
                    internal_tx,
                ))
                .abort_handle(),
        );
    }

    async fn apply_step(&mut self, step: MachineStep) {
        let mut after_commands = Vec::new();
        for out in step.outs {
            if matches!(out, RemoteOut::ClientScopeChanged(_)) {
                let _ = self.out_tx.send(out);
            } else {
                after_commands.push(out);
            }
        }
        for command in step.commands {
            self.execute_command(command).await;
        }
        for out in after_commands {
            let _ = self.out_tx.send(out);
        }
    }

    async fn execute_command(&mut self, command: DriverCommand) {
        match command {
            DriverCommand::AbortPairing => {
                if let Some(earlier) = self.pairing_task.take() {
                    earlier.abort();
                }
            }
            DriverCommand::Scan { from } => {
                if let Some(earlier) = self.pairing_task.take() {
                    earlier.abort();
                }
                let scan = self.platform.scan.clone();
                let internal_tx = self.internal_tx.clone();
                self.pairing_task = Some(
                    self.handle
                        .spawn(async move {
                            let result =
                                match tokio::task::spawn_blocking(move || {
                                    scan()
                                })
                                .await
                                {
                                    Ok(res) => res,
                                    Err(err) => Err(err.to_string()),
                                };
                            let _ = internal_tx.send(InternalEvent::Machine(
                                MachineEvent::ScanFinished { from, result },
                            ));
                        })
                        .abort_handle(),
                );
            }
            DriverCommand::Probe { from, address } => {
                if let Some(earlier) = self.pairing_task.take() {
                    earlier.abort();
                }
                let internal_tx = self.internal_tx.clone();
                self.pairing_task = Some(
                    self.handle
                        .spawn(async move {
                            let result = client::probe(&address)
                                .await
                                .map_err(|error| failure_message(&error));
                            let _ = internal_tx.send(InternalEvent::Machine(
                                MachineEvent::ProbeFinished { from, result },
                            ));
                        })
                        .abort_handle(),
                );
            }
            DriverCommand::Pair {
                from,
                address,
                fingerprint,
                secret,
                name,
                replica,
            } => {
                if let Some(earlier) = self.pairing_task.take() {
                    earlier.abort();
                }
                let dir = self.platform.dir.clone();
                let conn_id = self.alloc_conn_id();
                let internal_tx = self.internal_tx.clone();
                self.pairing_task = Some(
                    self.handle
                        .spawn(async move {
                            match client::pair(
                                &address,
                                fingerprint,
                                &secret,
                                &name,
                                replica,
                            )
                            .await
                            {
                                Ok((connection, credentials)) => {
                                    let stored =
                                        store_async(&dir, Some(&credentials))
                                            .await;
                                    let paired = PairedSession {
                                        credentials,
                                        conn_id,
                                        executed: connection.executed().clone(),
                                        store_error: stored
                                            .err()
                                            .map(|err| err.to_string()),
                                    };
                                    let _ = internal_tx.send(
                                        InternalEvent::Paired {
                                            from,
                                            paired: Box::new(paired),
                                            connection: Box::new(connection),
                                        },
                                    );
                                }
                                Err(error) => {
                                    let _ = internal_tx.send(
                                        InternalEvent::Machine(
                                            MachineEvent::PairFinished {
                                                from,
                                                result: Err(failure_message(
                                                    &error,
                                                )),
                                            },
                                        ),
                                    );
                                }
                            }
                        })
                        .abort_handle(),
                );
            }
            DriverCommand::AbortSession => {
                if let Some(earlier) = self.lookup_retry_task.take() {
                    earlier.abort();
                }
                if let Some(earlier) = self.session_task.take() {
                    earlier.abort();
                }
                self.active_sender = None;
            }
            DriverCommand::ActivatePairedConnection { from, conn_id } => {
                if let Some((pending_id, connection)) =
                    self.pending_paired.take()
                    && pending_id == conn_id
                {
                    self.activate_connection(from, conn_id, connection);
                }
            }
            DriverCommand::ConnectSession {
                from,
                credentials,
                replica,
                last_seq,
            } => {
                if let Some(earlier) = self.session_task.take() {
                    earlier.abort();
                }
                self.active_sender = None;
                let conn_id = self.alloc_conn_id();
                let internal_tx = self.internal_tx.clone();
                self.session_task = Some(
                    self.handle
                        .spawn(async move {
                            match client::resume(
                                &credentials,
                                replica,
                                last_seq,
                            )
                            .await
                            {
                                Ok(connection) => {
                                    let _ = internal_tx.send(
                                        InternalEvent::Connected {
                                            from,
                                            conn_id,
                                            connection: Box::new(connection),
                                        },
                                    );
                                }
                                Err(error) => {
                                    let _ = internal_tx.send(
                                        InternalEvent::Machine(
                                            MachineEvent::SessionConnectFailed {
                                                from,
                                                failure: SessionFailure::from_client_error(&error),
                                            },
                                        ),
                                    );
                                }
                            }
                        })
                        .abort_handle(),
                );
            }
            DriverCommand::WaitRetry { from, delay } => {
                if let Some(earlier) = self.session_task.take() {
                    earlier.abort();
                }
                self.active_sender = None;
                let internal_tx = self.internal_tx.clone();
                self.session_task = Some(
                    self.handle
                        .spawn(async move {
                            if delay.is_zero() {
                                tokio::task::yield_now().await;
                            } else {
                                tokio::time::sleep(delay).await;
                            }
                            let _ = internal_tx.send(InternalEvent::Machine(
                                MachineEvent::SessionRetryReady { from },
                            ));
                        })
                        .abort_handle(),
                );
            }
            DriverCommand::DeleteCredentials => {
                if let Err(error) = store_async(&self.platform.dir, None).await
                {
                    let _ = self.out_tx.send(RemoteOut::Alert {
                        title: "Could not remove the stored pairing".to_owned(),
                        message: error.to_string(),
                    });
                }
            }
            DriverCommand::DeleteReplica => {
                if let Some(done) = self.disk.delete_replica() {
                    let _ = done.await;
                }
            }
            DriverCommand::SaveOutbox { save, snapshot } => {
                self.disk.save_outbox(save, snapshot);
            }
            DriverCommand::SendUps { conn_id, ups } => {
                if let Some((active_id, sender)) = &self.active_sender
                    && *active_id == conn_id
                {
                    for up in ups {
                        let _ = sender.send(up);
                    }
                }
            }
            DriverCommand::WaitSaveRetry { generation, delay } => {
                if let Some(earlier) = self.save_retry_task.take() {
                    earlier.abort();
                }
                let internal_tx = self.internal_tx.clone();
                self.save_retry_task = Some(
                    self.handle
                        .spawn(async move {
                            tokio::time::sleep(delay).await;
                            let _ = internal_tx.send(InternalEvent::Machine(
                                MachineEvent::OutboxRetryReady { generation },
                            ));
                        })
                        .abort_handle(),
                );
            }
            DriverCommand::WaitClientLookup {
                conn_id,
                token,
                delay,
            } => {
                if let Some(earlier) = self.lookup_retry_task.take() {
                    earlier.abort();
                }
                let internal = self.internal_tx.clone();
                self.lookup_retry_task = Some(
                    self.handle
                        .spawn(async move {
                            tokio::time::sleep(delay).await;
                            let _ = internal.send(InternalEvent::Machine(
                                MachineEvent::ClientLookupReady {
                                    conn_id,
                                    token,
                                },
                            ));
                        })
                        .abort_handle(),
                );
            }
            DriverCommand::AnswerReleaseChunk { id, result } => {
                if let Some(reply) = self.release_replies.remove(&id) {
                    let _ = reply.send(result);
                }
            }
            DriverCommand::WaitClientRead {
                conn_id,
                token,
                delay,
            } => {
                let internal = self.internal_tx.clone();
                self.handle.spawn(async move {
                    tokio::time::sleep(delay).await;
                    let _ = internal.send(InternalEvent::Machine(
                        MachineEvent::ClientReadExpired { conn_id, token },
                    ));
                });
            }
            DriverCommand::SendEphemeral { conn_id, up } => {
                if let Some((active_id, sender)) = &self.active_sender
                    && *active_id == conn_id
                {
                    let _ = sender.send(up);
                }
            }
        }
    }

    fn shutdown(&mut self) {
        for task in [
            self.session_task.take(),
            self.pairing_task.take(),
            self.save_retry_task.take(),
            self.lookup_retry_task.take(),
        ]
        .into_iter()
        .flatten()
        {
            task.abort();
        }
        self.active_sender = None;
        self.pending_paired = None;
        self.disk.flush();
    }
}

async fn run_connection_reader(
    from: From,
    conn_id: u64,
    mut connection: client::Connection,
    internal_tx: mpsc::UnboundedSender<InternalEvent>,
) {
    loop {
        match connection.recv().await {
            Ok(Some(down)) => {
                let event = match down {
                    heiko_remote::Down::ClientReply { correlation, body } => {
                        MachineEvent::ClientReply {
                            conn_id,
                            correlation,
                            body,
                        }
                    }
                    down => {
                        let cursor =
                            down.seq().map(|seq| connection.cursor(seq));
                        MachineEvent::SessionDown { from, cursor, down }
                    }
                };
                if internal_tx.send(InternalEvent::Machine(event)).is_err() {
                    return;
                }
            }
            Ok(None) => break,
            Err(error) => {
                if matches!(error, ClientError::Cbor(_)) {
                    eprintln!(
                        "heiko: wire decode error from computer: {error}"
                    );
                }
                break;
            }
        }
    }
    let _ = internal_tx.send(InternalEvent::Machine(
        MachineEvent::SessionDisconnected { from },
    ));
}

/// Starts the pure-Tokio phone remote channel driver with zero UI-toolkit
/// dependency, symmetric to `Host::drive`.
///
/// Cold-start restoration outputs (`RestoreReplica` or `RestoreClassA`,
/// `PhoneName`, and `StartPairing(Welcome)` or `Pairing(Reaching)`) are
/// pre-enqueued on [`RemoteChannels::updates_rx`] before [`drive`] returns.
pub fn drive(platform: Platform) -> std::io::Result<RemoteChannels> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;

    let credentials = load(&platform.dir);
    let outbox = Outbox::load(&platform.dir);
    let persisted_replica = PersistedReplica::load(&platform.dir);
    let blobs = BlobCache::open(platform.dir.join(BLOBS_DIR));

    let (machine, boot_step) = RemoteMachine::boot(
        platform.name.clone(),
        credentials,
        outbox,
        persisted_replica,
    );

    let (in_tx, mut in_rx) = mpsc::unbounded_channel::<RemoteIn>();
    let (out_tx, updates_rx) = mpsc::unbounded_channel::<RemoteOut>();
    let (internal_tx, mut internal_rx) =
        mpsc::unbounded_channel::<InternalEvent>();
    let (stop_tx, mut stop_rx) = watch::channel(false);
    let (done_tx, done_rx) = std::sync::mpsc::channel();

    for out in boot_step.outs {
        let _ = out_tx.send(out);
    }
    let boot_commands = boot_step.commands;

    let report: SaveReport = {
        let internal_tx = internal_tx.clone();
        Arc::new(move |save, result| {
            let _ = internal_tx.send(InternalEvent::Machine(
                MachineEvent::OutboxSaved { save, result },
            ));
        })
    };
    let disk = DiskSaver::start(&runtime, platform.dir.clone(), report);
    let rt_handle = runtime.handle().clone();
    let mut actor = DriverActor {
        handle: rt_handle.clone(),
        platform,
        machine,
        disk,
        out_tx,
        internal_tx,
        next_conn_id: Arc::new(AtomicU64::new(1)),
        pairing_task: None,
        session_task: None,
        save_retry_task: None,
        lookup_retry_task: None,
        active_sender: None,
        release_replies: BTreeMap::new(),
        pending_paired: None,
    };

    rt_handle.spawn(async move {
        for command in boot_commands {
            actor.execute_command(command).await;
        }
        loop {
            tokio::select! {
                biased;
                Ok(()) = stop_rx.changed(), if *stop_rx.borrow() => {
                    while let Ok(cmd) = in_rx.try_recv() {
                        actor.handle_in(cmd).await;
                    }
                    break;
                }
                maybe_in = in_rx.recv() => {
                    match maybe_in {
                        Some(cmd) => actor.handle_in(cmd).await,
                        None => break,
                    }
                }
                Some(internal) = internal_rx.recv() => {
                    actor.handle_internal(internal).await;
                }
            }
        }
        actor.shutdown();
        // Drop `actor` (including `out_tx`) BEFORE signaling `done_tx` so
        // `updates_rx.recv().await` immediately observes channel closure.
        drop(actor);
        let _ = done_tx.send(());
    });

    let handle = RemoteHandle {
        inner: Arc::new(Mutex::new(Some(RunningRuntime {
            stop_tx,
            done_rx,
            runtime,
        }))),
    };

    Ok(RemoteChannels {
        events_tx: RemoteEventsTx {
            tx: in_tx,
            release_sequence: Arc::default(),
            release_permits: Arc::new(Semaphore::new(
                super::client_chunk::MAX_IN_FLIGHT,
            )),
        },
        updates_rx,
        blobs,
        handle,
    })
}
