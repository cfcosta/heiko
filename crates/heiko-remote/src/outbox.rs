//! What a phone asks of the computer, sent so each request takes effect
//! once, with no sockets in it: the client keeps a durable [`Outbox`]
//! persisted as canonical binary CBOR in `outbox.cbor`, and tests keep
//! one in process.
//!
//! Each phone owns a stable [`ReplicaId`] persisted alongside its
//! strictly monotonic counter (`last`) and pending requests — separate
//! from its pairing credentials/token. Numbers never depend on wall
//! time, so clock rollbacks, app restarts, and re-pairings with the same
//! computer never lose or duplicate requests (ADR 0072).

use std::{collections::VecDeque, io, path::Path};

use heiko_crdt::{
    canonical,
    dot::{Dot, DotContext, ReplicaId},
};
use serde::{Deserialize, Serialize};

use crate::{
    Credentials,
    wire::{Payload, Up},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientScope {
    pub host: ReplicaId,
    pub pairing: String,
}

impl From<&Credentials> for ClientScope {
    fn from(credentials: &Credentials) -> Self {
        Self {
            host: credentials.host_id,
            pairing: credentials.device.clone(),
        }
    }
}

/// File name of the persisted outbox + stable replica identity on a phone.
pub const OUTBOX_FILE: &str = "outbox.cbor";

const FORMAT_VERSION: u32 = 1;

fn format_version() -> u32 {
    FORMAT_VERSION
}

/// The phone's stable identity and requests the computer has not said it
/// took.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Outbox {
    #[serde(default = "format_version")]
    #[n(0)]
    version: u32,
    /// This phone's stable identity, kept across restarts and re-pairings.
    #[n(1)]
    replica: ReplicaId,
    /// The computer (`host_id`) the pending requests belong to, if any.
    #[n(2)]
    target_host: Option<ReplicaId>,
    /// The last request's number (`0` before any request was made).
    #[n(3)]
    last: u64,
    #[n(4)]
    pending: VecDeque<(u64, Payload)>,
}

impl Outbox {
    /// An in-memory outbox whose first request is numbered `after + 1`,
    /// with a fresh random [`ReplicaId`].
    pub fn new(after: u64) -> Self {
        Self {
            last: after,
            ..Self::with_replica(ReplicaId::random())
        }
    }

    /// An empty outbox for `replica`, starting its counter at `1`.
    pub fn with_replica(replica: ReplicaId) -> Self {
        Self {
            version: FORMAT_VERSION,
            replica,
            target_host: None,
            last: 0,
            pending: VecDeque::new(),
        }
    }

