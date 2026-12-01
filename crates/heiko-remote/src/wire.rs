//! What crosses the socket: binary CBOR frames (ADR 0072, protocol v4).
//!
//! A phone opens with [`Hello`]; the host answers with an [`Answer`].
//! From then on the host sends [`Down`] frames and the phone [`Up`]
//! ones. The bodies are opaque CBOR byte strings ([`Payload`]); this crate
//! does not decode or look into them.

use heiko_crdt::{
    canonical::{self, CanonicalError, bytes::ByteBuf},
    dot::{DotContext, ReplicaId},
    sync::PROTOCOL_VERSION,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

/// The protocol's version. A host refuses a phone that speaks another.
pub const VERSION: u32 = PROTOCOL_VERSION;

/// Maximum inbound WebSocket frame/message size (16 MiB), enforced symmetrically
/// by both server and client.
pub(crate) const MAX_WS_MESSAGE: usize = 16 * 1024 * 1024;

pub(crate) fn ws_config() -> WebSocketConfig {
    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(MAX_WS_MESSAGE);
    cfg.max_frame_size = Some(MAX_WS_MESSAGE);
    cfg
}

/// Opaque binary CBOR payload carried inside [`Down`] and [`Up`] frames.
pub type Payload = ByteBuf;

/// Position in one host run's [`Feed`](crate::feed::Feed): the run's unique
/// id paired with the last message number applied.
///
/// Pairing `seq` with the run's random `feed` id guarantees a resuming phone
/// never mistakes a restarted host's sequence numbers for its previous run,
/// even if the host's wall clock jumped backwards across the restart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedCursor {
    pub feed: ReplicaId,
    pub seq: u64,
}

/// A phone's first frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Hello {
    /// Trade a one-time pairing secret for a device token.
    Pair {
        version: u32,
        /// The phone's stable replica identity, kept across re-pairings.
        replica: ReplicaId,
        secret: String,
        name: String,
    },
    /// Connect with a device token; `last` is the last message the phone
    /// applied, to be sent what it missed.
    Resume {
        version: u32,
        /// The phone's stable replica identity.
        replica: ReplicaId,
        token: String,
        last: Option<FeedCursor>,
    },
}

impl Hello {
    pub fn version(&self) -> u32 {
        match self {
            Self::Pair { version, .. } | Self::Resume { version, .. } => {
                *version
            }
        }
    }
}

/// The host's answer to a [`Hello`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Answer {
    Welcome {
        version: u32,
        /// The computer's stable replica identity, persisted across restarts
        /// and certificate rotations.
        host_id: ReplicaId,
        /// The computer's name.
        host: String,
        /// The phone's device id (rotated on each pairing).
        device: String,
        /// The device token, only in answer to a pairing.
        token: Option<String>,
        /// The current host boot's feed id, paired with `seq` to resume.
        feed: ReplicaId,
        /// Whether the messages the phone missed follow, rather than a
        /// snapshot.
        resumed: bool,
        /// Intent dots of this phone's replica already executed by the host
        /// (persisted across host restarts and device revocations).
        executed: DotContext,
    },
    Refused {
        reason: Refusal,
    },
}

/// Why a host turned a phone away.
#[derive(
    Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error,
)]
pub enum Refusal {
    #[error("heiko on the computer speaks protocol version {speaks}")]
    Version { speaks: u32 },
    #[error("the pairing code is wrong, used or expired")]
    BadSecret,
    #[error("this phone is not paired, or was revoked")]
    UnknownToken,
}

/// Host to phone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Down {
    /// Everything the phone needs, as of message `seq`.
    Snapshot {
        seq: u64,
        bodies: Vec<Payload>,
    },
    Message {
        seq: u64,
        body: Payload,
    },
    /// The host took request `up` of this phone ([`crate::outbox`]). Not
    /// numbered: it is for this phone alone.
    Ack {
        up: u64,
    },
    /// A message for the phones connected now, not numbered and not
    /// kept for one that comes back: an answer to a request, such as an
    /// image's bytes, that a phone asks again when it needs it.
    Transient {
        body: Payload,
    },
}

