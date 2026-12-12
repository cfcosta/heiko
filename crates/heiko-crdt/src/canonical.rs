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
///
/// Use this when the encoded bytes are hashed (BLAKE3 Merkle leaves, CRDT root
/// digests) or compared for canonical equality. For non-hashed wire frames,
/// prefer [`encode_wire`].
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

/// Encodes `value` directly into binary CBOR without building an intermediate
/// `ciborium::Value` DOM or sorting map keys.
///
/// Intended for transient/socket wire frames whose bytes are not hashed.
pub fn encode_wire<T: Serialize + ?Sized>(
    value: &T,
) -> Result<Vec<u8>, CanonicalError> {
    let mut out = Vec::new();
    ciborium::into_writer(value, &mut out)
        .map_err(|err| CanonicalError::Encode(err.to_string()))?;
    Ok(out)
}

/// Decodes `bytes` from binary CBOR into `T`, rejecting any trailing bytes.
pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, CanonicalError> {
    let mut cursor = bytes;
    let value = ciborium::from_reader(&mut cursor)
        .map_err(|err| CanonicalError::Decode(err.to_string()))?;
    if !cursor.is_empty() {
        return Err(CanonicalError::Decode(format!(
            "unexpected {} trailing byte(s) after CBOR item",
            cursor.len()
        )));
    }
    Ok(value)
}

/// Serde helpers that encode raw byte slices/arrays as native CBOR byte strings
/// (`bstr`) rather than arrays of integers.
pub mod bytes {
    use std::fmt;

    use serde::{
        Deserialize,
        Deserializer,
        Serialize,
        Serializer,
        de::{self, DeserializeOwned, SeqAccess, Visitor},
        ser::SerializeSeq,
    };

    use super::Hash;

    /// Owned byte buffer serialized as a CBOR byte string (`bstr`) in binary
    /// formats (and as a byte array in human-readable formats).
    #[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct ByteBuf(pub Vec<u8>);

    impl ByteBuf {
        pub fn new(bytes: Vec<u8>) -> Self {
            Self(bytes)
        }

        pub fn as_slice(&self) -> &[u8] {
            &self.0
        }

        pub fn into_vec(self) -> Vec<u8> {
            self.0
        }

        pub fn len(&self) -> usize {
            self.0.len()
        }

        pub fn is_empty(&self) -> bool {
            self.0.is_empty()
        }

        /// Encodes `value` directly into a binary CBOR [`ByteBuf`] using
        /// [`super::encode_wire`].
        pub fn encode_wire<T: Serialize + ?Sized>(
            value: &T,
        ) -> Result<Self, super::CanonicalError> {
            super::encode_wire(value).map(Self)
        }

        /// Decodes this buffer as binary CBOR using [`super::decode`].
        pub fn decode<T: DeserializeOwned>(
            &self,
        ) -> Result<T, super::CanonicalError> {
            super::decode(&self.0)
        }
    }

    impl From<Vec<u8>> for ByteBuf {
        fn from(bytes: Vec<u8>) -> Self {
            Self(bytes)
        }
    }

    impl From<ByteBuf> for Vec<u8> {
        fn from(buf: ByteBuf) -> Self {
            buf.0
        }
    }

    impl AsRef<[u8]> for ByteBuf {
        fn as_ref(&self) -> &[u8] {
            &self.0
        }
    }

    impl Serialize for ByteBuf {
        fn serialize<S: Serializer>(
            &self,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            vec::serialize(&self.0, serializer)
        }
    }

    impl<'de> Deserialize<'de> for ByteBuf {
        fn deserialize<D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Self, D::Error> {
            vec::deserialize(deserializer).map(Self)
        }
    }

    struct BytesVisitor;

    impl<'de> Visitor<'de> for BytesVisitor {
        type Value = Vec<u8>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a byte string or byte sequence")
        }

        fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<Vec<u8>, E> {
            Ok(v.to_vec())
        }

