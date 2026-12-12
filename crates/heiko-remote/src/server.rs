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
    collections::HashMap,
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
use heiko_crdt::dot::{Dot, ReplicaId};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{
        OwnedSemaphorePermit,
        Semaphore,
        mpsc::{self, UnboundedReceiver, UnboundedSender},
        oneshot,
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

use crate::{
    clock::Clock,
    devices::{Device, Devices, DevicesError, DevicesFile},
    pairing::{Address, Fingerprint, PairingCode},
    server_core::{
        ClientReplyError,
        ClientReplyTarget,
        CommitUpDecision,
        HelloDecision,
        ServerAction,
        ServerCore,
    },
    tls::{Identity, TlsError},
    wire::{self, Answer, Hello, Payload, Refusal, Up, VERSION, ws_config},
};
pub use crate::{
    feed::REPLAY,
    server_core::{ConnId, ServerEvent},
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
            core: ServerCore::new(config.host.clone()),
            outs: HashMap::new(),
            devices: devices.clone(),
            events: events.clone(),
            next_transfer_id: 1,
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

    /// Captures the authenticated connection that requested a service reply.
    pub async fn client_reply_target(
        &self,
        conn: ConnId,
        device: &str,
    ) -> Result<ClientReplyTarget, ClientReplyError> {
        let (result, reply) = oneshot::channel();
        self.command(Command::ClientReplyTarget {
            conn,
            device: device.to_owned(),
            result,
        });
        reply.await.map_err(|_| ClientReplyError::Unavailable)?
    }

    /// Queues a private reply on the original connection if it is still
    /// authorized. A successful enqueue does not acknowledge reception.
    pub async fn send_client_reply(
        &self,
        target: ClientReplyTarget,
        correlation: u64,
        body: Payload,
    ) -> Result<(), ClientReplyError> {
        ClientReplyError::check_size(body.len())?;
        let (result, reply) = oneshot::channel();
        self.command(Command::ClientReply {
            target,
            correlation,
            body,
            result,
        });
        reply.await.map_err(|_| ClientReplyError::Unavailable)?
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

    /// Returns the durably persisted executed-intent frontier for `device_id`,
    /// scoped strictly to that device's replica.
    pub fn executed_for_device(
        &self,
        device_id: &str,
    ) -> heiko_crdt::dot::DotContext {
        self.inner.devices.executed_for_device(device_id)
    }

    /// Canonical CBOR encoding of [`Self::executed_for_device`], for plugin
    /// boundaries that carry opaque bytes without depending on `heiko-crdt`.
    pub fn executed_cbor_for_device(&self, device_id: &str) -> Option<Vec<u8>> {
        let ctx = self.executed_for_device(device_id);
        heiko_crdt::canonical::encode(&ctx).ok()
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
    ClientReplyTarget {
        conn: ConnId,
        device: String,
        result: oneshot::Sender<Result<ClientReplyTarget, ClientReplyError>>,
    },
    ClientReply {
        target: ClientReplyTarget,
        correlation: u64,
        body: Payload,
        result: oneshot::Sender<Result<(), ClientReplyError>>,
    },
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
    ClientUp {
        conn: ConnId,
        id: Option<u64>,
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

struct State {
    core: ServerCore,
    outs: HashMap<ConnId, mpsc::Sender<Out>>,
    devices: Arc<DevicesFile>,
    events: UnboundedSender<ServerEvent>,
    next_transfer_id: u64,
}

impl State {
    async fn run(mut self, mut commands: UnboundedReceiver<Command>) {
        while let Some(command) = commands.recv().await {
            match command {
                Command::Broadcast(body) => self.broadcast(body),
                Command::Transient(body) => {
                    let actions = self.core.transient(body);
                    self.dispatch(actions);
                }
                Command::TransientTo(device, body) => {
                    let actions = self.core.transient_to(&device, body);
                    self.dispatch(actions);
                }
                Command::ClientReplyTarget {
                    conn,
                    device,
                    result,
                } => {
                    let target = self.core.client_reply_target(
                        conn,
                        &device,
                        &self.devices.lock(),
                    );
                    let _ = result.send(target);
                }
                Command::ClientReply {
                    target,
                    correlation,
                    body,
                    result,
                } => {
                    let _ = result.send(self.client_reply(
                        &target,
                        correlation,
                        body,
                    ));
                }
                Command::Snapshot(conn, bodies) => self.snapshot(conn, bodies),
                Command::Revoked(id) => {
                    let actions = self.core.revoked(&id);
                    self.dispatch(actions);
                }
                Command::Stop => break,
                Command::Hello { conn, hello, out } => {
                    self.hello(conn, hello, out).await;
                }
                Command::Up { conn, id, body } => {
                    let actions = {
                        let devices = self.devices.lock();
                        self.core.up(conn, id, body, &devices)
                    };
                    self.dispatch(actions);
                }
                Command::CommitUp { dot, ok } => self.commit_up(dot, ok).await,
                Command::Ephemeral { conn, body } => {
                    let actions = {
                        let devices = self.devices.lock();
                        self.core.ephemeral(conn, body, &devices)
                    };
                    self.dispatch(actions);
                }
                Command::ClientUp { conn, id, body } => {
                    let actions = {
                        let devices = self.devices.lock();
                        self.core.client_up(conn, id, body, &devices)
                    };
                    self.dispatch(actions);
                }
                Command::Closed(conn) => self.leave(conn),
            }
        }
        // Dropping the connections' senders closes them; the listener
        // sees the commands closed and stops.
    }

    fn client_reply(
        &self,
        target: &ClientReplyTarget,
        correlation: u64,
        body: Payload,
    ) -> Result<(), ClientReplyError> {
        // Membership is held through the queue's acceptance, including
        // revocations whose close command has yet to reach the server.
        let devices = self.devices.lock();
        let (conn, down) =
            self.core
                .client_reply(target, correlation, body, &devices)?;
        let frame = try_to_frame(&down).ok_or(ClientReplyError::Unavailable)?;
        self.outs
            .get(&conn)
            .ok_or(ClientReplyError::Unavailable)?
            .try_send(Out::Frame(frame))
            .map_err(|_| ClientReplyError::Unavailable)
    }

    fn leave(&mut self, conn: ConnId) {
        self.outs.remove(&conn);
        let actions = self.core.leave(conn);
        self.dispatch(actions);
    }

    fn broadcast(&mut self, body: Payload) {
        let actions = self.core.broadcast(body);
        self.dispatch(actions);
    }

    fn snapshot(&mut self, conn: ConnId, bodies: Vec<Payload>) {
        let actions = self.core.snapshot(conn, bodies);
        self.dispatch(actions);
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
        let mut pending = {
            let mut devices = self.devices.lock();
            match self.core.begin_hello(id, hello, &mut devices) {
                HelloDecision::Refuse(refusal) => {
                    return refuse(&out, refusal);
                }
                HelloDecision::Persist(pending) => pending,
            }
        };
        let undo = pending.take_undo().expect("begin_hello provides undo");
        let saved = self.devices.save_or_undo(undo).await.is_ok();
        let actions = {
            let devices = self.devices.lock();
            self.core.finish_hello(*pending, saved, &devices)
        };
        self.outs.insert(id, out);
        self.dispatch(actions);
        if !self.core.has_conn(id) {
            self.outs.remove(&id);
        }
    }

    async fn commit_up(&mut self, dot: Dot, ok: bool) {
        let decision = {
            let mut devices = self.devices.lock();
            self.core.begin_commit_up(dot, ok, &mut devices)
        };
        let actions = match decision {
            CommitUpDecision::Done(actions) => actions,
            CommitUpDecision::Persist(mut pending) => {
                let undo =
                    pending.take_undo().expect("begin_commit_up provides undo");
                let saved = self.devices.save_or_undo(undo).await.is_ok();
                self.core.finish_commit_up(pending, saved)
            }
        };
        self.dispatch(actions);
    }

    fn dispatch(&mut self, actions: Vec<ServerAction>) {
        for action in actions {
            match action {
                ServerAction::Welcome { conn, answer } => {
                    let Some(frame) = try_to_frame(&answer) else {
                        if let Some(out) = self.outs.remove(&conn) {
                            close(&out);
                        }
                        self.leave(conn);
                        continue;
                    };
                    let failed = self.outs.get(&conn).is_none_or(|out| {
                        out.try_send(Out::Welcome(frame)).is_err()
                    });
                    if failed {
                        self.leave(conn);
                    }
                }
                ServerAction::Refuse { conn, reason } => {
                    if let Some(out) = self.outs.remove(&conn) {
                        refuse(&out, reason);
                    }
                }
                ServerAction::Send { conn, down } => {
                    let Some(frames) =
                        try_to_down_frames(&down, &mut self.next_transfer_id)
                    else {
                        // Frame could not be encoded within transfer limits:
                        // close the connection rather than silently skipping
                        // a snapshot or numbered frame.
                        if let Some(out) = self.outs.remove(&conn) {
                            close(&out);
                        }
                        self.leave(conn);
                        continue;
                    };
                    let msg = if frames.len() == 1 {
                        Out::Frame(frames.into_iter().next().expect("len == 1"))
                    } else {
                        Out::Frames(frames)
                    };
                    let failed = self
                        .outs
                        .get(&conn)
                        .is_some_and(|out| out.try_send(msg).is_err());
                    if failed {
                        self.leave(conn);
                    }
                }
                ServerAction::SendMany { conns, down } => {
                    if conns.is_empty() {
                        continue;
                    }
                    let Some(frames) =
                        try_to_down_frames(&down, &mut self.next_transfer_id)
                    else {
                        // Oversized numbered update cannot be delivered;
                        // close affected connections so they resnapshot cleanly
                        // instead of skipping a sequence number.
                        if down.seq().is_some() {
                            for conn in conns {
                                if let Some(out) = self.outs.remove(&conn) {
                                    close(&out);
                                }
                                self.leave(conn);
                            }
                        }
                        continue;
                    };
                    let single = (frames.len() == 1).then(|| frames[0].clone());
                    let mut stalled = Vec::new();
                    for conn in conns {
                        let msg = match &single {
                            Some(frame) => Out::Frame(frame.clone()),
                            None => Out::Frames(frames.clone()),
                        };
                        if let Some(out) = self.outs.get(&conn)
                            && out.try_send(msg).is_err()
                        {
                            stalled.push(conn);
                        }
                    }
                    for conn in stalled {
                        self.leave(conn);
                    }
                }
                ServerAction::SendBatch { conn, downs } => {
                    if !self.core.has_conn(conn) {
                        continue;
                    }
                    let mut frames = Vec::with_capacity(downs.len());
                    let mut encode_failed = false;
                    for down in &downs {
                        let Some(encoded) = try_to_down_frames(
                            down,
                            &mut self.next_transfer_id,
                        ) else {
                            encode_failed = true;
                            break;
                        };
                        frames.extend(encoded);
                    }
                    if encode_failed {
                        if let Some(out) = self.outs.remove(&conn) {
                            close(&out);
                        }
                        self.leave(conn);
                        continue;
                    }
                    let failed = self.outs.get(&conn).is_none_or(|out| {
                        out.try_send(Out::Frames(frames)).is_err()
                    });
                    if failed {
                        self.leave(conn);
                    }
                }
                ServerAction::Close { conn } => {
                    if let Some(out) = self.outs.remove(&conn) {
                        close(&out);
                    }
                }
                ServerAction::Event(ServerEvent::NeedSnapshot {
                    conn,
                    device,
                }) => {
                    if self.core.has_conn(conn) {
                        let _ = self
                            .events
                            .send(ServerEvent::NeedSnapshot { conn, device });
                    }
                }
                ServerAction::Event(event) => {
                    let _ = self.events.send(event);
                }
            }
        }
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

fn try_to_down_frames(
    down: &wire::Down,
    next_transfer_id: &mut u64,
) -> Option<Vec<Bytes>> {
    match wire::encode_down_frames(down, next_transfer_id) {
        Ok(frames) => Some(frames.into_iter().map(Bytes::from).collect()),
        Err(error) => {
            eprintln!("heiko-remote: failed to encode Down frame: {error}");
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
                        Ok(Up::Client { id, body }) => {
                            let _ =
                                commands.send(Command::ClientUp { conn, id, body });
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
            core: ServerCore::new("host".into()),
            outs: HashMap::new(),
            devices,
            events: events_tx,
            next_transfer_id: 1,
        };
        // Register a connection whose receiver is never drained (`_rx` held).
        let (tx, _rx) = mpsc::channel(CONN_QUEUE);
        let conn_id = ConnId(1);
        state.core.insert_test_conn(
            conn_id,
            "phone-1".into(),
            ReplicaId::random(),
        );
        state.outs.insert(conn_id, tx);
        // Move `conn_id` past `NeedSnapshot` so broadcasts target it.
        state.snapshot(conn_id, Vec::new());
        // Broadcast more than `CONN_QUEUE` messages; stalled peer must be
        // evicted once its bounded queue fills.
        for i in 0..(CONN_QUEUE + 8) {
            state.broadcast(Payload::encode_wire(&i).unwrap());
        }
        assert!(
            !state.core.has_conn(conn_id),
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
            core: ServerCore::new("host".into()),
            outs: HashMap::new(),
            devices,
            events: events_tx,
            next_transfer_id: 1,
        };
        let (pair_tx, mut pair_rx) = mpsc::channel(CONN_QUEUE);
        state
            .hello(
                ConnId(1),
                Hello::Pair {
                    version: VERSION,
                    capabilities: Default::default(),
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
                    capabilities: Default::default(),
                    replica,
                    token,
                    last: Some(crate::wire::FeedCursor { feed, seq: 0 }),
                },
                resume_tx,
            )
            .await;

        assert!(
            state.core.has_conn(ConnId(2)),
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
