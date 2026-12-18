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
/// BLAKE3 hasher as CBOR with zero intermediate buffer or JSON allocation.
///
/// Intended for in-process change-detection digests (such as UI view
/// revisions) over types that only implement `serde::Serialize`.
pub fn hash_serde<T: Serialize + ?Sized>(
    value: &T,
) -> Result<Hash, CanonicalError> {
    let mut hasher = blake3::Hasher::new_keyed(&DOMAIN_VALUE);
    let mut ser = minicbor_serde::Serializer::new(
        mc_encode::write::Writer::new(&mut hasher),
    );
    Normalized(value)
        .serialize(&mut ser)
        .map_err(|err| CanonicalError::Encode(err.to_string()))?;
    Ok(*hasher.finalize().as_bytes())
}

/// Normalizes `-0.0` to `+0.0` and `NaN` to a canonical quiet NaN across any
/// `serde::Serialize` value before handing off to an underlying serializer.
struct Normalized<'a, T: ?Sized>(&'a T);

impl<T: Serialize + ?Sized> Serialize for Normalized<'_, T> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        self.0.serialize(NormalizingSerializer(serializer))
    }
}

struct NormalizingSerializer<S>(S);

macro_rules! forward_primitive {
    ($($method:ident($ty:ty)),* $(,)?) => {
        $(
            fn $method(self, v: $ty) -> Result<S::Ok, S::Error> {
                self.0.$method(v)
            }
        )*
    };
}

impl<S: serde::Serializer> serde::Serializer for NormalizingSerializer<S> {
    type Ok = S::Ok;
    type Error = S::Error;
    type SerializeSeq = NormalizedCompound<S::SerializeSeq>;
    type SerializeTuple = NormalizedCompound<S::SerializeTuple>;
    type SerializeTupleStruct = NormalizedCompound<S::SerializeTupleStruct>;
    type SerializeTupleVariant = NormalizedCompound<S::SerializeTupleVariant>;
    type SerializeMap = NormalizedCompound<S::SerializeMap>;
    type SerializeStruct = NormalizedCompound<S::SerializeStruct>;
    type SerializeStructVariant = NormalizedCompound<S::SerializeStructVariant>;

    forward_primitive!(
        serialize_bool(bool),
        serialize_i8(i8),
        serialize_i16(i16),
        serialize_i32(i32),
        serialize_i64(i64),
        serialize_i128(i128),
        serialize_u8(u8),
        serialize_u16(u16),
        serialize_u32(u32),
        serialize_u64(u64),
        serialize_u128(u128),
        serialize_char(char),
        serialize_str(&str),
        serialize_bytes(&[u8]),
    );

    fn serialize_f32(self, v: f32) -> Result<S::Ok, S::Error> {
        let v = if v.is_nan() {
            f32::from_bits(0x7fc0_0000)
        } else if v == 0.0 {
            0.0
        } else {
            v
        };
        self.0.serialize_f32(v)
    }

    fn serialize_f64(self, v: f64) -> Result<S::Ok, S::Error> {
        let v = if v.is_nan() {
            f64::from_bits(0x7ff8_0000_0000_0000)
        } else if v == 0.0 {
            0.0
        } else {
            v
        };
        self.0.serialize_f64(v)
    }

    fn serialize_none(self) -> Result<S::Ok, S::Error> {
        self.0.serialize_none()
    }

    fn serialize_some<T: Serialize + ?Sized>(
        self,
        value: &T,
    ) -> Result<S::Ok, S::Error> {
        self.0.serialize_some(&Normalized(value))
    }

    fn serialize_unit(self) -> Result<S::Ok, S::Error> {
        self.0.serialize_unit()
    }

    fn serialize_unit_struct(
        self,
        name: &'static str,
    ) -> Result<S::Ok, S::Error> {
        self.0.serialize_unit_struct(name)
    }

