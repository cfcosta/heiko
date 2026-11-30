//! RFC 8949 §4.2.1 deterministic binary CBOR encoding and domain-separated
//! BLAKE3 hashing.
//!
//! Every replicated value uses one canonical binary representation across the
//! wire, on disk, and as input to BLAKE3 leaf hashes. Maps are recursively
//! sorted by bytewise-lexicographic encoded key bytes, `-0.0` is normalized to
//! `+0.0`, and NaNs are canonicalized to a single quiet NaN bit pattern.

use std::sync::LazyLock;

use ciborium::Value;
use serde::{Serialize, de::DeserializeOwned};

/// A 32-byte BLAKE3 digest or chaining value.
pub type Hash = [u8; 32];

/// The canonical digest of an empty tree or empty slot.
pub const ZERO_HASH: Hash = [0u8; 32];

/// BLAKE3 derived key for `MerkleMap` key-path hashing.
pub(crate) static DOMAIN_KEY: LazyLock<[u8; 32]> =
    LazyLock::new(|| blake3::derive_key("heiko.crdt.v1.merkle.key", b""));

/// BLAKE3 derived key for `MerkleMap` leaf nodes.
pub(crate) static DOMAIN_LEAF: LazyLock<[u8; 32]> =
    LazyLock::new(|| blake3::derive_key("heiko.crdt.v1.merkle.leaf", b""));

/// BLAKE3 derived key for `MerkleMap` internal branch nodes.
pub(crate) static DOMAIN_NODE: LazyLock<[u8; 32]> =
    LazyLock::new(|| blake3::derive_key("heiko.crdt.v1.merkle.node", b""));

/// BLAKE3 derived key for `SequenceTree` item leaves.
pub(crate) static DOMAIN_ITEM: LazyLock<[u8; 32]> =
    LazyLock::new(|| blake3::derive_key("heiko.crdt.v1.sequence.item", b""));

/// BLAKE3 derived key for `SequenceTree` internal binary subtree merges.
pub(crate) static DOMAIN_SEQ_PARENT: LazyLock<[u8; 32]> =
    LazyLock::new(|| blake3::derive_key("heiko.crdt.v1.sequence.parent", b""));

/// BLAKE3 derived key for unified `RootDigest` commitments.
pub(crate) static DOMAIN_ROOT: LazyLock<[u8; 32]> =
    LazyLock::new(|| blake3::derive_key("heiko.crdt.v1.root", b""));

/// BLAKE3 derived key for arbitrary canonical value hashes.
pub(crate) static DOMAIN_VALUE: LazyLock<[u8; 32]> =
    LazyLock::new(|| blake3::derive_key("heiko.crdt.v1.value", b""));

/// Errors produced when encoding or decoding canonical CBOR.
#[derive(Debug, thiserror::Error)]
pub enum CanonicalError {
    #[error("CBOR serialization failed: {0}")]
    Encode(String),
    #[error("CBOR deserialization failed: {0}")]
    Decode(String),
}

/// Encodes `value` into deterministic RFC 8949 §4.2.1 canonical binary CBOR.
pub fn encode<T: Serialize + ?Sized>(
    value: &T,
) -> Result<Vec<u8>, CanonicalError> {
    let raw = Value::serialized(value)
        .map_err(|err| CanonicalError::Encode(err.to_string()))?;
    let canon = canonicalize(raw)?;
    let mut out = Vec::new();
    ciborium::into_writer(&canon, &mut out)
        .map_err(|err| CanonicalError::Encode(err.to_string()))?;
    Ok(out)
}

/// Decodes `bytes` from binary CBOR into `T`.
pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, CanonicalError> {
    ciborium::from_reader(bytes)
        .map_err(|err| CanonicalError::Decode(err.to_string()))
}

/// Computes the standard unkeyed 32-byte BLAKE3 hash of `bytes` (guaranteed
/// bit-for-bit equal to [`crate::merkle::BlobTree::from_bytes`]'s root).
pub fn blake3_hash(bytes: &[u8]) -> Hash {
    *blake3::hash(bytes).as_bytes()
}

/// Formats a 32-byte BLAKE3 digest as 64 lowercase hexadecimal characters.
pub fn hex_encode(hash: &Hash) -> String {
    let mut out = String::with_capacity(64);
    for byte in hash {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Parses 64 lowercase or uppercase hex characters into a 32-byte BLAKE3 hash.
pub fn hex_decode(hex: &str) -> Option<Hash> {
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    let (pairs, _) = hex.as_bytes().as_chunks::<2>();
    for (slot, pair) in out.iter_mut().zip(pairs) {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        *slot = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Computes a keyed, domain-separated 32-byte BLAKE3 hash of `bytes`.
pub fn hash_domain(domain: &[u8; 32], bytes: &[u8]) -> Hash {
    *blake3::Hasher::new_keyed(domain)
        .update(bytes)
        .finalize()
        .as_bytes()
}

/// Computes the canonical BLAKE3 hash of any `Serialize` value under
/// [`DOMAIN_VALUE`].
pub fn hash_value<T: Serialize + ?Sized>(
    value: &T,
) -> Result<Hash, CanonicalError> {
    let bytes = encode(value)?;
    Ok(hash_domain(&DOMAIN_VALUE, &bytes))
}

fn canonicalize(value: Value) -> Result<Value, CanonicalError> {
    match value {
        Value::Float(f) => {
            if f.is_nan() {
                Ok(Value::Float(f64::from_bits(0x7ff8_0000_0000_0000)))
            } else if f == 0.0 {
                // Normalize `-0.0` to `+0.0`.
                Ok(Value::Float(0.0))
            } else {
                Ok(Value::Float(f))
            }
        }
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(canonicalize(item)?);
            }
            Ok(Value::Array(out))
        }
        Value::Map(entries) => {
            let mut keyed: Vec<(Vec<u8>, Value, Value)> =
                Vec::with_capacity(entries.len());
            for (k, v) in entries {
                let ck = canonicalize(k)?;
                let cv = canonicalize(v)?;
                let mut kbytes = Vec::new();
                ciborium::into_writer(&ck, &mut kbytes)
                    .map_err(|err| CanonicalError::Encode(err.to_string()))?;
                keyed.push((kbytes, ck, cv));
            }
            // RFC 8949 §4.2.1: bytewise lexicographic order of encoded keys.
            keyed.sort_by(|a, b| a.0.cmp(&b.0));
            Ok(Value::Map(
                keyed.into_iter().map(|(_, k, v)| (k, v)).collect(),
            ))
        }
        Value::Tag(tag, inner) => {
            Ok(Value::Tag(tag, Box::new(canonicalize(*inner)?)))
        }
        other => Ok(other),
    }
}
