//! The numbered messages every phone gets, with no sockets in it: the
//! server drives a [`Feed`] over the network, and tests drive it in
//! process.
//!
//! Each feed instance is identified by a fresh random [`ReplicaId`] and
//! numbers every message monotonically. The feed keeps the last
//! [`REPLAY`] of them, so a phone that comes back with a [`FeedCursor`]
//! matching this feed's id gets what it missed. A phone that has none,
//! comes from an earlier host run (different feed id), or missed more
//! than the feed kept needs a snapshot: until it has one it takes no
//! messages, since the snapshot holds them.

use std::{
    collections::{HashMap, VecDeque},
    hash::Hash,
};

use heiko_crdt::dot::ReplicaId;
use serde_json::Value;

use crate::wire::{Down, FeedCursor};

/// How many messages the host keeps for phones that come back.
pub const REPLAY: usize = 4096;

/// Approximate RAM cap on buffered replay messages (32 MiB) so large
/// `History`/`Catalog` payloads cannot grow host memory unboundedly.
pub const MAX_REPLAY_BYTES: usize = 32 * 1024 * 1024;

/// What a phone that joins gets.
#[derive(Debug, Clone, PartialEq)]
pub enum Joined {
    /// What it missed, in order (none when it missed nothing). It takes
    /// new messages from now on.
    Replay(Vec<Down>),
    /// Everything: answer with [`Feed::snapshot`].
    NeedSnapshot,
}

/// The messages sent and the phones that take them, by connection `C`.
#[derive(Debug, Clone)]
pub struct Feed<C> {
    /// Unique identifier for this host run's feed.
    id: ReplicaId,
    /// The last message's number.
    seq: u64,
    /// The last messages, oldest first: `(seq, body, approx_bytes)`.
    buffer: VecDeque<(u64, Value, usize)>,
    buffered_bytes: usize,
    /// Connections attached to this feed: `true` once taking live messages
    /// (replayed or snapshotted), `false` while waiting for initial snapshot.
    conns: HashMap<C, bool>,
    keep: usize,
    max_bytes: usize,
}

impl<C: Copy + Eq + Hash> Feed<C> {
    /// A feed whose first message is numbered `after + 1`, keeping
    /// [`REPLAY`] messages up to [`MAX_REPLAY_BYTES`].
    pub fn new(after: u64) -> Self {
        Self::keeping(after, REPLAY)
    }

    /// [`Feed::new`], keeping only `keep` messages.
    pub fn keeping(after: u64, keep: usize) -> Self {
        Self {
            id: ReplicaId::random(),
            seq: after,
            buffer: VecDeque::new(),
            buffered_bytes: 0,
            conns: HashMap::new(),
            keep,
            max_bytes: MAX_REPLAY_BYTES,
        }
    }

    /// Unique identifier for this feed instance.
    pub fn id(&self) -> ReplicaId {
        self.id
    }

    /// The last message's number.
    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// Builds a [`FeedCursor`] for `seq` on this feed.
    pub fn cursor(&self, seq: u64) -> FeedCursor {
        FeedCursor {
            feed: self.id,
            seq,
        }
    }

    /// Numbers `body`; returns it, and the connections to send it to.
    pub fn broadcast(&mut self, body: Value) -> (Down, Vec<C>) {
        self.seq += 1;
        let approx = approx_value_bytes(&body);
        self.buffer.push_back((self.seq, body.clone(), approx));
        self.buffered_bytes = self.buffered_bytes.saturating_add(approx);
        while self.buffer.len() > self.keep
            || (self.buffer.len() > 1 && self.buffered_bytes > self.max_bytes)
        {
            if let Some((_, _, dropped)) = self.buffer.pop_front() {
                self.buffered_bytes =
                    self.buffered_bytes.saturating_sub(dropped);
            }
        }
        let to = self
            .conns
            .iter()
            .filter(|(_, taking)| **taking)
            .map(|(conn, _)| *conn)
            .collect();
        (
            Down::Message {
                seq: self.seq,
                body,
            },
            to,
        )
    }

    /// `body` for the connections taking messages now, unnumbered and
    /// not kept ([`Down::Transient`]).
    pub fn transient(&self, body: Value) -> (Down, Vec<C>) {
        let to = self
            .conns
            .iter()
            .filter(|(_, taking)| **taking)
            .map(|(conn, _)| *conn)
            .collect();
        (Down::Transient { body }, to)
    }

    /// `conn` joins, having had every message up to `last`, if any.
    pub fn join(&mut self, conn: C, last: Option<FeedCursor>) -> Joined {
        let missed = last
            .filter(|cursor| cursor.feed == self.id)
            .and_then(|cursor| self.missed(cursor.seq));
        self.conns.insert(conn, missed.is_some());
        missed.map_or(Joined::NeedSnapshot, Joined::Replay)
    }

    /// Answers [`Joined::NeedSnapshot`] with `bodies`, as of the last
    /// message; `conn` takes new messages from now on. None if `conn`
    /// left.
    pub fn snapshot(&mut self, conn: C, bodies: Vec<Value>) -> Option<Down> {
        *self.conns.get_mut(&conn)? = true;
        Some(Down::Snapshot {
            seq: self.seq,
            bodies,
        })
    }

    pub fn leave(&mut self, conn: C) {
        self.conns.remove(&conn);
    }

    /// The connections, for closing some.
    pub fn conns(&self) -> impl Iterator<Item = C> + '_ {
        self.conns.keys().copied()
    }

    /// The messages after `last`, if the buffer still has them all.
    fn missed(&self, last: u64) -> Option<Vec<Down>> {
        if last == self.seq {
            return Some(Vec::new());
        }
        let oldest = self.buffer.front()?.0;
        (last < self.seq && oldest <= last + 1).then(|| {
            self.buffer
                .iter()
                .filter(|(seq, _, _)| *seq > last)
                .map(|(seq, body, _)| Down::Message {
                    seq: *seq,
                    body: body.clone(),
                })
                .collect()
        })
    }
}

/// Fast allocation-free byte-size estimate of a JSON [`Value`] for enforcing
/// [`MAX_REPLAY_BYTES`] on [`Feed::buffer`].
fn approx_value_bytes(value: &Value) -> usize {
    match value {
        Value::Null | Value::Bool(_) => 8,
        Value::Number(_) => 16,
        Value::String(s) => 24 + s.len(),
        Value::Array(items) => {
            24 + items.iter().map(approx_value_bytes).sum::<usize>()
        }
        Value::Object(map) => {
            32 + map
                .iter()
                .map(|(k, v)| 24 + k.len() + approx_value_bytes(v))
                .sum::<usize>()
        }
    }
}
