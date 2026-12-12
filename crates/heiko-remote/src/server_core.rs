//! Pure sans-I/O protocol state machine for the host side of `heiko-remote`
//! (ADR 0072, issue #62).
//!
//! [`ServerCore`] owns the feed, connected-phone registry, in-flight durable
//! requests, and ordered per-connection `Down::Ack` queues without touching
//! Tokio sockets, TLS, or the filesystem. [`crate::server`] drives it as a
//! thin async I/O shell, while tests and state-machine models drive it
//! directly in memory.

use std::collections::{HashMap, VecDeque};

use heiko_crdt::dot::{Dot, DotContext, ReplicaId};

use crate::{
    devices::{Device, Devices, Undo},
    feed::{Feed, Joined},
    wire::{
        Answer,
        Capabilities,
        ClientServices,
        Down,
        FeedCursor,
        Hello,
        MAX_CLIENT_REPLY,
        Payload,
        Refusal,
        VERSION,
    },
};

/// One phone's connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConnId(pub u64);

impl ConnId {
    pub const fn new(id: u64) -> Self {
        Self(id)
    }
}

/// The specific authenticated connection that may receive a private reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientReplyTarget {
    conn: ConnId,
    device: String,
    incarnation: ReplicaId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ClientReplyError {
    #[error("the requesting connection is unavailable")]
    Unavailable,
    #[error("private reply exceeds {limit} bytes ({size} supplied)")]
    TooLarge { size: usize, limit: usize },
}

impl ClientReplyError {
    pub(crate) fn check_size(size: usize) -> Result<(), Self> {
        if size > MAX_CLIENT_REPLY {
            return Err(Self::TooLarge {
                size,
                limit: MAX_CLIENT_REPLY,
            });
        }
        Ok(())
    }
}

/// What the host application is told.
#[derive(Debug, Clone, PartialEq)]
pub enum ServerEvent {
    /// A phone needs everything: answer with [`crate::ServerHandle::snapshot`]
    /// or [`ServerCore::snapshot`]. Messages broadcast before that are in the
    /// snapshot, and reach it no other way.
    NeedSnapshot { conn: ConnId, device: Device },
    /// A phone sent this.
    ///
    /// For durable outbox requests (`dot: Some(dot)`), the server does not
    /// record `dot` as executed in `phones.cbor` or send `Down::Ack` until
    /// the app confirms durability via [`crate::ServerHandle::ack_up`] /
    /// [`ServerCore::begin_commit_up`] (or rejects via `reject_up` / `ok: false`).
    /// Ephemeral read-only RPCs carry `dot: None` and need no confirmation.
    Up {
        conn: ConnId,
        dot: Option<Dot>,
        device: Device,
        body: Payload,
        /// Present only for traffic classified at the authenticated wire seam.
        client: Option<ClientReplyTarget>,
    },
    /// A phone paired, connected, was renamed or revoked.
    DevicesChanged(Vec<Device>),
    /// The phone `device` (its id) has no connection left: it closed, or
    /// was revoked. What the app keeps for it while it is there can go.
    Left { device: String },
}

/// Outbound wire or application effect produced by [`ServerCore`].
#[derive(Debug, Clone, PartialEq)]
pub enum ServerAction {
    /// Opening `Answer::Welcome`: transitions `conn` out of the pre-auth
    /// handshake phase.
    Welcome { conn: ConnId, answer: Answer },
    /// Opening `Answer::Refused`: sent before closing `conn`.
    Refuse { conn: ConnId, reason: Refusal },
    /// Single `Down` frame to send on `conn`.
    Send { conn: ConnId, down: Down },
    /// Single `Down` frame to send to every connection in `conns`.
    SendMany { conns: Vec<ConnId>, down: Down },
    /// Batched missed `Down` frames replayed on reconnect to `conn`.
    SendBatch { conn: ConnId, downs: Vec<Down> },
    /// Close `conn`.
    Close { conn: ConnId },
    /// Event to deliver to the host application.
    Event(ServerEvent),
}