        fn visit_byte_buf<E: de::Error>(
            self,
            v: Vec<u8>,
        ) -> Result<Vec<u8>, E> {
            Ok(v)
        }

        fn visit_seq<A: SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<Vec<u8>, A::Error> {
            // Cap initial allocation so a malformed CBOR array length header
            // cannot trigger an OOM allocation bomb.
            let cap = seq.size_hint().unwrap_or(0).min(4096);
            let mut out = Vec::with_capacity(cap);
            while let Some(byte) = seq.next_element::<u8>()? {
                out.push(byte);
            }
            Ok(out)
        }
    }

    struct FixedBytesVisitor<const N: usize>;

    impl<'de, const N: usize> Visitor<'de> for FixedBytesVisitor<N> {
        type Value = [u8; N];

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "{N} bytes")
        }

        fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<[u8; N], E> {
            v.try_into().map_err(|_| E::invalid_length(v.len(), &self))
        }

        fn visit_byte_buf<E: de::Error>(
            self,
            v: Vec<u8>,
        ) -> Result<[u8; N], E> {
            self.visit_bytes(&v)
        }

        fn visit_seq<A: SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<[u8; N], A::Error> {
            let mut out = [0u8; N];
            for (idx, slot) in out.iter_mut().enumerate() {
                *slot = seq
                    .next_element::<u8>()?
                    .ok_or_else(|| de::Error::invalid_length(idx, &self))?;
            }
            if seq.next_element::<u8>()?.is_some() {
                return Err(de::Error::invalid_length(N + 1, &self));
            }
            Ok(out)
        }
    }

    pub fn serialize_fixed<const N: usize, S: Serializer>(
        value: &[u8; N],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        if serializer.is_human_readable() {
            value.serialize(serializer)
        } else {
            serializer.serialize_bytes(value)
        }
    }

    pub fn deserialize_fixed<'de, const N: usize, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<[u8; N], D::Error> {
        if deserializer.is_human_readable() {
            deserializer.deserialize_seq(FixedBytesVisitor::<N>)
        } else {
            deserializer.deserialize_byte_buf(FixedBytesVisitor::<N>)
        }
    }

    /// `#[serde(with = "heiko_crdt::canonical::bytes::vec")]` for `Vec<u8>`.
    pub mod vec {
        use super::*;

        pub fn serialize<S: Serializer>(
            value: &[u8],
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            if serializer.is_human_readable() {
                value.serialize(serializer)
            } else {
                serializer.serialize_bytes(value)
            }
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Vec<u8>, D::Error> {
            if deserializer.is_human_readable() {
                deserializer.deserialize_seq(BytesVisitor)
            } else {
                deserializer.deserialize_byte_buf(BytesVisitor)
            }
        }
    }

    /// `#[serde(with = "heiko_crdt::canonical::bytes::opt_vec")]` for
    /// `Option<Vec<u8>>`.
    pub mod opt_vec {
        use super::*;

        struct BorrowedBytes<'a>(&'a [u8]);

        impl Serialize for BorrowedBytes<'_> {
            fn serialize<S: Serializer>(
                &self,
                serializer: S,
            ) -> Result<S::Ok, S::Error> {
                vec::serialize(self.0, serializer)
            }
        }

        pub fn serialize<S: Serializer>(
            value: &Option<Vec<u8>>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            match value {
                Some(bytes) => {
                    serializer.serialize_some(&BorrowedBytes(bytes.as_slice()))
                }
                None => serializer.serialize_none(),
            }
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<Vec<u8>>, D::Error> {
            Option::<ByteBuf>::deserialize(deserializer)
                .map(|opt| opt.map(ByteBuf::into_vec))
        }
    }

    /// `#[serde(with = "heiko_crdt::canonical::bytes::hash")]` for `Hash`.
    pub mod hash {
        use super::*;

        pub fn serialize<S: Serializer>(
            value: &Hash,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            serialize_fixed(value, serializer)
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Hash, D::Error> {
            deserialize_fixed(deserializer)
        }
    }

    /// `#[serde(with = "heiko_crdt::canonical::bytes::nibble_hashes")]` for
    /// `Vec<(u8, Hash)>`.
    pub mod nibble_hashes {
        use super::*;

        #[derive(Serialize)]
        struct EntryRef<'a>(u8, #[serde(with = "hash")] &'a Hash);

        #[derive(Deserialize)]
        struct EntryOwned(u8, #[serde(with = "hash")] Hash);

        pub fn serialize<S: Serializer>(
            entries: &[(u8, Hash)],
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            let mut seq = serializer.serialize_seq(Some(entries.len()))?;
            for (nibble, digest) in entries {
                seq.serialize_element(&EntryRef(*nibble, digest))?;
            }
            seq.end()
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Vec<(u8, Hash)>, D::Error> {
            let entries = Vec::<EntryOwned>::deserialize(deserializer)?;
            Ok(entries.into_iter().map(|e| (e.0, e.1)).collect())
        }
    }

    /// `#[serde(with = "heiko_crdt::canonical::bytes::vec_of_vecs")]` for
    /// `Vec<Vec<u8>>`.
    pub mod vec_of_vecs {
        use super::*;

        #[derive(Serialize)]
        struct ItemRef<'a>(#[serde(with = "vec")] &'a [u8]);

        pub fn serialize<S: Serializer>(
            items: &[Vec<u8>],
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            let mut seq = serializer.serialize_seq(Some(items.len()))?;
            for item in items {
                seq.serialize_element(&ItemRef(item.as_slice()))?;
            }
            seq.end()
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Vec<Vec<u8>>, D::Error> {
            let items = Vec::<ByteBuf>::deserialize(deserializer)?;
            Ok(items.into_iter().map(ByteBuf::into_vec).collect())
        }
    }

    /// `#[serde(with = "heiko_crdt::canonical::bytes::vec_of_pairs")]` for
    /// `Vec<(Vec<u8>, Vec<u8>)>`.
    pub mod vec_of_pairs {
        use super::*;

        pub type BytePair = (Vec<u8>, Vec<u8>);

        #[derive(Serialize)]
        struct PairRef<'a>(
            #[serde(with = "vec")] &'a [u8],
            #[serde(with = "vec")] &'a [u8],
        );

        #[derive(Deserialize)]
        struct PairOwned(ByteBuf, ByteBuf);

        pub fn serialize<S: Serializer>(
            pairs: &[BytePair],
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            let mut seq = serializer.serialize_seq(Some(pairs.len()))?;
            for (k, v) in pairs {
                seq.serialize_element(&PairRef(k.as_slice(), v.as_slice()))?;
            }
            seq.end()
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Vec<BytePair>, D::Error> {
            let pairs = Vec::<PairOwned>::deserialize(deserializer)?;
            Ok(pairs
                .into_iter()
                .map(|p| (p.0.into_vec(), p.1.into_vec()))
                .collect())
        }
    }
}

/// Computes the standard unkeyed 32-byte BLAKE3 hash of `bytes`.
pub fn blake3_hash(bytes: &[u8]) -> Hash {
    *blake3::hash(bytes).as_bytes()
}

/// Formats a 32-byte BLAKE3 digest as 64 lowercase hexadecimal characters.
pub fn hex_encode(hash: &Hash) -> String {
    hex::encode(hash)
}

/// Parses 64 lowercase or uppercase hex characters into a 32-byte BLAKE3 hash.
pub fn hex_decode(input: &str) -> Option<Hash> {
    let mut out = [0u8; 32];
    hex::decode_to_slice(input, &mut out).ok()?;
    Some(out)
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
    hash_value_with_size(value).map(|(hash, _)| hash)
}

/// Hashes a canonical value and reports the exact encoded input size.
pub fn hash_value_with_size<T: Serialize + ?Sized>(
    value: &T,
) -> Result<(Hash, usize), CanonicalError> {
    let bytes = encode(value)?;
    Ok((hash_domain(&DOMAIN_VALUE, &bytes), bytes.len()))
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
