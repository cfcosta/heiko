//! The computer's side: it listens for phones over TLS, pairs them,
//! checks their tokens, and sends every phone the same numbered
//! messages as canonical binary CBOR frames (protocol v4, ADR 0072).
//!
//! One task owns the state (the feed, the connections) and takes
//! commands in order, so what one thread asks happens in the order it
//! asked. Each server run owns a fresh feed id: a phone that comes back
//! with a matching [`FeedCursor`] gets what it missed if the host still
//! has it; otherwise the app is asked for a snapshot.

use std::{
    collections::{HashMap, VecDeque},
    io,
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use futures_util::{SinkExt as _, StreamExt as _};
use heiko_crdt::dot::{Dot, DotContext, ReplicaId};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{
        OwnedSemaphorePermit,
        Semaphore,
        mpsc::{self, UnboundedReceiver, UnboundedSender},
    },
    time::timeout,
};
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::{
    accept_async_with_config,
    tungstenite::{
        Bytes,
        Message,
        protocol::{CloseFrame, frame::coding::CloseCode},
    },
};

pub use crate::feed::REPLAY;
use crate::{
    clock::Clock,
    devices::{Device, Devices, DevicesError, DevicesFile, Undo},
    feed::{Feed, Joined},
    pairing::{Address, Fingerprint, PairingCode},
    tls::{Identity, TlsError},
    wire::{
        self,
        Answer,
        Down,
        FeedCursor,
        Hello,
        Payload,
        Refusal,
        Up,
        VERSION,
        ws_config,
    },
};

/// How long a phone has to finish TLS, the WebSocket and its hello.
const HANDSHAKE: Duration = Duration::from_secs(10);
const PING: Duration = Duration::from_secs(15);
/// A phone not heard from for this long is gone.
const IDLE: Duration = Duration::from_secs(45);
/// Maximum queued outbound frames per phone before treating it as stalled.
const CONN_QUEUE: usize = 256;
/// Maximum time allowed for a single WebSocket frame write before dropping.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

pub struct ServerConfig {
    pub listen: SocketAddr,
    /// Where the certificate and the paired phones are kept.
    pub dir: PathBuf,
    /// The computer's name, as phones show it.
    pub host: String,
    /// What time it is: [`SystemClock`](crate::SystemClock) but in tests.
    pub clock: Arc<dyn Clock>,
}

/// One phone's connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConnId(u64);

/// What the app is told.
#[derive(Debug, Clone, PartialEq)]
pub enum ServerEvent {
    /// A phone needs everything: answer with [`ServerHandle::snapshot`].
    /// Messages broadcast before that are in the snapshot, and reach it
    /// no other way.
    NeedSnapshot { conn: ConnId, device: Device },
    /// A phone sent this.
    ///
    /// For durable outbox requests (`dot: Some(dot)`), the server does not
    /// record `dot` as executed in `phones.cbor` or send `Down::Ack` until
    /// the app confirms durability via [`ServerHandle::ack_up`] (or rejects
    /// via [`ServerHandle::reject_up`]). Ephemeral read-only RPCs carry
    /// `dot: None` and need no confirmation.
    Up {
        conn: ConnId,
        dot: Option<Dot>,
        device: Device,
        body: Payload,
    },
    /// A phone paired, connected, was renamed or revoked.
    DevicesChanged(Vec<Device>),
    /// The phone `device` (its id) has no connection left: it closed, or
    /// was revoked. What the app keeps for it while it is there can go.
    Left { device: String },
}

#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error(transparent)]
    Tls(#[from] TlsError),
    #[error(transparent)]
    Devices(#[from] DevicesError),
    #[error("could not listen: {0}")]
    Io(#[from] io::Error),
}

pub struct Server;

impl Server {
    /// Listens on `config.listen`, on the current tokio runtime.
    pub async fn start(
        config: ServerConfig,
    ) -> Result<(ServerHandle, UnboundedReceiver<ServerEvent>), ServerError>
    {
        let identity =
            Identity::load_or_create(&config.dir, &config.host).await?;
        let acceptor = TlsAcceptor::from(identity.server_config()?);
        let devices = Arc::new(
            DevicesFile::load(&config.dir, config.clock.clone()).await?,
        );
        let listener = TcpListener::bind(config.listen).await?;
        let local_addr = listener.local_addr()?;
        let (commands, receiver) = mpsc::unbounded_channel();
        let (events, events_out) = mpsc::unbounded_channel();
        let state = State {
            // Each host boot owns a fresh random feed id, so sequence
            // numbers never collide across restarts or wall-clock jumps.
            feed: Feed::new(0),
            conns: HashMap::new(),
            in_flight: HashMap::new(),
            devices: devices.clone(),
            host: config.host.clone(),
            events: events.clone(),
        };
        tokio::spawn(state.run(receiver));
        tokio::spawn(listen(listener, acceptor, commands.clone()));
        let host_id = devices.lock().host_id();
        let handle = ServerHandle {
            inner: Arc::new(Inner {
                commands,
                events,
                devices,
                host_id,
                fingerprint: identity.fingerprint(),
                host: config.host,
                local_addr,
            }),
        };
        Ok((handle, events_out))
    }
}

/// Drives a running server. Clones drive the same one.
#[derive(Clone)]
pub struct ServerHandle {
    inner: Arc<Inner>,
}

struct Inner {
    commands: UnboundedSender<Command>,
    events: UnboundedSender<ServerEvent>,
    devices: Arc<DevicesFile>,
    host_id: ReplicaId,
    fingerprint: Fingerprint,
    host: String,
    local_addr: SocketAddr,
}

impl Drop for Inner {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Stop);
    }
}