/// In-memory handshake state awaiting `phones.cbor` persistence before
/// welcoming the phone.
#[derive(Debug)]
pub struct PendingHello {
    conn: ConnId,
    host_id: ReplicaId,
    device: Device,
    replica: ReplicaId,
    token: Option<String>,
    last: Option<FeedCursor>,
    executed: DotContext,
    client_services: Option<ClientServices>,
    undo: Option<Undo>,
}

impl PendingHello {
    /// The connection waiting to be welcomed.
    pub fn conn(&self) -> ConnId {
        self.conn
    }

    /// Takes the [`Undo`] token so the caller can persist `devices` and roll
    /// back on failure.
    pub fn take_undo(&mut self) -> Option<Undo> {
        self.undo.take()
    }
}

/// Result of [`ServerCore::begin_hello`].
#[derive(Debug)]
pub enum HelloDecision {
    /// Handshake rejected immediately (no persistence needed).
    Refuse(Refusal),
    /// `devices` was mutated in memory; persist `devices` (rolling back with
    /// [`PendingHello::take_undo`] on failure) and then call
    /// [`ServerCore::finish_hello`].
    Persist(Box<PendingHello>),
}

/// In-memory `CommitUp` state awaiting `phones.cbor` persistence before
/// flushing ordered `Down::Ack` frames.
#[derive(Debug)]
pub struct PendingCommit {
    dot: Dot,
    conns: Vec<ConnId>,
    undo: Option<Undo>,
}

impl PendingCommit {
    /// The durable request dot being committed.
    pub fn dot(&self) -> Dot {
        self.dot
    }

    /// Takes the [`Undo`] token so the caller can persist `devices` and roll
    /// back on failure.
    pub fn take_undo(&mut self) -> Option<Undo> {
        self.undo.take()
    }
}

/// Result of [`ServerCore::begin_commit_up`].
#[derive(Debug)]
pub enum CommitUpDecision {
    /// No persistence needed (`dot` not in flight, rejected, or already
    /// recorded). Contains any resulting actions.
    Done(Vec<ServerAction>),
    /// `dot` was newly recorded in `devices`; persist `devices` (rolling back
    /// with [`PendingCommit::take_undo`] on failure) and then call
    /// [`ServerCore::finish_commit_up`].
    Persist(PendingCommit),
}

struct CoreConn {
    client_services: Option<ClientServices>,
    device: String,
    incarnation: ReplicaId,
    replica: ReplicaId,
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

/// Pure sans-I/O protocol state machine for the computer's side of
/// `heiko-remote`.
pub struct ServerCore {
    /// The messages sent, and which connections take new ones.
    feed: Feed<ConnId>,
    conns: HashMap<ConnId, CoreConn>,
    /// Durable intents dispatched to the app and awaiting `CommitUp`.
    in_flight: HashMap<Dot, InFlight>,
    host: String,
}

impl ServerCore {
    /// Creates a new [`ServerCore`] with a fresh random feed id and default
    /// replay capacity.
    pub fn new(host: String) -> Self {
        Self::with_feed(host, Feed::new(0))
    }

    /// Creates a new [`ServerCore`] with an explicit [`Feed`] (for tests
    /// configuring small replay capacities).
    pub fn with_feed(host: String, feed: Feed<ConnId>) -> Self {
        Self {
            feed,
            conns: HashMap::new(),
            in_flight: HashMap::new(),
            host,
        }
    }

    /// Unique identifier for this server run's feed.
    pub fn feed_id(&self) -> ReplicaId {
        self.feed.id()
    }

    /// Current sequence number of this server run's feed.
    pub fn feed_seq(&self) -> u64 {
        self.feed.seq()
    }

    /// Whether `conn` is currently registered as an authenticated connection.
    pub fn has_conn(&self, conn: ConnId) -> bool {
        self.conns.contains_key(&conn)
    }

