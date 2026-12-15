//! Deterministic binary CBOR encoding (via `minicbor`) and domain-separated
//! BLAKE3 hashing.
//!
//! Every replicated value and wire frame uses one compact binary CBOR
//! representation across the wire, on disk, and as input to BLAKE3 hashes.

use std::sync::LazyLock;

use minicbor::{
    Decode,
    Decoder,
    Encode,
    Encoder,
    decode as mc_decode,
    encode as mc_encode,
};
use serde::{Deserialize, Serialize};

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

/// Errors produced when encoding or decoding binary CBOR.
#[derive(Debug, thiserror::Error)]
pub enum CanonicalError {
    #[error("CBOR serialization failed: {0}")]
    Encode(String),
    #[error("CBOR deserialization failed: {0}")]
    Decode(String),
}

/// Encodes `value` directly into deterministic binary CBOR.
pub fn encode<T: Encode<()> + ?Sized>(
    value: &T,
) -> Result<Vec<u8>, CanonicalError> {
    minicbor::to_vec(value)
        .map_err(|err| CanonicalError::Encode(err.to_string()))
}

/// Decodes `bytes` from binary CBOR into `T`, rejecting any trailing bytes.
pub fn decode<T: for<'b> Decode<'b, ()>>(
    bytes: &[u8],
) -> Result<T, CanonicalError> {
    let mut decoder = Decoder::new(bytes);
    let value = T::decode(&mut decoder, &mut ())
        .map_err(|err| CanonicalError::Decode(err.to_string()))?;
    if decoder.position() != bytes.len() {
        return Err(CanonicalError::Decode(format!(
            "unexpected {} trailing byte(s) after CBOR item",
            bytes.len() - decoder.position()
        )));
    }
    Ok(value)
}

/// Opaque owned byte buffer encoded as a native CBOR byte string (`bstr`).
pub mod bytes {
    use super::*;

    /// Owned byte buffer serialized as a CBOR byte string (`bstr`).
    #[derive(
        Debug,
        Clone,
        Default,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        Serialize,
        Deserialize,
    )]
    #[serde(transparent)]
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

        /// Encodes `value` directly into a binary CBOR [`ByteBuf`].
        pub fn encode<T: Encode<()> + ?Sized>(
            value: &T,
        ) -> Result<Self, CanonicalError> {
            super::encode(value).map(Self)
        }

        /// Decodes this buffer as binary CBOR using [`super::decode`].
        pub fn decode<T: for<'b> Decode<'b, ()>>(
            &self,
        ) -> Result<T, CanonicalError> {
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

    impl<C> Encode<C> for ByteBuf {
        fn encode<W: mc_encode::Write>(
            &self,
            e: &mut Encoder<W>,
            _ctx: &mut C,
        ) -> Result<(), mc_encode::Error<W::Error>> {
            e.bytes(&self.0)?;
            Ok(())
        }
    }

    impl<'b, C> Decode<'b, C> for ByteBuf {
        fn decode(
            d: &mut Decoder<'b>,
            _ctx: &mut C,
        ) -> Result<Self, mc_decode::Error> {
            Ok(Self(d.bytes()?.to_vec()))
        }
    }
}

/// `minicbor` field adapters for composite byte collections and UUIDs.
pub mod cbor {
    use super::*;

    /// `#[cbor(with = "heiko_crdt::canonical::cbor::vec_of_vecs")]` for
    /// `Vec<Vec<u8>>`.
    pub mod vec_of_vecs {
        use super::*;

        pub fn encode<C, W: mc_encode::Write>(
            items: &[Vec<u8>],
            e: &mut Encoder<W>,
            _ctx: &mut C,
        ) -> Result<(), mc_encode::Error<W::Error>> {
            e.array(items.len() as u64)?;
            for item in items {
                e.bytes(item)?;
            }
            Ok(())
        }

