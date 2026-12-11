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

use crate::wire::{Down, FeedCursor, MAX_REASSEMBLED_DOWN, Payload};

/// How many messages the host keeps for phones that come back.
pub const REPLAY: usize = 4096;

/// RAM cap on buffered replay payload bytes (32 MiB) so large
/// `History`/`Catalog` payloads cannot grow host memory unboundedly.
pub const MAX_REPLAY_BYTES: usize = 32 * 1024 * 1024;

/// What a phone that joins gets.
#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// The last messages, oldest first: `(seq, body)`.
    buffer: VecDeque<(u64, Payload)>,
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
        FeedCursor { feed: self.id, seq }
    }

    /// Numbers `body`; returns it, and the connections to send it to.
    ///
    /// If `body` exceeds the maximum transferable frame size
    /// ([`MAX_REASSEMBLED_DOWN`]), the replay buffer is cleared so a single
    /// oversized entry can never permanently poison replay for resuming
    /// phones (they cleanly fall back to a fresh snapshot).
    pub fn broadcast(&mut self, body: Payload) -> (Down, Vec<C>) {
        self.seq += 1;
        let len = body.len();
        if len > MAX_REASSEMBLED_DOWN {
            self.buffer.clear();
            self.buffered_bytes = 0;
        } else {
            self.buffer.push_back((self.seq, body.clone()));
            self.buffered_bytes = self.buffered_bytes.saturating_add(len);
            while self.buffer.len() > self.keep
                || (self.buffer.len() > 1
                    && self.buffered_bytes > self.max_bytes)
            {
                if let Some((_, dropped)) = self.buffer.pop_front() {
                    self.buffered_bytes =
                        self.buffered_bytes.saturating_sub(dropped.len());
                }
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
    pub fn transient(&self, body: Payload) -> (Down, Vec<C>) {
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
    pub fn snapshot(&mut self, conn: C, bodies: Vec<Payload>) -> Option<Down> {
        *self.conns.get_mut(&conn)? = true;
        Some(Down::Snapshot {
            seq: self.seq,
            bodies,
        })
    }

    pub fn leave(&mut self, conn: C) {
        self.conns.remove(&conn);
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
                .filter(|(seq, _)| *seq > last)
                .map(|(seq, body)| Down::Message {
                    seq: *seq,
                    body: body.clone(),
                })
                .collect()
        })
    }
}