    pub fn client_services(&self, conn: ConnId) -> Option<ClientServices> {
        self.conns.get(&conn)?.client_services
    }

    pub fn client_reply_target(
        &self,
        conn: ConnId,
        device: &str,
        devices: &Devices,
    ) -> Result<ClientReplyTarget, ClientReplyError> {
        let entry =
            self.conns.get(&conn).ok_or(ClientReplyError::Unavailable)?;
        if entry.client_services != Some(ClientServices::V1)
            || entry.device != device
            || devices.device(device).is_none()
        {
            return Err(ClientReplyError::Unavailable);
        }
        Ok(ClientReplyTarget {
            conn,
            device: entry.device.clone(),
            incarnation: entry.incarnation,
        })
    }

    /// Frames the reply without adding it to feed history or a snapshot.
    pub fn client_reply(
        &self,
        target: &ClientReplyTarget,
        correlation: u64,
        body: Payload,
        devices: &Devices,
    ) -> Result<(ConnId, Down), ClientReplyError> {
        ClientReplyError::check_size(body.len())?;
        let current =
            self.client_reply_target(target.conn, &target.device, devices)?;
        if current.incarnation != target.incarnation {
            return Err(ClientReplyError::Unavailable);
        }
        Ok((target.conn, Down::ClientReply { correlation, body }))
    }

    /// Registers a connection directly into the feed and connection table
    /// (for unit tests exercising eviction or queue pressure).
    #[cfg(test)]
    pub(crate) fn insert_test_conn(
        &mut self,
        conn: ConnId,
        device: String,
        replica: ReplicaId,
    ) {
        self.feed.join(conn, None);
        self.conns.insert(
            conn,
            CoreConn {
                device,
                replica,
                incarnation: ReplicaId::random(),
                client_services: None,
                pending_acks: VecDeque::new(),
            },
        );
    }

    /// Numbers `body` and broadcasts it to all live connections taking messages.
    pub fn broadcast(&mut self, body: Payload) -> Vec<ServerAction> {
        let (down, conns) = self.feed.broadcast(body);
        if conns.is_empty() {
            Vec::new()
        } else {
            vec![ServerAction::SendMany { conns, down }]
        }
    }

    /// Sends an unnumbered transient frame to all live connections.
    pub fn transient(&self, body: Payload) -> Vec<ServerAction> {
        let (down, conns) = self.feed.transient(body);
        if conns.is_empty() {
            Vec::new()
        } else {
            vec![ServerAction::SendMany { conns, down }]
        }
    }

    /// Sends an unnumbered transient frame only to connections belonging to
    /// `device`.
    pub fn transient_to(
        &self,
        device: &str,
        body: Payload,
    ) -> Vec<ServerAction> {
        let (down, to) = self.feed.transient(body);
        let conns: Vec<ConnId> = to
            .into_iter()
            .filter(|id| {
                self.conns.get(id).is_some_and(|conn| conn.device == device)
            })
            .collect();
        if conns.is_empty() {
            Vec::new()
        } else {
            vec![ServerAction::SendMany { conns, down }]
        }
    }

    /// Answers a [`ServerEvent::NeedSnapshot`] for `conn`.
    pub fn snapshot(
        &mut self,
        conn: ConnId,
        bodies: Vec<Payload>,
    ) -> Vec<ServerAction> {
        if !self.conns.contains_key(&conn) {
            return Vec::new();
        }
        let Some(down) = self.feed.snapshot(conn, bodies) else {
            return Vec::new();
        };
        vec![ServerAction::Send { conn, down }]
    }

    /// Closes every connection belonging to revoked device `device_id` and
    /// emits [`ServerEvent::Left`] if at least one connection was cut.
    pub fn revoked(&mut self, device_id: &str) -> Vec<ServerAction> {
        let mut actions = Vec::new();
        let mut cut_conns = Vec::new();
        self.conns.retain(|conn_id, conn| {
            let keep = conn.device != device_id;
            if !keep {
                cut_conns.push(*conn_id);
            }
            keep
        });
        for conn_id in &cut_conns {
            self.feed.leave(*conn_id);
            for flight in self.in_flight.values_mut() {
                flight.conns.retain(|c| c != conn_id);
            }
            actions.push(ServerAction::Close { conn: *conn_id });
        }
        if !cut_conns.is_empty() {
            actions.push(ServerAction::Event(ServerEvent::Left {
                device: device_id.to_owned(),
            }));
        }
        actions
    }