        pub fn decode<'b, C>(
            d: &mut Decoder<'b>,
            _ctx: &mut C,
        ) -> Result<Vec<Vec<u8>>, mc_decode::Error> {
            let len = d.array()?;
            let mut out = Vec::new();
            match len {
                Some(n) => {
                    for _ in 0..n {
                        out.push(d.bytes()?.to_vec());
                    }
                }
                None => {
                    while d.datatype()? != minicbor::data::Type::Break {
                        out.push(d.bytes()?.to_vec());
                    }
                    d.skip()?;
                }
            }
            Ok(out)
        }
    }

    /// `#[cbor(with = "heiko_crdt::canonical::cbor::vec_of_pairs")]` for
    /// `Vec<(Vec<u8>, Vec<u8>)>`.
    pub mod vec_of_pairs {
        use super::*;

        pub type BytePair = (Vec<u8>, Vec<u8>);

        pub fn encode<C, W: mc_encode::Write>(
            pairs: &[BytePair],
            e: &mut Encoder<W>,
            _ctx: &mut C,
        ) -> Result<(), mc_encode::Error<W::Error>> {
            e.array(pairs.len() as u64)?;
            for (k, v) in pairs {
                e.array(2)?.bytes(k)?.bytes(v)?;
            }
            Ok(())
        }

        pub fn decode<'b, C>(
            d: &mut Decoder<'b>,
            _ctx: &mut C,
        ) -> Result<Vec<BytePair>, mc_decode::Error> {
            let len = d.array()?;
            let mut out = Vec::new();
            match len {
                Some(n) => {
                    for _ in 0..n {
                        if d.array()? != Some(2) {
                            return Err(mc_decode::Error::message(
                                "expected 2-element byte pair",
                            ));
                        }
                        let k = d.bytes()?.to_vec();
                        let v = d.bytes()?.to_vec();
                        out.push((k, v));
                    }
                }
                None => {
                    while d.datatype()? != minicbor::data::Type::Break {
                        if d.array()? != Some(2) {
                            return Err(mc_decode::Error::message(
                                "expected 2-element byte pair",
                            ));
                        }
                        let k = d.bytes()?.to_vec();
                        let v = d.bytes()?.to_vec();
                        out.push((k, v));
                    }
                    d.skip()?;
                }
            }
            Ok(out)
        }
    }

    /// `#[cbor(with = "heiko_crdt::canonical::cbor::nibble_hashes")]` for
    /// `Vec<(u8, Hash)>`.
    pub mod nibble_hashes {
        use super::*;

        pub fn encode<C, W: mc_encode::Write>(
            entries: &[(u8, Hash)],
            e: &mut Encoder<W>,
            _ctx: &mut C,
        ) -> Result<(), mc_encode::Error<W::Error>> {
            e.array(entries.len() as u64)?;
            for (nibble, digest) in entries {
                e.array(2)?.u8(*nibble)?.bytes(digest)?;
            }
            Ok(())
        }

        pub fn decode<'b, C>(
            d: &mut Decoder<'b>,
            _ctx: &mut C,
        ) -> Result<Vec<(u8, Hash)>, mc_decode::Error> {
            let len = d.array()?;
            let mut out = Vec::new();
            let read_one =
                |d: &mut Decoder<'b>| -> Result<(u8, Hash), mc_decode::Error> {
                    if d.array()? != Some(2) {
                        return Err(mc_decode::Error::message(
                            "expected 2-element nibble hash",
                        ));
                    }
                    let nibble = d.u8()?;
                    let bytes = d.bytes()?;
                    let digest: Hash = bytes.try_into().map_err(|_| {
                        mc_decode::Error::message("expected 32-byte hash")
                    })?;
                    Ok((nibble, digest))
                };
            match len {
                Some(n) => {
                    for _ in 0..n {
                        out.push(read_one(d)?);
                    }
                }
                None => {
                    while d.datatype()? != minicbor::data::Type::Break {
                        out.push(read_one(d)?);
                    }
                    d.skip()?;
                }
            }
            Ok(out)
        }
    }

    /// `#[cbor(with = "heiko_crdt::canonical::cbor::uuid")]` for `uuid::Uuid`.
    pub mod uuid {
        use super::*;

        pub fn encode<C, W: mc_encode::Write>(
            value: &::uuid::Uuid,
            e: &mut Encoder<W>,
            _ctx: &mut C,
        ) -> Result<(), mc_encode::Error<W::Error>> {
            e.bytes(value.as_bytes())?;
            Ok(())
        }

        pub fn decode<'b, C>(
            d: &mut Decoder<'b>,
            _ctx: &mut C,
        ) -> Result<::uuid::Uuid, mc_decode::Error> {
            let bytes = d.bytes()?;
            ::uuid::Uuid::from_slice(bytes)
                .map_err(|_| mc_decode::Error::message("expected 16-byte UUID"))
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

/// Computes the canonical BLAKE3 hash of any `minicbor::Encode` value under
/// [`DOMAIN_VALUE`].
pub fn hash_value<T: Encode<()> + ?Sized>(
    value: &T,
) -> Result<Hash, CanonicalError> {
    hash_value_with_size(value).map(|(hash, _)| hash)
}

/// Hashes a canonical value and reports the exact encoded input size.
pub fn hash_value_with_size<T: Encode<()> + ?Sized>(
    value: &T,
) -> Result<(Hash, usize), CanonicalError> {
    let bytes = encode(value)?;
    Ok((hash_domain(&DOMAIN_VALUE, &bytes), bytes.len()))
}

/// Streams any `serde::Serialize` value directly into a domain-separated
/// BLAKE3 hasher with zero intermediate buffer or JSON allocation.
///
/// Intended for in-process change-detection digests (such as UI view
/// revisions) over types that only implement `serde::Serialize`.
pub fn hash_serde<T: Serialize + ?Sized>(
    value: &T,
) -> Result<Hash, CanonicalError> {
    let mut ser = Blake3Serializer(blake3::Hasher::new_keyed(&DOMAIN_VALUE));
    value
        .serialize(&mut ser)
        .map_err(|err| CanonicalError::Encode(err.0))?;
    Ok(*ser.0.finalize().as_bytes())
}

#[derive(Debug)]
struct SerError(String);

impl std::fmt::Display for SerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SerError {}

impl serde::ser::Error for SerError {
    fn custom<T: std::fmt::Display>(msg: T) -> Self {
        Self(msg.to_string())
    }
}

struct Blake3Serializer(blake3::Hasher);

impl Blake3Serializer {
    #[inline]
    fn tag(&mut self, tag: u8) {
        self.0.update(&[tag]);
    }

    #[inline]
    fn len_prefixed(&mut self, bytes: &[u8]) {
        self.0.update(&(bytes.len() as u64).to_le_bytes());
        self.0.update(bytes);
    }
}

impl<'a> serde::Serializer for &'a mut Blake3Serializer {
    type Ok = ();
    type Error = SerError;
    type SerializeSeq = Self;
    type SerializeTuple = Self;
    type SerializeTupleStruct = Self;
    type SerializeTupleVariant = Self;
    type SerializeMap = Self;
    type SerializeStruct = Self;
    type SerializeStructVariant = Self;

    fn serialize_bool(self, v: bool) -> Result<(), SerError> {
        self.tag(0x01);
        self.0.update(&[u8::from(v)]);
        Ok(())
    }

    fn serialize_i8(self, v: i8) -> Result<(), SerError> {
        self.tag(0x02);
        self.0.update(&v.to_le_bytes());
        Ok(())
    }

    fn serialize_i16(self, v: i16) -> Result<(), SerError> {
        self.tag(0x03);
        self.0.update(&v.to_le_bytes());
        Ok(())
    }

    fn serialize_i32(self, v: i32) -> Result<(), SerError> {
        self.tag(0x04);
        self.0.update(&v.to_le_bytes());
        Ok(())
    }

    fn serialize_i64(self, v: i64) -> Result<(), SerError> {
        self.tag(0x05);
        self.0.update(&v.to_le_bytes());
        Ok(())
    }

    fn serialize_i128(self, v: i128) -> Result<(), SerError> {
        self.tag(0x06);
        self.0.update(&v.to_le_bytes());
        Ok(())
    }

    fn serialize_u8(self, v: u8) -> Result<(), SerError> {
        self.tag(0x07);
        self.0.update(&v.to_le_bytes());
        Ok(())
    }

    fn serialize_u16(self, v: u16) -> Result<(), SerError> {
        self.tag(0x08);
        self.0.update(&v.to_le_bytes());
        Ok(())
    }

    fn serialize_u32(self, v: u32) -> Result<(), SerError> {
        self.tag(0x09);
        self.0.update(&v.to_le_bytes());
        Ok(())
    }

    fn serialize_u64(self, v: u64) -> Result<(), SerError> {
        self.tag(0x0a);
        self.0.update(&v.to_le_bytes());
        Ok(())
    }

    fn serialize_u128(self, v: u128) -> Result<(), SerError> {
        self.tag(0x0b);
        self.0.update(&v.to_le_bytes());
        Ok(())
    }

    fn serialize_f32(self, v: f32) -> Result<(), SerError> {
        self.tag(0x0c);
        let bits = if v.is_nan() {
            0x7fc0_0000u32
        } else if v == 0.0 {
            0.0f32.to_bits()
        } else {
            v.to_bits()
        };
        self.0.update(&bits.to_le_bytes());
        Ok(())
    }

    fn serialize_f64(self, v: f64) -> Result<(), SerError> {
        self.tag(0x0d);
        let bits = if v.is_nan() {
            0x7ff8_0000_0000_0000u64
        } else if v == 0.0 {
            0.0f64.to_bits()
        } else {
            v.to_bits()
        };
        self.0.update(&bits.to_le_bytes());
        Ok(())
    }

    fn serialize_char(self, v: char) -> Result<(), SerError> {
        self.tag(0x0e);
        self.0.update(&(v as u32).to_le_bytes());
        Ok(())
    }

    fn serialize_str(self, v: &str) -> Result<(), SerError> {
        self.tag(0x0f);
        self.len_prefixed(v.as_bytes());
        Ok(())
    }

    fn serialize_bytes(self, v: &[u8]) -> Result<(), SerError> {
        self.tag(0x10);
        self.len_prefixed(v);
        Ok(())
    }

    fn serialize_none(self) -> Result<(), SerError> {
        self.tag(0x11);
        Ok(())
    }

    fn serialize_some<T: Serialize + ?Sized>(
        self,
        value: &T,
    ) -> Result<(), SerError> {
        self.tag(0x12);
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<(), SerError> {
        self.tag(0x13);
        Ok(())
    }

    fn serialize_unit_struct(self, name: &'static str) -> Result<(), SerError> {
        self.tag(0x14);
        self.len_prefixed(name.as_bytes());
        Ok(())
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        variant_index: u32,
        variant: &'static str,
    ) -> Result<(), SerError> {
        self.tag(0x15);
        self.0.update(&variant_index.to_le_bytes());
        self.len_prefixed(variant.as_bytes());
        Ok(())
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<(), SerError> {
        self.tag(0x16);
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        variant_index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<(), SerError> {
        self.tag(0x17);
        self.0.update(&variant_index.to_le_bytes());
        self.len_prefixed(variant.as_bytes());
        value.serialize(self)
    }

    fn serialize_seq(
        self,
        _len: Option<usize>,
    ) -> Result<Self::SerializeSeq, SerError> {
        self.tag(0x18);
        Ok(self)
    }

    fn serialize_tuple(
        self,
        _len: usize,
    ) -> Result<Self::SerializeTuple, SerError> {
        self.tag(0x1a);
        Ok(self)
    }

    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleStruct, SerError> {
        self.tag(0x1c);
        Ok(self)
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        variant_index: u32,
        variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleVariant, SerError> {
        self.tag(0x1d);
        self.0.update(&variant_index.to_le_bytes());
        self.len_prefixed(variant.as_bytes());
        Ok(self)
    }

    fn serialize_map(
        self,
        _len: Option<usize>,
    ) -> Result<Self::SerializeMap, SerError> {
        self.tag(0x1e);
        Ok(self)
    }

    fn serialize_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStruct, SerError> {
        self.tag(0x20);
        Ok(self)
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        variant_index: u32,
        variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStructVariant, SerError> {
        self.tag(0x21);
        self.0.update(&variant_index.to_le_bytes());
        self.len_prefixed(variant.as_bytes());
        Ok(self)
    }
}

impl serde::ser::SerializeSeq for &mut Blake3Serializer {
    type Ok = ();
    type Error = SerError;

    fn serialize_element<T: Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> Result<(), SerError> {
        self.tag(0xfe);
        value.serialize(&mut **self)
    }

    fn end(self) -> Result<(), SerError> {
        self.tag(0xff);
        Ok(())
    }
}

impl serde::ser::SerializeTuple for &mut Blake3Serializer {
    type Ok = ();
    type Error = SerError;

    fn serialize_element<T: Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> Result<(), SerError> {
        self.tag(0xfe);
        value.serialize(&mut **self)
    }

    fn end(self) -> Result<(), SerError> {
        self.tag(0xff);
        Ok(())
    }
}

impl serde::ser::SerializeTupleStruct for &mut Blake3Serializer {
    type Ok = ();
    type Error = SerError;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> Result<(), SerError> {
        self.tag(0xfe);
        value.serialize(&mut **self)
    }

    fn end(self) -> Result<(), SerError> {
        self.tag(0xff);
        Ok(())
    }
}

impl serde::ser::SerializeTupleVariant for &mut Blake3Serializer {
    type Ok = ();
    type Error = SerError;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> Result<(), SerError> {
        self.tag(0xfe);
        value.serialize(&mut **self)
    }

    fn end(self) -> Result<(), SerError> {
        self.tag(0xff);
        Ok(())
    }
}

impl serde::ser::SerializeMap for &mut Blake3Serializer {
    type Ok = ();
    type Error = SerError;

    fn serialize_key<T: Serialize + ?Sized>(
        &mut self,
        key: &T,
    ) -> Result<(), SerError> {
        self.tag(0xfc);
        key.serialize(&mut **self)
    }

    fn serialize_value<T: Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> Result<(), SerError> {
        self.tag(0xfd);
        value.serialize(&mut **self)
    }

    fn end(self) -> Result<(), SerError> {
        self.tag(0xff);
        Ok(())
    }
}

impl serde::ser::SerializeStruct for &mut Blake3Serializer {
    type Ok = ();
    type Error = SerError;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), SerError> {
        self.tag(0xfc);
        self.len_prefixed(key.as_bytes());
        self.tag(0xfd);
        value.serialize(&mut **self)
    }

    fn end(self) -> Result<(), SerError> {
        self.tag(0xff);
        Ok(())
    }
}

impl serde::ser::SerializeStructVariant for &mut Blake3Serializer {
    type Ok = ();
    type Error = SerError;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), SerError> {
        self.tag(0xfc);
        self.len_prefixed(key.as_bytes());
        self.tag(0xfd);
        value.serialize(&mut **self)
    }

    fn end(self) -> Result<(), SerError> {
        self.tag(0xff);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_serde_is_collision_resistant_and_normalizes_zero() {
        assert_ne!(
            hash_serde(&["a", "bc"]).unwrap(),
            hash_serde(&["ab", "c"]).unwrap(),
        );
        assert_ne!(
            hash_serde(&Option::<()>::None).unwrap(),
            hash_serde(&Some(())).unwrap(),
        );
        assert_eq!(
            hash_serde(&(-0.0f64)).unwrap(),
            hash_serde(&0.0f64).unwrap(),
        );
    }
}
