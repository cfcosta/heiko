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
use serde::{Deserialize, Serialize};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

/// The protocol's version. A host refuses a phone that speaks another.
pub const VERSION: u32 = PROTOCOL_VERSION;

/// Maximum inbound WebSocket frame/message size (16 MiB), enforced symmetrically
/// by both server and client.
pub const MAX_WS_MESSAGE: usize = 16 * 1024 * 1024;

/// Maximum raw payload bytes carried in a single [`Down::Chunk`] frame (4 MiB),
/// staying safely below [`MAX_WS_MESSAGE`] including CBOR framing overhead.
pub const MAX_CHUNK_PAYLOAD: usize = 4 * 1024 * 1024;

/// Payload limit for an unnumbered client service reply.
pub const MAX_CLIENT_REPLY: usize = 1024 * 1024;

/// Hard upper bound on a single reassembled [`Down`] frame (256 MiB) so a
/// malformed or hostile peer cannot exhaust memory during chunk reassembly.
pub const MAX_REASSEMBLED_DOWN: usize = 256 * 1024 * 1024;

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
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct FeedCursor {
    #[n(0)]
    pub feed: ReplicaId,
    #[n(1)]
    pub seq: u64,
}

/// A phone's first frame.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum Hello {
    /// Trade a one-time pairing secret for a device token.
    #[n(0)]
    Pair {
        #[n(0)]
        version: u32,
        /// The phone's stable replica identity, kept across re-pairings.
        #[n(1)]
        replica: ReplicaId,
        #[n(2)]
        secret: String,
        #[n(3)]
        name: String,
    },
    /// Connect with a device token; `last` is the last message the phone
    /// applied, to be sent what it missed.
    #[n(1)]
    Resume {
        #[n(0)]
        version: u32,
        /// The phone's stable replica identity.
        #[n(1)]
        replica: ReplicaId,
        #[n(2)]
        token: String,
        #[n(3)]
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
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum Answer {
    #[n(0)]
    Welcome {
        #[n(0)]
        version: u32,
        /// The computer's stable replica identity, persisted across restarts
        /// and certificate rotations.
        #[n(1)]
        host_id: ReplicaId,
        /// The computer's name.
        #[n(2)]
        host: String,
        /// The phone's device id (rotated on each pairing).
        #[n(3)]
        device: String,
        /// The device token, only in answer to a pairing.
        #[n(4)]
        token: Option<String>,
        /// The current host boot's feed id, paired with `seq` to resume.
        #[n(5)]
        feed: ReplicaId,
        /// Whether the messages the phone missed follow, rather than a
        /// snapshot.
        #[n(6)]
        resumed: bool,
        /// Intent dots of this phone's replica already executed by the host
        /// (persisted across host restarts and device revocations).
        #[n(7)]
        executed: DotContext,
    },
    #[n(1)]
    Refused {
        #[n(0)]
        reason: Refusal,
    },
}

/// Why a host turned a phone away.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
    thiserror::Error,
)]
pub enum Refusal {
    #[error("heiko on the computer speaks protocol version {speaks}")]
    #[n(0)]
    Version {
        #[n(0)]
        speaks: u32,
    },
    #[error("the pairing code is wrong, used or expired")]
    #[n(1)]
    BadSecret,
    #[error("this phone is not paired, or was revoked")]
    #[n(2)]
    UnknownToken,
}