    /// Connection `conn` is gone: nothing more is sent on it or taken from it.
    pub fn leave(&mut self, conn: ConnId) -> Vec<ServerAction> {
        self.feed.leave(conn);
        for flight in self.in_flight.values_mut() {
            flight.conns.retain(|c| *c != conn);
        }
        let Some(closed) = self.conns.remove(&conn) else {
            return Vec::new();
        };
        // A phone that came back on a new connection before its old one
        // closed is still there.
        if !self
            .conns
            .values()
            .any(|other| other.device == closed.device)
        {
            vec![ServerAction::Event(ServerEvent::Left {
                device: closed.device,
            })]
        } else {
            Vec::new()
        }
    }

    /// Phase 1 of handshake admission: validates protocol version and admits
    /// pairing or resume against `devices`.
    pub fn begin_hello(
        &self,
        conn: ConnId,
        hello: Hello,
        devices: &mut Devices,
    ) -> HelloDecision {
        if hello.version() != VERSION {
            return HelloDecision::Refuse(Refusal::Version { speaks: VERSION });
        }
        let host_id = devices.host_id();
        let client_services =
            Capabilities::offer().common_services(hello.capabilities());
        let (device, replica, token, last, undo) = match hello {
            Hello::Pair {
                replica,
                secret,
                name,
                ..
            } => match devices.pair(&secret, &name, replica) {
                Ok((device, token, undo)) => {
                    (device, replica, Some(token), None, undo)
                }
                Err(refusal) => return HelloDecision::Refuse(refusal),
            },
            Hello::Resume {
                replica,
                token,
                last,
                ..
            } => match devices.resume(&token, replica) {
                Some((device, undo)) => (device, replica, None, last, undo),
                None => return HelloDecision::Refuse(Refusal::UnknownToken),
            },
        };
        let executed = devices.executed_for(replica);
        HelloDecision::Persist(Box::new(PendingHello {
            conn,
            host_id,
            device,
            replica,
            token,
            last,
            executed,
            client_services,
            undo: Some(undo),
        }))
    }

    /// Phase 2 of handshake admission after `devices` persistence finishes.
    pub fn finish_hello(
        &mut self,
        pending: PendingHello,
        saved: bool,
        devices: &Devices,
    ) -> Vec<ServerAction> {
        let conn = pending.conn;
        if !saved {
            return vec![ServerAction::Close { conn }];
        }
        // Re-check device membership after awaiting persistence in case
        // `revoke` removed this device concurrently, and read a fresh device
        // list for `DevicesChanged`.
        if devices.device(&pending.device.id).is_none() {
            return vec![ServerAction::Refuse {
                conn,
                reason: Refusal::UnknownToken,
            }];
        }
        let list = devices.list();
        let joined = self.feed.join(conn, pending.last);
        let answer = Answer::Welcome {
            version: VERSION,
            capabilities: Capabilities::from_services(pending.client_services),
            host_id: pending.host_id,
            host: self.host.clone(),
            device: pending.device.id.clone(),
            token: pending.token,
            feed: self.feed.id(),
            resumed: matches!(joined, Joined::Replay(_)),
            executed: pending.executed,
        };
        let mut actions = vec![ServerAction::Welcome { conn, answer }];
        if let Joined::Replay(missed) = &joined
            && !missed.is_empty()
        {
            actions.push(ServerAction::SendBatch {
                conn,
                downs: missed.clone(),
            });
        }
        self.conns.insert(
            conn,
            CoreConn {
                device: pending.device.id.clone(),
                replica: pending.replica,
                incarnation: ReplicaId::random(),
                client_services: pending.client_services,
                pending_acks: VecDeque::new(),
            },
        );
        actions.push(ServerAction::Event(ServerEvent::DevicesChanged(list)));
        if joined == Joined::NeedSnapshot {
            actions.push(ServerAction::Event(ServerEvent::NeedSnapshot {
                conn,
                device: pending.device,
            }));
        }
        actions
    }