impl Down {
    /// The number of the last message this brings the phone to; none
    /// for an answer to the phone's own request.
    pub fn seq(&self) -> Option<u64> {
        match self {
            Self::Snapshot { seq, .. } | Self::Message { seq, .. } => {
                Some(*seq)
            }
            Self::Ack { .. } | Self::Transient { .. } => None,
        }
    }
}

/// Phone to host: either a durable numbered intent from the phone's
/// [`Outbox`](crate::outbox::Outbox) (executed at-most-once and persisted in
/// `phones.cbor`), or an ephemeral read-only RPC (`AskViews`, `DropViews`,
/// `Picture`, `PluginFetch`, `MerkleProbe`, `MerkleFetch`) that bypasses
/// `Outbox` and `phones.cbor` `fsync`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Up {
    Up { id: u64, body: Payload },
    Ephemeral { body: Payload },
}

impl Up {
    pub fn id(&self) -> Option<u64> {
        match self {
            Self::Up { id, .. } => Some(*id),
            Self::Ephemeral { .. } => None,
        }
    }

    pub fn body(&self) -> &Payload {
        match self {
            Self::Up { body, .. } | Self::Ephemeral { body } => body,
        }
    }

    pub fn into_body(self) -> Payload {
        match self {
            Self::Up { body, .. } | Self::Ephemeral { body } => body,
        }
    }
}

/// Encodes a wire frame directly into binary CBOR (no intermediate DOM).
pub fn encode<T: Serialize>(frame: &T) -> Result<Vec<u8>, CanonicalError> {
    canonical::encode_wire(frame)
}

/// Decodes a binary CBOR wire frame, rejecting trailing bytes.
pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, CanonicalError> {
    canonical::decode(bytes)
}

#[cfg(test)]
mod tests {
    use heiko_crdt::dot::Dot;

    use super::*;

    #[test]
    fn frames_roundtrip_as_binary_cbor() {
        let replica = ReplicaId::from_bytes([1; 16]);
        let host_id = ReplicaId::from_bytes([2; 16]);
        let feed = ReplicaId::from_bytes([3; 16]);
        let hello = Hello::Resume {
            version: VERSION,
            replica,
            token: "t".into(),
            last: Some(FeedCursor { feed, seq: 3 }),
        };
        let bytes = encode(&hello).unwrap();
        assert_eq!(decode::<Hello>(&bytes).unwrap(), hello);

        let mut executed = DotContext::new();
        executed.insert(Dot::new(replica, 1));
        executed.insert(Dot::new(replica, 2));
        let welcome = Answer::Welcome {
            version: VERSION,
            host_id,
            host: "desk".into(),
            device: "dev-1".into(),
            token: Some("tok".into()),
            feed,
            resumed: false,
            executed,
        };
        assert_eq!(
            decode::<Answer>(&encode(&welcome).unwrap()).unwrap(),
            welcome
        );

        let refused = Answer::Refused {
            reason: Refusal::Version { speaks: VERSION },
        };
        assert_eq!(
            decode::<Answer>(&encode(&refused).unwrap()).unwrap(),
            refused
        );

        let down = Down::Message {
            seq: 9,
            body: Payload::encode_wire(&("a", 1u64)).unwrap(),
        };
        assert_eq!(down.seq(), Some(9));
        assert_eq!(decode::<Down>(&encode(&down).unwrap()).unwrap(), down);
        assert_eq!(Down::Ack { up: 4 }.seq(), None);

        let up = Up::Up {
            id: 4,
            body: Payload::encode_wire("go").unwrap(),
        };
        assert_eq!(decode::<Up>(&encode(&up).unwrap()).unwrap(), up);
    }
}