    fn validate(&self) -> Result<(), &'static str> {
        if self.version != FORMAT_VERSION {
            return Err("unsupported outbox format");
        }
        let mut previous = 0;
        for (id, _) in &self.pending {
            if *id <= previous || *id > self.last {
                return Err("inconsistent delivery number");
            }
            previous = *id;
        }
        Ok(())
    }

    /// Loads an existing persisted outbox from `dir`, returning `None` if
    /// absent or unreadable (backing up corrupt files to `outbox.cbor.corrupt`).
    pub fn load_existing(dir: &Path) -> Option<Self> {
        let path = dir.join(OUTBOX_FILE);
        let bytes = std::fs::read(&path).ok()?;
        let decoded = canonical::decode::<Self>(&bytes)
            .map_err(|error| error.to_string())
            .and_then(|outbox| {
                outbox.validate().map_err(str::to_owned)?;
                Ok(outbox)
            });
        match decoded {
            Ok(outbox) => Some(outbox),
            Err(error) => {
                heiko_ai::files::backup_corrupt(&path, &error);
                None
            }
        }
    }

    /// Loads the phone's durable outbox from `dir`, or creates and
    /// persists a fresh one with a new [`ReplicaId`].
    pub fn load(dir: &Path) -> Self {
        if let Some(existing) = Self::load_existing(dir) {
            return existing;
        }
        let fresh = Self::with_replica(ReplicaId::random());
        let _ = fresh.store(dir);
        fresh
    }

    fn encode_bytes(&self) -> io::Result<Vec<u8>> {
        canonical::encode(self)
            .map_err(|error| io::Error::other(error.to_string()))
    }

    /// Atomically persists the outbox (and stable [`ReplicaId`]) to
    /// `dir/outbox.cbor` as canonical binary CBOR, owner-only.
    pub fn store(&self, dir: &Path) -> io::Result<()> {
        let bytes = self.encode_bytes()?;
        heiko_ai::files::write_private(&dir.join(OUTBOX_FILE), &bytes)
    }

    /// Async counterpart to [`Self::store`] that performs encoding and
    /// `fsync` off the UI / async runtime thread (ADR 0028).
    pub async fn store_async(&self, dir: &Path) -> io::Result<()> {
        let bytes = self.encode_bytes()?;
        heiko_ai::files::write_private_async(&dir.join(OUTBOX_FILE), &bytes)
            .await
    }

    /// This phone's stable replica identity.
    pub fn replica(&self) -> ReplicaId {
        self.replica
    }

    /// Binds this outbox to `host_id`.
    ///
    /// If pending requests belonged to a *different* computer, they are
    /// dropped (while preserving `replica` and the monotonic counter) and
    /// `true` is returned. Re-pairing with the same computer keeps all
    /// pending requests and returns `false`.
    pub fn bind_host(&mut self, host_id: ReplicaId) -> bool {
        let switched = self.target_host.is_some_and(|prev| prev != host_id);
        if switched {
            self.pending.clear();
        }
        self.target_host = Some(host_id);
        switched
    }

    /// Numbers `body` monotonically and keeps it; returns it, to send now
    /// if connected.
    pub fn push(&mut self, body: Payload) -> Up {
        self.last = self.last.checked_add(1).expect("outbox counter overflow");
        self.pending.push_back((self.last, body.clone()));
        Up::Up {
            id: self.last,
            body,
        }
    }

    /// The computer took every request up to `id`.
    pub fn taken(&mut self, id: u64) {
        while self.pending.front().is_some_and(|(first, _)| *first <= id) {
            self.pending.pop_front();
        }
    }

    /// Prunes every pending request already confirmed in the host's
    /// `executed` context, and advances the local monotonic counter past
    /// any counter the host already recorded for this replica.
    pub fn acknowledge(&mut self, executed: &DotContext) {
        let replica = self.replica;
        self.pending
            .retain(|(id, _)| !executed.contains(Dot::new(replica, *id)));
        self.last = self.last.max(executed.max_counter(replica));
    }

    /// What to send again on a new connection, in order.
    pub fn pending(&self) -> impl Iterator<Item = Up> + '_ {
        self.entries().map(|(id, body)| Up::Up {
            id,
            body: body.clone(),
        })
    }

    /// The requests the computer has not taken, oldest first, with
    /// their numbers: what the phone's Outbox lists (ADR 0081).
    pub fn entries(&self) -> impl Iterator<Item = (u64, &Payload)> + '_ {
        self.pending.iter().map(|(id, body)| (*id, body))
    }

    /// Gives up request `id`: it is never sent again. Its number is not
    /// used again either, so a later request never takes its place.
    /// Whether it was waiting.
    pub fn discard(&mut self, id: u64) -> bool {
        let before = self.pending.len();
        self.pending.retain(|(waiting, _)| *waiting != id);
        self.pending.len() != before
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Payload {
        Payload::encode(s).unwrap()
    }

    #[test]
    fn discard_drops_one_request_and_keeps_its_number_used() {
        let mut outbox = Outbox::with_replica(ReplicaId::from_bytes([1; 16]));
        outbox.push(p("one"));
        outbox.push(p("two"));
        outbox.push(p("three"));
        assert!(outbox.discard(2));
        assert!(!outbox.discard(2), "already gone");
        assert!(!outbox.discard(9), "never made");
        let left: Vec<u64> = outbox.entries().map(|(id, _)| id).collect();
        assert_eq!(left, [1, 3]);
        assert_eq!(
            outbox.push(p("four")),
            Up::Up {
                id: 4,
                body: p("four")
            }
        );
        // The computer taking a later request takes the ones before it.
        outbox.taken(3);
        let left: Vec<u64> = outbox.entries().map(|(id, _)| id).collect();
        assert_eq!(left, [4]);
    }

    #[test]
    fn durable_outbox_persists_replica_and_pending_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let host_a = ReplicaId::from_bytes([10; 16]);
        let host_b = ReplicaId::from_bytes([20; 16]);

        let mut outbox = Outbox::load(dir.path());
        let replica = outbox.replica();
        assert!(!outbox.bind_host(host_a));
        assert_eq!(
            outbox.push(p("one")),
            Up::Up {
                id: 1,
                body: p("one")
            }
        );
        assert_eq!(
            outbox.push(p("two")),
            Up::Up {
                id: 2,
                body: p("two")
            }
        );
        outbox.store(dir.path()).unwrap();

        // Reload after restart: same replica, same pending, monotonic counter.
        let mut reloaded = Outbox::load(dir.path());
        assert_eq!(reloaded.replica(), replica);
        assert_eq!(reloaded.target_host, Some(host_a));
        assert_eq!(reloaded.len(), 2);

        // Re-pair with same computer: pending stays!
        assert!(!reloaded.bind_host(host_a));
        assert_eq!(reloaded.len(), 2);

        // Host confirms dot 1 was already executed.
        let mut executed = DotContext::new();
        executed.insert(Dot::new(replica, 1));
        reloaded.acknowledge(&executed);
        assert_eq!(reloaded.len(), 1);
        assert_eq!(
            reloaded.pending().collect::<Vec<_>>(),
            vec![Up::Up {
                id: 2,
                body: p("two")
            }]
        );

        // Switch to a different computer: pending cleared, counter keeps growing.
        assert!(reloaded.bind_host(host_b));
        assert!(reloaded.is_empty());
        assert_eq!(
            reloaded.push(p("three")),
            Up::Up {
                id: 3,
                body: p("three")
            }
        );
    }
}