    /// A phone's durable request: dispatched once per `(replica, up)` dot,
    /// however often it comes (even across restarts and re-pairings), and
    /// recorded in `phones.cbor` + answered with `Down::Ack` only after the
    /// host confirms the change is recoverable ([`Self::begin_commit_up`]).
    /// One from a revoked phone is neither.
    pub fn up(
        &mut self,
        conn: ConnId,
        up: u64,
        body: Payload,
        devices: &Devices,
    ) -> Vec<ServerAction> {
        self.up_with(conn, up, body, devices, None)
    }

    pub fn client_up(
        &mut self,
        conn: ConnId,
        up: Option<u64>,
        body: Payload,
        devices: &Devices,
    ) -> Vec<ServerAction> {
        let Some(entry) = self.conns.get(&conn) else {
            return Vec::new();
        };
        let Ok(target) = self.client_reply_target(conn, &entry.device, devices)
        else {
            return Vec::new();
        };
        match up {
            Some(id) => self.up_with(conn, id, body, devices, Some(target)),
            None => self.ephemeral_with(conn, body, devices, Some(target)),
        }
    }

    fn up_with(
        &mut self,
        conn: ConnId,
        up: u64,
        body: Payload,
        devices: &Devices,
        client: Option<ClientReplyTarget>,
    ) -> Vec<ServerAction> {
        let Some(CoreConn {
            device: id,
            replica,
            ..
        }) = self.conns.get(&conn)
        else {
            return Vec::new();
        };
        let (id, replica) = (id.clone(), *replica);
        let dot = Dot::new(replica, up);
        // Revoked since it connected, its connection about to close: not
        // answered, so the phone keeps it rather than lose it.
        let Some(device) = devices.device(&id) else {
            return Vec::new();
        };
        if devices.is_executed(dot) {
            self.enqueue_ack(conn, up, true);
            return self.flush_acks(conn);
        }
        self.enqueue_ack(conn, up, false);
        if let Some(flight) = self.in_flight.get_mut(&dot) {
            if !flight.conns.contains(&conn) {
                flight.conns.push(conn);
            }
            return Vec::new();
        }
        self.in_flight.insert(dot, InFlight { conns: vec![conn] });
        vec![ServerAction::Event(ServerEvent::Up {
            conn,
            dot: Some(dot),
            device,
            body,
            client,
        })]
    }

    /// Phase 1 of durable `CommitUp`: either rejects and closes waiting
    /// connections, or records `dot` in `devices` for persistence.
    pub fn begin_commit_up(
        &mut self,
        dot: Dot,
        ok: bool,
        devices: &mut Devices,
    ) -> CommitUpDecision {
        let Some(flight) = self.in_flight.remove(&dot) else {
            return CommitUpDecision::Done(Vec::new());
        };
        if !ok {
            let actions = self.close_and_leave_all(flight.conns);
            return CommitUpDecision::Done(actions);
        }
        let newly_recorded = devices.record_executed(dot);
        if newly_recorded {
            CommitUpDecision::Persist(PendingCommit {
                dot,
                conns: flight.conns,
                undo: Some(Undo::take(dot)),
            })
        } else {
            let actions = self.mark_committed_and_flush(dot, flight.conns);
            CommitUpDecision::Done(actions)
        }
    }