/// Host to phone.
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
pub enum Down {
    /// Everything the phone needs, as of message `seq`.
    #[n(0)]
    Snapshot {
        #[n(0)]
        seq: u64,
        #[n(1)]
        bodies: Vec<Payload>,
    },
    #[n(1)]
    Message {
        #[n(0)]
        seq: u64,
        #[n(1)]
        body: Payload,
    },
    /// The host took request `up` of this phone ([`crate::outbox`]). Not
    /// numbered: it is for this phone alone.
    #[n(2)]
    Ack {
        #[n(0)]
        up: u64,
    },
    /// A message for the phones connected now, not numbered and not
    /// kept for one that comes back: an answer to a request, such as an
    /// image's bytes, that a phone asks again when it needs it.
    #[n(3)]
    Transient {
        #[n(0)]
        body: Payload,
    },
    /// A private, unnumbered answer on a negotiated client service connection.
    #[n(4)]
    ClientReply {
        #[n(0)]
        correlation: u64,
        #[n(1)]
        body: Payload,
    },
    /// One ordered slice of a large [`Down`] frame (such as a cold snapshot
    /// exceeding [`MAX_CHUNK_PAYLOAD`]) split to stay within
    /// [`MAX_WS_MESSAGE`]. Reassembled transparently by the client before
    /// delivery.
    #[n(5)]
    Chunk {
        #[n(0)]
        transfer_id: u64,
        #[n(1)]
        index: u32,
        #[n(2)]
        total: u32,
        #[cbor(n(3), with = "minicbor::bytes")]
        data: Vec<u8>,
    },
}

impl Down {
    /// The number of the last message this brings the phone to; none
    /// for an answer to the phone's own request or an incomplete chunk.
    pub fn seq(&self) -> Option<u64> {
        match self {
            Self::Snapshot { seq, .. } | Self::Message { seq, .. } => {
                Some(*seq)
            }
            Self::Ack { .. }
            | Self::Transient { .. }
            | Self::ClientReply { .. }
            | Self::Chunk { .. } => None,
        }
    }
}