impl ServerHandle {
    /// Sends `body` to every phone, numbered.
    pub fn broadcast(&self, body: Payload) {
        self.command(Command::Broadcast(body));
    }

    /// Sends `body` to the phones connected now, unnumbered and not
    /// kept for one that comes back ([`Down::Transient`]).
    pub fn broadcast_transient(&self, body: Payload) {
        self.command(Command::Transient(body));
    }

    /// Sends `body` only to connections belonging to `device`, unnumbered
    /// and not kept for replay ([`Down::Transient`]).
    pub fn send_transient(&self, device: &str, body: Payload) {
        self.command(Command::TransientTo(device.to_owned(), body));
    }

    /// Answers a [`ServerEvent::NeedSnapshot`].
    pub fn snapshot(&self, conn: ConnId, bodies: Vec<Payload>) {
        self.command(Command::Snapshot(conn, bodies));
    }

    /// Confirms that durable phone request `dot` is now recoverable on the
    /// host: persists `dot` in `phones.cbor` and sends `Down::Ack` in
    /// connection order.
    pub fn ack_up(&self, dot: Dot) {
        self.command(Command::CommitUp { dot, ok: true });
    }

    /// Rejects durable phone request `dot` because the host could not make it
    /// durable: leaves `dot` unrecorded and closes waiting connections without
    /// sending `Down::Ack`, so the phone retries on reconnect.
    pub fn reject_up(&self, dot: Dot) {
        self.command(Command::CommitUp { dot, ok: false });
    }

    /// A new code to pair a phone with, reaching the computer at
    /// `address`; the one before stops working.
    pub fn pairing_code(&self, address: Address) -> PairingCode {
        let secret = self.devices().open_secret();
        PairingCode {
            address,
            host: self.inner.host.clone(),
            fingerprint: self.inner.fingerprint,
            secret,
        }
    }

    /// Stops the open pairing code working.
    pub fn close_pairing(&self) {
        self.devices().close_secret();
    }

    pub fn paired(&self) -> Vec<Device> {
        self.devices().list()
    }

    /// This computer's stable replica identity.
    pub fn host_id(&self) -> ReplicaId {
        self.inner.host_id
    }

    /// Forgets a phone: its token is refused, and its connections close.
    pub async fn revoke(&self, id: &str) -> Result<bool, DevicesError> {
        let Some(undo) = self.devices().revoke(id) else {
            return Ok(false);
        };
        self.inner.devices.save_or_undo(undo).await?;
        self.command(Command::Revoked(id.to_owned()));
        self.changed();
        Ok(true)
    }

    pub async fn rename(
        &self,
        id: &str,
        name: &str,
    ) -> Result<bool, DevicesError> {
        let Some(undo) = self.devices().rename(id, name) else {
            return Ok(false);
        };
        self.inner.devices.save_or_undo(undo).await?;
        self.changed();
        Ok(true)
    }

    pub fn fingerprint(&self) -> Fingerprint {
        self.inner.fingerprint
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.inner.local_addr
    }

    /// Stops listening and closes every connection.
    pub fn stop(&self) {
        self.command(Command::Stop);
    }

    fn devices(&self) -> std::sync::MutexGuard<'_, Devices> {
        self.inner.devices.lock()
    }

    fn changed(&self) {
        let list = self.devices().list();
        let _ = self.inner.events.send(ServerEvent::DevicesChanged(list));
    }

    fn command(&self, command: Command) {
        // A stopped server takes no more commands.
        let _ = self.inner.commands.send(command);
    }
}