    fn serialize_unit_variant(
        self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
    ) -> Result<S::Ok, S::Error> {
        self.0.serialize_unit_variant(name, variant_index, variant)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<S::Ok, S::Error> {
        self.0.serialize_newtype_struct(name, &Normalized(value))
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<S::Ok, S::Error> {
        self.0.serialize_newtype_variant(
            name,
            variant_index,
            variant,
            &Normalized(value),
        )
    }

    fn serialize_seq(
        self,
        len: Option<usize>,
    ) -> Result<Self::SerializeSeq, S::Error> {
        self.0.serialize_seq(len).map(NormalizedCompound)
    }

    fn serialize_tuple(
        self,
        len: usize,
    ) -> Result<Self::SerializeTuple, S::Error> {
        self.0.serialize_tuple(len).map(NormalizedCompound)
    }

    fn serialize_tuple_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleStruct, S::Error> {
        self.0
            .serialize_tuple_struct(name, len)
            .map(NormalizedCompound)
    }

    fn serialize_tuple_variant(
        self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleVariant, S::Error> {
        self.0
            .serialize_tuple_variant(name, variant_index, variant, len)
            .map(NormalizedCompound)
    }

    fn serialize_map(
        self,
        len: Option<usize>,
    ) -> Result<Self::SerializeMap, S::Error> {
        self.0.serialize_map(len).map(NormalizedCompound)
    }

    fn serialize_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStruct, S::Error> {
        self.0.serialize_struct(name, len).map(NormalizedCompound)
    }

    fn serialize_struct_variant(
        self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStructVariant, S::Error> {
        self.0
            .serialize_struct_variant(name, variant_index, variant, len)
            .map(NormalizedCompound)
    }

    fn is_human_readable(&self) -> bool {
        self.0.is_human_readable()
    }
}

struct NormalizedCompound<C>(C);

macro_rules! impl_normalized_compound {
    ($trait:ident, $method:ident) => {
        impl<C: serde::ser::$trait> serde::ser::$trait
            for NormalizedCompound<C>
        {
            type Ok = C::Ok;
            type Error = C::Error;

            fn $method<T: Serialize + ?Sized>(
                &mut self,
                value: &T,
            ) -> Result<(), C::Error> {
                self.0.$method(&Normalized(value))
            }

            fn end(self) -> Result<C::Ok, C::Error> {
                self.0.end()
            }
        }
    };
}

impl_normalized_compound!(SerializeSeq, serialize_element);
impl_normalized_compound!(SerializeTuple, serialize_element);
impl_normalized_compound!(SerializeTupleStruct, serialize_field);
impl_normalized_compound!(SerializeTupleVariant, serialize_field);

impl<C: serde::ser::SerializeMap> serde::ser::SerializeMap
    for NormalizedCompound<C>
{
    type Ok = C::Ok;
    type Error = C::Error;

    fn serialize_key<T: Serialize + ?Sized>(
        &mut self,
        key: &T,
    ) -> Result<(), C::Error> {
        self.0.serialize_key(&Normalized(key))
    }

    fn serialize_value<T: Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> Result<(), C::Error> {
        self.0.serialize_value(&Normalized(value))
    }

    fn end(self) -> Result<C::Ok, C::Error> {
        self.0.end()
    }
}

macro_rules! impl_normalized_struct_compound {
    ($trait:ident) => {
        impl<C: serde::ser::$trait> serde::ser::$trait
            for NormalizedCompound<C>
        {
            type Ok = C::Ok;
            type Error = C::Error;

            fn serialize_field<T: Serialize + ?Sized>(
                &mut self,
                key: &'static str,
                value: &T,
            ) -> Result<(), C::Error> {
                self.0.serialize_field(key, &Normalized(value))
            }

            fn end(self) -> Result<C::Ok, C::Error> {
                self.0.end()
            }
        }
    };
}

impl_normalized_struct_compound!(SerializeStruct);
impl_normalized_struct_compound!(SerializeStructVariant);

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
        assert_eq!(
            hash_serde(&vec![-0.0f64]).unwrap(),
            hash_serde(&vec![0.0f64]).unwrap(),
        );
        assert_eq!(
            hash_serde(&(-0.0f32)).unwrap(),
            hash_serde(&0.0f32).unwrap(),
        );
    }
}