/// Failure encoding a [`Down`] frame into bounded WebSocket messages.
#[derive(Debug, thiserror::Error)]
pub enum FrameEncodeError {
    #[error(transparent)]
    Cbor(#[from] CanonicalError),
    #[error("down frame size {size} bytes exceeds maximum {limit} bytes")]
    TooLarge { size: usize, limit: usize },
}

/// Encodes `down` into one or more binary CBOR WebSocket messages, each
/// guaranteed to stay within [`MAX_WS_MESSAGE`].
///
/// Frames whose CBOR encoding fits within `chunk_size` are returned as-is
/// (zero overhead); larger frames up to `max_reassembled` are split into
/// ordered [`Down::Chunk`] frames under a fresh `transfer_id`.
pub fn encode_down_frames_with_limits(
    down: &Down,
    next_transfer_id: &mut u64,
    chunk_size: usize,
    max_reassembled: usize,
) -> Result<Vec<Vec<u8>>, FrameEncodeError> {
    let encoded = encode(down)?;
    if encoded.len() > max_reassembled {
        return Err(FrameEncodeError::TooLarge {
            size: encoded.len(),
            limit: max_reassembled,
        });
    }
    if encoded.len() <= chunk_size {
        return Ok(vec![encoded]);
    }
    let transfer_id = *next_transfer_id;
    *next_transfer_id = next_transfer_id.wrapping_add(1);
    let total =
        u32::try_from(encoded.len().div_ceil(chunk_size)).map_err(|_| {
            FrameEncodeError::TooLarge {
                size: encoded.len(),
                limit: max_reassembled,
            }
        })?;
    let mut frames = Vec::with_capacity(total as usize);
    for (idx, slice) in encoded.chunks(chunk_size).enumerate() {
        let chunk = Down::Chunk {
            transfer_id,
            index: idx as u32,
            total,
            data: slice.to_vec(),
        };
        frames.push(encode(&chunk)?);
    }
    Ok(frames)
}

/// Encodes `down` into bounded WebSocket messages using the production
/// [`MAX_CHUNK_PAYLOAD`] and [`MAX_REASSEMBLED_DOWN`] limits.
pub fn encode_down_frames(
    down: &Down,
    next_transfer_id: &mut u64,
) -> Result<Vec<Vec<u8>>, FrameEncodeError> {
    encode_down_frames_with_limits(
        down,
        next_transfer_id,
        MAX_CHUNK_PAYLOAD,
        MAX_REASSEMBLED_DOWN,
    )
}

#[derive(Debug)]
struct InFlightChunk {
    transfer_id: u64,
    next_index: u32,
    total: u32,
    buf: Vec<u8>,
}

/// Stateful, sans-I/O reassembler for [`Down::Chunk`] sequences.
#[derive(Debug)]
pub struct ChunkReassembler {
    max_bytes: usize,
    in_flight: Option<InFlightChunk>,
}

impl Default for ChunkReassembler {
    fn default() -> Self {
        Self::new(MAX_REASSEMBLED_DOWN)
    }
}

impl ChunkReassembler {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            in_flight: None,
        }
    }

    /// Whether a multi-chunk transfer is currently in progress.
    pub fn has_in_flight(&self) -> bool {
        self.in_flight.is_some()
    }

    /// Feeds one decoded [`Down`] frame from the wire.
    ///
    /// Returns:
    /// - `Ok(Some(down))` when a complete logical [`Down`] frame is ready,
    /// - `Ok(None)` when a valid intermediate chunk was buffered,
    /// - `Err(reason)` on any protocol violation (out-of-order, interleaved,
    ///   nested chunk, or exceeding `max_bytes`).
    pub fn push(&mut self, down: Down) -> Result<Option<Down>, &'static str> {
        match down {
            Down::Chunk {
                transfer_id,
                index,
                total,
                data,
            } => {
                if total == 0 || index >= total || data.is_empty() {
                    self.in_flight = None;
                    return Err("invalid chunk header");
                }
                if index == 0 {
                    if self.in_flight.is_some() {
                        self.in_flight = None;
                        return Err("overlapping chunked transfer");
                    }
                    if data.len() > self.max_bytes {
                        return Err("chunked frame exceeds maximum size");
                    }
                    self.in_flight = Some(InFlightChunk {
                        transfer_id,
                        next_index: 1,
                        total,
                        buf: data,
                    });
                } else {
                    let Some(state) = self.in_flight.as_mut() else {
                        return Err("unexpected continuation chunk");
                    };
                    if state.transfer_id != transfer_id
                        || state.next_index != index
                        || state.total != total
                    {
                        self.in_flight = None;
                        return Err("out-of-order or mismatched chunk");
                    }
                    if state.buf.len().saturating_add(data.len())
                        > self.max_bytes
                    {
                        self.in_flight = None;
                        return Err("chunked frame exceeds maximum size");
                    }
                    state.buf.extend_from_slice(&data);
                    state.next_index += 1;
                }
                let complete = self
                    .in_flight
                    .as_ref()
                    .is_some_and(|s| s.next_index == s.total);
                if complete {
                    let state =
                        self.in_flight.take().expect("checked complete");
                    let decoded: Down = decode(&state.buf)
                        .map_err(|_| "invalid CBOR in reassembled chunk")?;
                    if matches!(decoded, Down::Chunk { .. }) {
                        return Err("nested chunk frame");
                    }
                    Ok(Some(decoded))
                } else {
                    Ok(None)
                }
            }
            other => {
                if self.in_flight.is_some() {
                    self.in_flight = None;
                    return Err("non-chunk frame during chunked transfer");
                }
                Ok(Some(other))
            }
        }
    }
}

/// Phone to host: either a durable numbered intent from the phone's
/// [`Outbox`](crate::outbox::Outbox) (executed at-most-once and persisted in
/// `phones.cbor`), or an ephemeral read-only RPC (`AskViews`, `DropViews`,
/// `Picture`, `PluginFetch`, `MerkleProbe`, `MerkleFetch`) that bypasses
/// `Outbox` and `phones.cbor` `fsync`.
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
pub enum Up {
    #[n(0)]
    Up {
        #[n(0)]
        id: u64,
        #[n(1)]
        body: Payload,
    },
    #[n(1)]
    Ephemeral {
        #[n(0)]
        body: Payload,
    },
    /// Traffic for a negotiated client service connection. Service commands
    /// carry a durable delivery number. Reads and legacy page interactions
    /// are scoped to their live connection.
    #[n(2)]
    Client {
        #[n(0)]
        id: Option<u64>,
        #[n(1)]
        body: Payload,
    },
}