enum Command {
    Broadcast(Payload),
    Transient(Payload),
    TransientTo(String, Payload),
    Snapshot(ConnId, Vec<Payload>),
    Revoked(String),
    Stop,
    Hello {
        conn: ConnId,
        hello: Hello,
        out: mpsc::Sender<Out>,
    },
    Up {
        conn: ConnId,
        id: u64,
        body: Payload,
    },
    CommitUp {
        dot: Dot,
        ok: bool,
    },
    Ephemeral {
        conn: ConnId,
        body: Payload,
    },
    Closed(ConnId),
}

/// What a connection's task writes.
enum Out {
    /// Opening `Answer::Welcome`: transitions the connection out of the
    /// pre-auth handshake phase and releases `handshake_permit`.
    Welcome(Bytes),
    /// Opening `Answer::Refused`: sent before closing the connection without
    /// ever entering the authenticated `Up` loop.
    Refuse(Bytes),
    Frame(Bytes),
    /// Missed frames replayed on reconnect: queued as one slot so a
    /// replay longer than [`CONN_QUEUE`] does not evict the resuming
    /// phone before its writer task drains them.
    Frames(Vec<Bytes>),
    Close,
}

struct Conn {
    device: String,
    replica: ReplicaId,
    out: mpsc::Sender<Out>,
    /// Ordered durable request numbers received on this connection, paired
    /// with whether each has been durably committed (`true`) or is still
    /// awaiting host confirmation (`false`). Because `Down::Ack { up }` is
    /// cumulative on the phone (`Outbox::taken`), only a contiguous committed
    /// prefix is popped and acknowledged.
    pending_acks: VecDeque<(u64, bool)>,
}

struct InFlight {
    /// Connections waiting for this dot to commit so they can advance their
    /// ordered `pending_acks` queue.
    conns: Vec<ConnId>,
}

struct Admitted {
    host_id: ReplicaId,
    device: Device,
    replica: ReplicaId,
    token: Option<String>,
    last: Option<FeedCursor>,
    executed: DotContext,
    undo: Undo,
}

struct State {
    /// The messages sent, and which connections take new ones.
    feed: Feed<ConnId>,
    conns: HashMap<ConnId, Conn>,
    /// Durable intents dispatched to the app and awaiting `CommitUp`.
    in_flight: HashMap<Dot, InFlight>,
    devices: Arc<DevicesFile>,
    host: String,
    events: UnboundedSender<ServerEvent>,
}

impl State {
    async fn run(mut self, mut commands: UnboundedReceiver<Command>) {
        while let Some(command) = commands.recv().await {
            match command {
                Command::Broadcast(body) => self.broadcast(body),
                Command::Transient(body) => {
                    let (down, to) = self.feed.transient(body);
                    self.send_to(&down, to);
                }
                Command::TransientTo(device, body) => {
                    let (down, to) = self.feed.transient(body);
                    let targets: Vec<ConnId> = to
                        .into_iter()
                        .filter(|id| {
                            self.conns
                                .get(id)
                                .is_some_and(|conn| conn.device == device)
                        })
                        .collect();
                    self.send_to(&down, targets);
                }
                Command::Snapshot(conn, bodies) => self.snapshot(conn, bodies),
                Command::Revoked(id) => {
                    let feed = &mut self.feed;
                    let mut cut = false;
                    self.conns.retain(|conn_id, conn| {
                        let keep = conn.device != id;
                        if !keep {
                            let _ = conn.out.try_send(Out::Close);
                            feed.leave(*conn_id);
                            cut = true;
                        }
                        keep
                    });
                    if cut {
                        let _ =
                            self.events.send(ServerEvent::Left { device: id });
                    }
                }
                Command::Stop => break,
                Command::Hello { conn, hello, out } => {
                    self.hello(conn, hello, out).await
                }
                Command::Up { conn, id, body } => self.up(conn, id, body),
                Command::CommitUp { dot, ok } => self.commit_up(dot, ok).await,
                Command::Ephemeral { conn, body } => self.ephemeral(conn, body),
                Command::Closed(conn) => self.leave(conn),
            }
        }
        // Dropping the connections' senders closes them; the listener
        // sees the commands closed and stops.
    }

    /// Connection `conn` is gone: nothing more is sent on it or taken
    /// from it.
    fn leave(&mut self, conn: ConnId) {
        self.feed.leave(conn);
        for flight in self.in_flight.values_mut() {
            flight.conns.retain(|c| *c != conn);
        }
        let Some(closed) = self.conns.remove(&conn) else {
            return;
        };
        // A phone that came back on a new connection before its old one
        // closed is still there.
        if !self
            .conns
            .values()
            .any(|other| other.device == closed.device)
        {
            let _ = self.events.send(ServerEvent::Left {
                device: closed.device,
            });
        }
    }