    /// Phase 2 of durable `CommitUp` after `devices` persistence finishes.
    pub fn finish_commit_up(
        &mut self,
        pending: PendingCommit,
        saved: bool,
    ) -> Vec<ServerAction> {
        if !saved {
            // Not saved: not taken after all, and not answered. Nothing
            // after it on this connection is answered either: the connection
            // closes, and the phone sends them all again, in order, on its
            // next.
            return self.close_and_leave_all(pending.conns);
        }
        self.mark_committed_and_flush(pending.dot, pending.conns)
    }

    /// An ephemeral read-only phone RPC: forwarded immediately to the app
    /// without mutating `ExecutedIntents` or persisting `phones.cbor`.
    pub fn ephemeral(
        &self,
        conn: ConnId,
        body: Payload,
        devices: &Devices,
    ) -> Vec<ServerAction> {
        self.ephemeral_with(conn, body, devices, None)
    }

    fn ephemeral_with(
        &self,
        conn: ConnId,
        body: Payload,
        devices: &Devices,
        client: Option<ClientReplyTarget>,
    ) -> Vec<ServerAction> {
        let Some(CoreConn { device: id, .. }) = self.conns.get(&conn) else {
            return Vec::new();
        };
        let Some(device) = devices.device(id) else {
            return Vec::new();
        };
        vec![ServerAction::Event(ServerEvent::Up {
            conn,
            dot: None,
            device,
            body,
            client,
        })]
    }

    fn close_and_leave_all(&mut self, conns: Vec<ConnId>) -> Vec<ServerAction> {
        let mut actions = Vec::new();
        for conn in conns {
            if self.conns.contains_key(&conn) {
                actions.push(ServerAction::Close { conn });
            }
            actions.extend(self.leave(conn));
        }
        actions
    }

    fn mark_committed_and_flush(
        &mut self,
        dot: Dot,
        conns: Vec<ConnId>,
    ) -> Vec<ServerAction> {
        let mut actions = Vec::new();
        for conn in conns {
            if let Some(entry) = self.conns.get_mut(&conn) {
                for (up, committed) in &mut entry.pending_acks {
                    if *up == dot.counter {
                        *committed = true;
                    }
                }
            }
            actions.extend(self.flush_acks(conn));
        }
        actions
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

    fn flush_acks(&mut self, conn: ConnId) -> Vec<ServerAction> {
        let Some(entry) = self.conns.get_mut(&conn) else {
            return Vec::new();
        };
        let mut actions = Vec::new();
        while entry
            .pending_acks
            .front()
            .is_some_and(|(_, committed)| *committed)
        {
            if let Some((up, _)) = entry.pending_acks.pop_front() {
                actions.push(ServerAction::Send {
                    conn,
                    down: Down::Ack { up },
                });
            }
        }
        actions
    }
}

#[cfg(test)]
mod capability_tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn client_targeted_reply_rejects_a_recycled_connection_and_pending_revocation()
     {
        let mut devices = Devices::in_memory(Arc::new(crate::SystemClock));
        let mut server = ServerCore::new("desk".to_owned());
        let replica = ReplicaId::from_bytes([1; 16]);
        let secret = devices.open_secret();
        let conn = ConnId(1);
        let HelloDecision::Persist(paired) = server.begin_hello(
            conn,
            Hello::Pair {
                version: VERSION,
                replica,
                capabilities: Capabilities::offer(),
                secret: secret.as_str().to_owned(),
                name: "phone".to_owned(),
            },
            &mut devices,
        ) else {
            panic!("expected to pair");
        };
        let actions = server.finish_hello(*paired, true, &devices);
        let ServerAction::Welcome {
            answer:
                Answer::Welcome {
                    device,
                    token: Some(token),
                    ..
                },
            ..
        } = &actions[0]
        else {
            panic!("expected a paired connection");
        };
        let target =
            server.client_reply_target(conn, device, &devices).unwrap();
        let seq = server.feed_seq();
        let bytes = Payload::from(vec![1]);
        assert_eq!(
            server.client_reply(&target, 5, bytes.clone(), &devices),
            Ok((
                conn,
                Down::ClientReply {
                    correlation: 5,
                    body: bytes.clone()
                }
            )),
        );
        server.leave(conn);