impl Up {
    pub fn id(&self) -> Option<u64> {
        match self {
            Self::Up { id, .. } => Some(*id),
            Self::Ephemeral { .. } => None,
            Self::Client { id, .. } => *id,
        }
    }

    pub fn body(&self) -> &Payload {
        match self {
            Self::Up { body, .. }
            | Self::Ephemeral { body }
            | Self::Client { body, .. } => body,
        }
    }

    pub fn into_body(self) -> Payload {
        match self {
            Self::Up { body, .. }
            | Self::Ephemeral { body }
            | Self::Client { body, .. } => body,
        }
    }
}

/// Encodes a wire frame directly into binary CBOR.
pub fn encode<T: minicbor::Encode<()> + ?Sized>(
    frame: &T,
) -> Result<Vec<u8>, CanonicalError> {
    canonical::encode(frame)
}

/// Decodes a binary CBOR wire frame, rejecting trailing bytes.
pub fn decode<T: for<'b> minicbor::Decode<'b, ()>>(
    bytes: &[u8],
) -> Result<T, CanonicalError> {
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
            body: Payload::encode(&("a", 1u64)).unwrap(),
        };
        assert_eq!(down.seq(), Some(9));
        assert_eq!(decode::<Down>(&encode(&down).unwrap()).unwrap(), down);
        assert_eq!(Down::Ack { up: 4 }.seq(), None);

        let up = Up::Up {
            id: 4,
            body: Payload::encode("go").unwrap(),
        };
        assert_eq!(decode::<Up>(&encode(&up).unwrap()).unwrap(), up);
    }

    #[hegel::test(test_cases = 150)]
    fn chunked_down_frames_roundtrip_and_reject_corrupt_streams(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let body_len =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(4096));
        let chunk_size =
            tc.draw(gs::integers::<usize>().min_value(16).max_value(512));
        let seq = tc.draw(gs::integers::<u64>().min_value(1).max_value(1000));
        let kind = tc.draw(gs::integers::<u8>().max_value(2));
        let raw: Vec<u8> = (0..body_len).map(|i| (i % 251) as u8).collect();
        let payload = Payload::new(raw);
        let original = match kind {
            0 => Down::Snapshot {
                seq,
                bodies: vec![payload],
            },
            1 => Down::Message { seq, body: payload },
            _ => Down::Transient { body: payload },
        };

        let mut transfer_id = 1u64;
        let frames = encode_down_frames_with_limits(
            &original,
            &mut transfer_id,
            chunk_size,
            MAX_REASSEMBLED_DOWN,
        )
        .unwrap();
        assert!(!frames.is_empty());
        for frame in &frames {
            assert!(
                frame.len() <= MAX_WS_MESSAGE,
                "chunked frame {} exceeded MAX_WS_MESSAGE",
                frame.len()
            );
        }

        // In-order reassembly recovers the exact original frame.
        let mut reassembler = ChunkReassembler::new(MAX_REASSEMBLED_DOWN);
        let mut recovered = None;
        for (idx, frame) in frames.iter().enumerate() {
            let down: Down = decode(frame).unwrap();
            let out = reassembler.push(down).unwrap();
            if idx + 1 < frames.len() {
                assert!(out.is_none());
                assert!(reassembler.has_in_flight());
            } else {
                recovered = out;
                assert!(!reassembler.has_in_flight());
            }
        }
        assert_eq!(recovered, Some(original));

        // Out-of-order / interrupted multi-chunk stream is rejected cleanly.
        if frames.len() >= 2 {
            let mut bad = ChunkReassembler::new(MAX_REASSEMBLED_DOWN);
            let first: Down = decode(&frames[0]).unwrap();
            assert!(bad.push(first).unwrap().is_none());
            // Interleaving a non-chunk frame mid-transfer must error.
            assert!(bad.push(Down::Ack { up: 1 }).is_err());
            assert!(!bad.has_in_flight());
        }
    }
}