    fn broadcast(&mut self, body: Payload) {
        let (down, to) = self.feed.broadcast(body);
        self.send_to(&down, to);
    }

    fn send_to(&mut self, down: &Down, targets: Vec<ConnId>) {
        if targets.is_empty() {
            return;
        }
        let Some(frame) = try_to_frame(down) else {
            return;
        };
        let mut stalled = Vec::new();
        for id in targets {
            if let Some(conn) = self.conns.get(&id)
                && conn.out.try_send(Out::Frame(frame.clone())).is_err()
            {
                stalled.push(id);
            }
        }
        for id in stalled {
            self.leave(id);
        }
    }

    fn snapshot(&mut self, id: ConnId, bodies: Vec<Payload>) {
        let (Some(conn), Some(down)) =
            (self.conns.get(&id), self.feed.snapshot(id, bodies))
        else {
            return;
        };
        let Some(frame) = try_to_frame(&down) else {
            return;
        };
        if conn.out.try_send(Out::Frame(frame)).is_err() {
            self.leave(id);
        }
    }

    /// A phone pairs or resumes. Its device is saved before it is
    /// welcomed; not saved, it is put back as it was, so the secret
    /// still pairs and no device is there that is not on disk.
    async fn hello(
        &mut self,
        id: ConnId,
        hello: Hello,
        out: mpsc::Sender<Out>,
    ) {
        if hello.version() != VERSION {
            return refuse(&out, Refusal::Version { speaks: VERSION });
        }
        let admitted = match self.admit(hello) {
            Ok(admitted) => admitted,
            Err(refusal) => return refuse(&out, refusal),
        };
        if self.devices.save_or_undo(admitted.undo).await.is_err() {
            return close(&out);
        }
        // Re-check device membership after awaiting disk persistence in case
        // `ServerHandle::revoke` removed this device concurrently, and read
        // a fresh device list for `DevicesChanged`.
        let list = {
            let devices = self.devices.lock();
            if devices.device(&admitted.device.id).is_none() {
                return refuse(&out, Refusal::UnknownToken);
            }
            devices.list()
        };
        let joined = self.feed.join(id, admitted.last);
        let Some(welcome) = try_to_frame(&Answer::Welcome {
            version: VERSION,
            host_id: admitted.host_id,
            host: self.host.clone(),
            device: admitted.device.id.clone(),
            token: admitted.token,
            feed: self.feed.id(),
            resumed: matches!(joined, Joined::Replay(_)),
            executed: admitted.executed,
        }) else {
            self.feed.leave(id);
            return close(&out);
        };
        if out.try_send(Out::Welcome(welcome)).is_err() {
            self.feed.leave(id);
            return;
        }
        if let Joined::Replay(missed) = &joined
            && !missed.is_empty()
        {
            let frames: Vec<Bytes> =
                missed.iter().filter_map(try_to_frame).collect();
            if out.try_send(Out::Frames(frames)).is_err() {
                self.feed.leave(id);
                return;
            }
        }
        self.conns.insert(
            id,
            Conn {
                device: admitted.device.id.clone(),
                replica: admitted.replica,
                out,
                pending_acks: VecDeque::new(),
            },
        );
        let _ = self.events.send(ServerEvent::DevicesChanged(list));
        if joined == Joined::NeedSnapshot {
            let _ = self.events.send(ServerEvent::NeedSnapshot {
                conn: id,
                device: admitted.device,
            });
        }
    }

    fn admit(&self, hello: Hello) -> Result<Admitted, Refusal> {
        let mut devices = self.devices.lock();
        let host_id = devices.host_id();
        let (device, replica, token, last, undo) = match hello {
            Hello::Pair {
                replica,
                secret,
                name,
                ..
            } => {
                let (device, token, undo) =
                    devices.pair(&secret, &name, replica)?;
                (device, replica, Some(token), None, undo)
            }
            Hello::Resume {
                replica,
                token,
                last,
                ..
            } => {
                let (device, undo) = devices
                    .resume(&token, replica)
                    .ok_or(Refusal::UnknownToken)?;
                (device, replica, None, last, undo)
            }
        };
        let executed = devices.executed_for(replica);
        Ok(Admitted {
            host_id,
            device,
            replica,
            token,
            last,
            executed,
            undo,
        })
    }