        let HelloDecision::Persist(reconnected) = server.begin_hello(
            conn,
            Hello::Resume {
                version: VERSION,
                replica,
                capabilities: Capabilities::offer(),
                token: token.clone(),
                last: None,
            },
            &mut devices,
        ) else {
            panic!("expected to resume");
        };
        server.finish_hello(*reconnected, true, &devices);
        assert_eq!(
            server.client_reply(&target, 5, bytes.clone(), &devices),
            Err(ClientReplyError::Unavailable),
        );
        let current =
            server.client_reply_target(conn, device, &devices).unwrap();
        devices
            .revoke(device)
            .expect("remove device before connection closes");
        assert!(server.has_conn(conn));
        assert_eq!(
            server.client_reply(&current, 6, bytes, &devices),
            Err(ClientReplyError::Unavailable),
        );
        assert_eq!(server.feed_seq(), seq);
    }

    #[test]
    fn client_wire_capability_only_lives_on_an_authenticated_connection() {
        let mut devices = Devices::in_memory(Arc::new(crate::SystemClock));
        let mut server = ServerCore::new("desk".to_owned());
        let replica = ReplicaId::from_bytes([1; 16]);
        let secret = devices.open_secret();
        let conn = ConnId(1);
        let pair = |version| Hello::Pair {
            version,
            replica,
            capabilities: Capabilities::offer(),
            secret: secret.as_str().to_owned(),
            name: "phone".to_owned(),
        };
        assert!(matches!(
            server.begin_hello(conn, pair(VERSION + 1), &mut devices),
            HelloDecision::Refuse(Refusal::Version { speaks: VERSION })
        ));
        assert_eq!(server.client_services(conn), None);
        let HelloDecision::Persist(pending) =
            server.begin_hello(conn, pair(VERSION), &mut devices)
        else {
            panic!("pairing refused")
        };
        assert_eq!(server.client_services(conn), None);
        let joined = server.finish_hello(*pending, true, &devices);
        let ServerAction::Welcome {
            answer:
                Answer::Welcome {
                    capabilities,
                    token: Some(token),
                    ..
                },
            ..
        } = &joined[0]
        else {
            panic!("missing welcome")
        };
        assert_eq!(
            Capabilities::offer().common_services(capabilities),
            Some(ClientServices::V1)
        );
        assert_eq!(server.client_services(conn), Some(ClientServices::V1));
        assert_eq!(server.client_services(ConnId(99)), None);

        server.leave(conn);
        assert_eq!(server.client_services(conn), None);
        assert!(matches!(
            server.begin_hello(
                ConnId(2),
                Hello::Resume {
                    version: VERSION,
                    replica,
                    token: "rejected".to_owned(),
                    last: None,
                    capabilities: Capabilities::offer(),
                },
                &mut devices
            ),
            HelloDecision::Refuse(Refusal::UnknownToken)
        ));

        for (index, offered) in
            [vec![], vec![2], vec![1, 2]].into_iter().enumerate()
        {
            let conn = ConnId(index as u64 + 3);
            let wants = Capabilities {
                client_services: offered,
            };
            let HelloDecision::Persist(pending) = server.begin_hello(
                conn,
                Hello::Resume {
                    version: VERSION,
                    replica,
                    token: token.clone(),
                    last: None,
                    capabilities: wants.clone(),
                },
                &mut devices,
            ) else {
                panic!("reconnect refused")
            };
            let actions = server.finish_hello(*pending, true, &devices);
            let ServerAction::Welcome {
                answer: Answer::Welcome { capabilities, .. },
                ..
            } = &actions[0]
            else {
                panic!("missing welcome")
            };
            let expected = if index == 2 {
                Some(ClientServices::V1)
            } else {
                None
            };
            assert_eq!(wants.common_services(capabilities), expected);
            assert_eq!(server.client_services(conn), expected);
            server.leave(conn);
            assert_eq!(server.client_services(conn), None);
        }
    }
}