    /// A phone's durable request: dispatched once per `(replica, id)` dot,
    /// however often it comes (even across restarts and re-pairings), and
    /// recorded in `phones.cbor` + answered with `Down::Ack` only after the
    /// host confirms the change is recoverable ([`ServerHandle::ack_up`]).
    /// One from a revoked phone is neither.
    fn up(&mut self, conn: ConnId, up: u64, body: Payload) {
        let Some(Conn {
            device: id,
            replica,
            ..
        }) = self.conns.get(&conn)
        else {
            return;
        };
        let (id, replica) = (id.clone(), *replica);
        let dot = Dot::new(replica, up);
        let (already_executed, device) = {
            let devices = self.devices.lock();
            // Revoked since it connected, its connection about to close: not
            // answered, so the phone keeps it rather than lose it.
            let Some(device) = devices.device(&id) else {
                return;
            };
            (devices.is_executed(dot), device)
        };
        if already_executed {
            self.enqueue_ack(conn, up, true);
            self.flush_acks(conn);
            return;
        }
        self.enqueue_ack(conn, up, false);
        if let Some(flight) = self.in_flight.get_mut(&dot) {
            if !flight.conns.contains(&conn) {
                flight.conns.push(conn);
            }
            return;
        }
        self.in_flight.insert(dot, InFlight { conns: vec![conn] });
        let _ = self.events.send(ServerEvent::Up {
            conn,
            dot: Some(dot),
            device,
            body,
        });
    }

    async fn commit_up(&mut self, dot: Dot, ok: bool) {
        let Some(flight) = self.in_flight.remove(&dot) else {
            return;
        };
        if !ok {
            for conn in flight.conns {
                if let Some(entry) = self.conns.get(&conn) {
                    close(&entry.out);
                }
                self.leave(conn);
            }
            return;
        }
        let newly_recorded = self.devices.lock().record_executed(dot);
        if newly_recorded
            && self.devices.save_or_undo(Undo::Take { dot }).await.is_err()
        {
            // Not saved: not taken after all, and not answered. Nothing
            // after it on this connection is answered either: the connection
            // closes, and the phone sends them all again, in order, on its
            // next. The take is put back before any other save may write it.
            for conn in flight.conns {
                if let Some(entry) = self.conns.get(&conn) {
                    close(&entry.out);
                }
                self.leave(conn);
            }
            return;
        }
        for conn in flight.conns {
            if let Some(entry) = self.conns.get_mut(&conn) {
                for (up, committed) in &mut entry.pending_acks {
                    if *up == dot.counter {
                        *committed = true;
                    }
                }
            }
            self.flush_acks(conn);
        }
    }

    fn enqueue_ack(&mut self, conn: ConnId, up: u64, committed: bool) {
        let Some(entry) = self.conns.get_mut(&conn) else {
            return;
        };
        if let Some((_, done)) =
            entry.pending_acks.iter_mut().find(|(u, _)| *u == up)
        {
            *done |= committed;
        } else {
            entry.pending_acks.push_back((up, committed));
        }
    }

    fn flush_acks(&mut self, conn: ConnId) {
        let mut to_send = Vec::new();
        let out = {
            let Some(entry) = self.conns.get_mut(&conn) else {
                return;
            };
            while entry
                .pending_acks
                .front()
                .is_some_and(|(_, committed)| *committed)
            {
                if let Some((up, _)) = entry.pending_acks.pop_front() {
                    to_send.push(up);
                }
            }
            entry.out.clone()
        };
        for up in to_send {
            if let Some(ack) = try_to_frame(&Down::Ack { up })
                && out.try_send(Out::Frame(ack)).is_err()
            {
                self.leave(conn);
                return;
            }
        }
    }

    /// An ephemeral read-only phone RPC: forwarded immediately to the app
    /// without mutating `ExecutedIntents` or `fsync`ing `phones.cbor`.
    fn ephemeral(&mut self, conn: ConnId, body: Payload) {
        let Some(Conn { device: id, .. }) = self.conns.get(&conn) else {
            return;
        };
        let Some(device) = self.devices.lock().device(id) else {
            return;
        };
        let _ = self.events.send(ServerEvent::Up {
            conn,
            dot: None,
            device,
            body,
        });
    }
}

/// Maximum concurrent unauthenticated TLS + WebSocket handshakes in flight.
const MAX_CONCURRENT_HANDSHAKES: usize = 16;

fn close(out: &mpsc::Sender<Out>) {
    let _ = out.try_send(Out::Close);
}

fn refuse(out: &mpsc::Sender<Out>, reason: Refusal) {
    if let Some(frame) = try_to_frame(&Answer::Refused { reason }) {
        let _ = out.try_send(Out::Refuse(frame));
    } else {
        close(out);
    }
}

/// Refuses a client whose opening frame is not a readable v4 CBOR [`Hello`]
/// (such as a pre-v4 JSON text client or an older CBOR schema).
async fn refuse_incompatible<S, E>(sink: &mut S)
where
    S: futures_util::Sink<Message, Error = E> + Unpin,
{
    if let Some(frame) = try_to_frame(&Answer::Refused {
        reason: Refusal::Version { speaks: VERSION },
    }) {
        let _ = timeout(WRITE_TIMEOUT, sink.send(Message::Binary(frame))).await;
    }
    let _ = timeout(
        WRITE_TIMEOUT,
        sink.send(Message::Close(Some(CloseFrame {
            code: CloseCode::Unsupported,
            reason: format!("protocol v{VERSION} required").into(),
        }))),
    )
    .await;
}

fn try_to_frame(frame: &impl serde::Serialize) -> Option<Bytes> {
    match wire::encode(frame) {
        Ok(bytes) => Some(Bytes::from(bytes)),
        Err(error) => {
            eprintln!("heiko-remote: failed to encode wire frame: {error}");
            None
        }
    }
}

async fn listen(
    listener: TcpListener,
    acceptor: TlsAcceptor,
    commands: UnboundedSender<Command>,
) {
    let next = AtomicU64::new(0);
    let handshakes = Arc::new(Semaphore::new(MAX_CONCURRENT_HANDSHAKES));
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            () = commands.closed() => return,
        };
        let Ok((tcp, _)) = accepted else {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        let Ok(permit) = handshakes.clone().try_acquire_owned() else {
            // Handshake slots saturated: drop excess unauthenticated TCP
            // connection immediately before TLS/WebSocket allocation.
            drop(tcp);
            continue;
        };
        let conn = ConnId(next.fetch_add(1, Ordering::Relaxed));
        tokio::spawn(serve(
            tcp,
            acceptor.clone(),
            commands.clone(),
            conn,
            permit,
        ));
    }
}

/// One phone: TLS, the WebSocket, its hello, then frames both ways.
async fn serve(
    tcp: TcpStream,
    acceptor: TlsAcceptor,
    commands: UnboundedSender<Command>,
    conn: ConnId,
    handshake_permit: OwnedSemaphorePermit,
) {
    let _ = tcp.set_nodelay(true);
    let Ok(Ok(tls)) = timeout(HANDSHAKE, acceptor.accept(tcp)).await else {
        return;
    };
    let Ok(Ok(socket)) =
        timeout(HANDSHAKE, accept_async_with_config(tls, Some(ws_config())))
            .await
    else {
        return;
    };
    let (mut sink, mut stream) = socket.split();
    let hello = match timeout(HANDSHAKE, stream.next()).await {
        Ok(Some(Ok(Message::Binary(bytes)))) => {
            match wire::decode::<Hello>(&bytes) {
                Ok(hello) => hello,
                Err(_) => {
                    refuse_incompatible(&mut sink).await;
                    return;
                }
            }
        }
        // Pre-v4 phones speak JSON in Text frames: reply with an explicit
        // `Refusal::Version` and a clean close frame instead of dropping silently.
        Ok(Some(Ok(Message::Text(_)))) => {
            refuse_incompatible(&mut sink).await;
            return;
        }
        _ => return,
    };
    let (out, mut outgoing) = mpsc::channel(CONN_QUEUE);
    if commands.send(Command::Hello { conn, hello, out }).is_err() {
        return;
    }
    // Hold `handshake_permit` until `State::hello` authenticates the peer and
    // we deliver `Welcome`, and never read `Up` frames before authentication.
    match timeout(HANDSHAKE, outgoing.recv()).await {
        Ok(Some(Out::Welcome(bytes))) => {
            if !matches!(
                timeout(WRITE_TIMEOUT, sink.send(Message::Binary(bytes))).await,
                Ok(Ok(()))
            ) {
                let _ = commands.send(Command::Closed(conn));
                return;
            }
        }
        Ok(Some(Out::Refuse(bytes))) => {
            let _ =
                timeout(WRITE_TIMEOUT, sink.send(Message::Binary(bytes))).await;
            let _ =
                timeout(WRITE_TIMEOUT, sink.send(Message::Close(None))).await;
            return;
        }
        _ => {
            let _ =
                timeout(WRITE_TIMEOUT, sink.send(Message::Close(None))).await;
            let _ = commands.send(Command::Closed(conn));
            return;
        }
    }
    drop(handshake_permit);
    let mut ping = tokio::time::interval(PING);
    ping.tick().await;
    let mut heard = Instant::now();
    let mut pending_replay = std::collections::VecDeque::<Bytes>::new();
    loop {
        tokio::select! {
            out = outgoing.recv(), if pending_replay.is_empty() => match out {
                Some(Out::Frame(bytes) | Out::Welcome(bytes)) => {
                    if !matches!(
                        timeout(WRITE_TIMEOUT, sink.send(Message::Binary(bytes))).await,
                        Ok(Ok(()))
                    ) {
                        break;
                    }
                }
                Some(Out::Refuse(bytes)) => {
                    let _ = timeout(WRITE_TIMEOUT, sink.send(Message::Binary(bytes))).await;
                    let _ = timeout(WRITE_TIMEOUT, sink.send(Message::Close(None))).await;
                    break;
                }
                Some(Out::Frames(frames)) => {
                    pending_replay.extend(frames);
                }
                Some(Out::Close) | None => {
                    let _ = timeout(WRITE_TIMEOUT, sink.send(Message::Close(None))).await;
                    break;
                }
            },
            () = std::future::ready(()), if !pending_replay.is_empty() => {
                let bytes = pending_replay.pop_front().expect("checked non-empty");
                if !matches!(
                    timeout(WRITE_TIMEOUT, sink.send(Message::Binary(bytes))).await,
                    Ok(Ok(()))
                ) {
                    break;
                }
            }
            frame = stream.next() => match frame {
                Some(Ok(Message::Binary(bytes))) => {
                    heard = Instant::now();
                    match wire::decode::<Up>(&bytes) {
                        Ok(Up::Up { id, body }) => {
                            let _ =
                                commands.send(Command::Up { conn, id, body });
                        }
                        Ok(Up::Ephemeral { body }) => {
                            let _ =
                                commands.send(Command::Ephemeral { conn, body });
                        }
                        Err(error) => {
                            eprintln!(
                                "heiko-remote: invalid Up frame on {conn:?}: \
                                 {error}"
                            );
                            let _ = timeout(
                                WRITE_TIMEOUT,
                                sink.send(Message::Close(Some(CloseFrame {
                                    code: CloseCode::Invalid,
                                    reason: "invalid CBOR frame".into(),
                                }))),
                            )
                            .await;
                            break;
                        }
                    }
                }
                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                Some(Ok(_)) => heard = Instant::now(),
            },
            _ = ping.tick() => {
                if heard.elapsed() > IDLE
                    || !matches!(
                        timeout(WRITE_TIMEOUT, sink.send(Message::Ping(Vec::new().into()))).await,
                        Ok(Ok(()))
                    )
                {
                    break;
                }
            }
        }
    }
    let _ = commands.send(Command::Closed(conn));
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dropping_last_server_handle_stops_listener() {
        let dir = tempfile::tempdir().unwrap();
        let config = ServerConfig {
            listen: SocketAddr::from(([127, 0, 0, 1], 0)),
            dir: dir.path().to_owned(),
            host: "test-host".into(),
            clock: Arc::new(crate::SystemClock),
        };
        let (handle, _events) = Server::start(config).await.unwrap();
        let addr = handle.local_addr();
        drop(handle);

        // Once the last handle drops, `Inner::drop` sends `Command::Stop`,
        // causing `State::run` and `listen` to exit and release `addr`.
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match TcpListener::bind(addr).await {
                Ok(_rebound) => break,
                Err(_) if Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(error) => panic!(
                    "listener stayed bound after last ServerHandle dropped: {error}"
                ),
            }
        }
    }

    #[tokio::test]
    async fn stalled_connection_is_evicted_when_outbound_queue_fills() {
        let dir = tempfile::tempdir().unwrap();
        let devices = Arc::new(
            DevicesFile::load(dir.path(), Arc::new(crate::SystemClock))
                .await
                .unwrap(),
        );
        let (events_tx, mut events_rx) = mpsc::unbounded_channel();
        let mut state = State {
            feed: Feed::new(0),
            conns: HashMap::new(),
            in_flight: HashMap::new(),
            devices,
            host: "host".into(),
            events: events_tx,
        };
        // Register a connection whose receiver is never drained (`_rx` held).
        let (tx, _rx) = mpsc::channel(CONN_QUEUE);
        let conn_id = ConnId(1);
        state.feed.join(conn_id, None);
        state.conns.insert(
            conn_id,
            Conn {
                device: "phone-1".into(),
                replica: ReplicaId::random(),
                out: tx,
                pending_acks: VecDeque::new(),
            },
        );
        // Move `conn_id` past `NeedSnapshot` so broadcasts target it.
        state.snapshot(conn_id, Vec::new());
        // Broadcast more than `CONN_QUEUE` messages; stalled peer must be
        // evicted once its bounded queue fills.
        for i in 0..(CONN_QUEUE + 8) {
            state.broadcast(Payload::encode_wire(&i).unwrap());
        }
        assert!(
            !state.conns.contains_key(&conn_id),
            "stalled connection should have been evicted"
        );
        assert!(matches!(
            events_rx.try_recv(),
            Ok(ServerEvent::Left { device }) if device == "phone-1"
        ));
    }

    #[tokio::test]
    async fn resuming_phone_with_more_than_conn_queue_missed_is_not_evicted() {
        let dir = tempfile::tempdir().unwrap();
        let devices = Arc::new(
            DevicesFile::load(dir.path(), Arc::new(crate::SystemClock))
                .await
                .unwrap(),
        );
        let secret = devices.lock().open_secret().as_str().to_owned();
        let replica = ReplicaId::random();
        let (events_tx, _events_rx) = mpsc::unbounded_channel();
        let mut state = State {
            feed: Feed::new(0),
            conns: HashMap::new(),
            in_flight: HashMap::new(),
            devices,
            host: "host".into(),
            events: events_tx,
        };
        let (pair_tx, mut pair_rx) = mpsc::channel(CONN_QUEUE);
        state
            .hello(
                ConnId(1),
                Hello::Pair {
                    version: VERSION,
                    replica,
                    secret,
                    name: "phone".into(),
                },
                pair_tx,
            )
            .await;
        let Some(Out::Welcome(welcome)) = pair_rx.recv().await else {
            panic!("expected Welcome frame");
        };
        let Answer::Welcome {
            token: Some(token),
            feed,
            ..
        } = wire::decode(&welcome).unwrap()
        else {
            panic!("expected Welcome with token");
        };
        state.snapshot(ConnId(1), Vec::new());
        state.leave(ConnId(1));

        let missed_count = CONN_QUEUE + 64;
        for i in 0..missed_count {
            state.broadcast(Payload::encode_wire(&i).unwrap());
        }

        let (resume_tx, mut resume_rx) = mpsc::channel(CONN_QUEUE);
        state
            .hello(
                ConnId(2),
                Hello::Resume {
                    version: VERSION,
                    replica,
                    token,
                    last: Some(FeedCursor { feed, seq: 0 }),
                },
                resume_tx,
            )
            .await;

        assert!(
            state.conns.contains_key(&ConnId(2)),
            "resuming phone must stay registered when replay exceeds CONN_QUEUE"
        );
        let Some(Out::Welcome(welcome)) = resume_rx.recv().await else {
            panic!("expected Welcome frame");
        };
        let Answer::Welcome { resumed: true, .. } =
            wire::decode(&welcome).unwrap()
        else {
            panic!("expected resumed Welcome");
        };
        let Some(Out::Frames(replayed)) = resume_rx.recv().await else {
            panic!("expected batched replay frames");
        };
        assert_eq!(replayed.len(), missed_count);
    }

    #[tokio::test]
    async fn incompatible_hello_receives_version_refusal() {
        let dir = tempfile::tempdir().unwrap();
        let (handle, _events) = Server::start(ServerConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            dir: dir.path().to_path_buf(),
            host: "desk".into(),
            clock: Arc::new(crate::SystemClock),
        })
        .await
        .unwrap();
        let addr = handle.local_addr();
        let fp = handle.fingerprint();

        for opening in [
            Message::Text(r#"{"kind":"pair","version":3}"#.into()),
            Message::Binary(Bytes::from_static(b"\xff\xfe\xfd")),
        ] {
            let tcp = TcpStream::connect(addr).await.unwrap();
            let pinned = crate::tls::Pinned::expecting(fp);
            let name = tokio_rustls::rustls::pki_types::ServerName::try_from(
                crate::tls::SERVER_NAME,
            )
            .unwrap();
            let tls = tokio_rustls::TlsConnector::from(pinned.client_config())
                .connect(name, tcp)
                .await
                .unwrap();
            let (mut ws, _) =
                tokio_tungstenite::client_async("wss://heiko.local/", tls)
                    .await
                    .unwrap();
            ws.send(opening).await.unwrap();
            let Some(Ok(Message::Binary(reply))) = ws.next().await else {
                panic!("expected binary Refusal::Version frame");
            };
            let answer: Answer = wire::decode(&reply).unwrap();
            assert_eq!(
                answer,
                Answer::Refused {
                    reason: Refusal::Version { speaks: VERSION }
                }
            );
        }
    }
}
