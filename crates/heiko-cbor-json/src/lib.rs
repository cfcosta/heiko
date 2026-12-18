//! `minicbor` `with = "..."` codecs for `serde_json` values encoded as native
//! CBOR data items (null, bool, integer, float, text string, array, map)
//! rather than UTF-8 JSON wrapped inside a byte string.
//!
//! The bytes are a wire and storage format: the tests below pin them
//! for each codec.

use std::collections::BTreeMap;

use minicbor::{
    Decoder,
    Encoder,
    data::Type,
    decode as mc_decode,
    encode as mc_encode,
};
use serde_json::{Map, Number, Value};

/// Maximum nesting depth allowed when decoding arbitrary CBOR into a
/// `serde_json::Value` so malformed input cannot overflow the stack.
const MAX_DEPTH: usize = 64;

pub fn encode<C, W: mc_encode::Write>(
    v: &Value,
    e: &mut Encoder<W>,
    _ctx: &mut C,
) -> Result<(), mc_encode::Error<W::Error>> {
    encode_value(v, e)
}

pub fn decode<C>(
    d: &mut Decoder<'_>,
    _ctx: &mut C,
) -> Result<Value, mc_decode::Error> {
    decode_value(d, 0)
}

fn encode_value<W: mc_encode::Write>(
    v: &Value,
    e: &mut Encoder<W>,
) -> Result<(), mc_encode::Error<W::Error>> {
    match v {
        Value::Null => {
            e.null()?;
        }
        Value::Bool(b) => {
            e.bool(*b)?;
        }
        Value::Number(n) => {
            if let Some(u) = n.as_u64() {
                e.u64(u)?;
            } else if let Some(i) = n.as_i64() {
                e.i64(i)?;
            } else if let Some(f) = n.as_f64() {
                e.f64(if f == 0.0 { 0.0 } else { f })?;
            } else {
                return Err(mc_encode::Error::message(
                    "unsupported JSON number representation",
                ));
            }
        }
        Value::String(s) => {
            e.str(s)?;
        }
        Value::Array(items) => {
            e.array(items.len() as u64)?;
            for item in items {
                encode_value(item, e)?;
            }
        }
        Value::Object(map) => {
            e.map(map.len() as u64)?;
            for (k, val) in map {
                e.str(k)?;
                encode_value(val, e)?;
            }
        }
    }
    Ok(())
}

/// Reads a CBOR array of either length form, one `item` per element.
fn decode_items<'b, T>(
    d: &mut Decoder<'b>,
    mut item: impl FnMut(&mut Decoder<'b>) -> Result<T, mc_decode::Error>,
) -> Result<Vec<T>, mc_decode::Error> {
    let mut items = Vec::new();
    match d.array()? {
        Some(n) => {
            for _ in 0..n {
                items.push(item(d)?);
            }
        }
        None => {
            while d.datatype()? != Type::Break {
                items.push(item(d)?);
            }
            d.skip()?;
        }
    }
    Ok(items)
}

/// Reads a text-keyed CBOR map of either length form: `value` reads
/// each entry's value and `put` takes the entry.
fn decode_entries<'b, T>(
    d: &mut Decoder<'b>,
    mut value: impl FnMut(&mut Decoder<'b>) -> Result<T, mc_decode::Error>,
    mut put: impl FnMut(String, T) -> Result<(), mc_decode::Error>,
) -> Result<(), mc_decode::Error> {
    match d.map()? {
        Some(n) => {
            for _ in 0..n {
                let k = d.str()?.to_owned();
                let v = value(d)?;
                put(k, v)?;
            }
        }
        None => {
            while d.datatype()? != Type::Break {
                let k = d.str()?.to_owned();
                let v = value(d)?;
                put(k, v)?;
            }
            d.skip()?;
        }
    }
    Ok(())
}

/// Writes a text-keyed CBOR map, each value by `value`.
fn encode_entries<'a, T: 'a, W: mc_encode::Write>(
    entries: impl ExactSizeIterator<Item = (&'a String, &'a T)>,
    e: &mut Encoder<W>,
    mut value: impl FnMut(
        &T,
        &mut Encoder<W>,
    ) -> Result<(), mc_encode::Error<W::Error>>,
) -> Result<(), mc_encode::Error<W::Error>> {
    e.map(entries.len() as u64)?;
    for (k, v) in entries {
        e.str(k)?;
        value(v, e)?;
    }
    Ok(())
}

fn decode_value(
    d: &mut Decoder<'_>,
    depth: usize,
) -> Result<Value, mc_decode::Error> {
    if depth > MAX_DEPTH {
        return Err(mc_decode::Error::message(
            "CBOR value exceeds maximum nesting depth",
        ));
    }
    match d.datatype()? {
        Type::Null | Type::Undefined => {
            d.skip()?;
            Ok(Value::Null)
        }
        Type::Bool => Ok(Value::Bool(d.bool()?)),
        Type::U8 | Type::U16 | Type::U32 | Type::U64 => {
            Ok(Value::Number(d.u64()?.into()))
        }
        Type::I8 | Type::I16 | Type::I32 | Type::I64 => {
            Ok(Value::Number(d.i64()?.into()))
        }
        Type::F16 | Type::F32 | Type::F64 => {
            let f = d.f64()?;
            Number::from_f64(f).map(Value::Number).ok_or_else(|| {
                mc_decode::Error::message("non-finite float in JSON value")
            })
        }
        Type::String => Ok(Value::String(d.str()?.to_owned())),
        Type::StringIndef => {
            let mut s = String::new();
            for chunk in d.str_iter()? {
                s.push_str(chunk?);
            }
            Ok(Value::String(s))
        }
        Type::Array | Type::ArrayIndef => {
            decode_items(d, |d| decode_value(d, depth + 1)).map(Value::Array)
        }
        Type::Map | Type::MapIndef => {
            let map = decode_map(d, depth + 1)?;
            Ok(Value::Object(map))
        }
        other => Err(mc_decode::Error::message(format!(
            "unsupported CBOR type {other:?} for JSON value"
        ))),
    }
}

fn decode_map(
    d: &mut Decoder<'_>,
    depth: usize,
) -> Result<Map<String, Value>, mc_decode::Error> {
    if depth > MAX_DEPTH {
        return Err(mc_decode::Error::message(
            "CBOR map exceeds maximum nesting depth",
        ));
    }
    let mut map = Map::new();
    decode_entries(
        d,
        |d| decode_value(d, depth),
        |k, v| {
            map.insert(k, v);
            Ok(())
        },
    )?;
    Ok(map)
}

/// Codec for `Option<serde_json::Value>`.
///
/// Encodes `None` as a 0-element CBOR array (`[]`) and `Some(val)` as a
/// 1-element CBOR array (`[val]`) so `None` and `Some(Value::Null)` remain
/// cleanly distinguishable while keeping `val` native CBOR.
pub mod option {
    use super::*;

    pub fn encode<C, W: mc_encode::Write>(
        v: &Option<Value>,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), mc_encode::Error<W::Error>> {
        match v {
            None => {
                e.array(0)?;
                Ok(())
            }
            Some(val) => {
                e.array(1)?;
                super::encode(val, e, ctx)
            }
        }
    }

    pub fn decode<C>(
        d: &mut Decoder<'_>,
        ctx: &mut C,
    ) -> Result<Option<Value>, mc_decode::Error> {
        match d.array()? {
            Some(0) => Ok(None),
            Some(1) => super::decode(d, ctx).map(Some),
            _ => Err(mc_decode::Error::message(
                "expected 0- or 1-element CBOR array for Option<Value>",
            )),
        }
    }
}

/// Codec for `serde_json::Map<String, serde_json::Value>` as a native CBOR map.
pub mod map {
    use super::*;

    pub fn encode<C, W: mc_encode::Write>(
        v: &Map<String, Value>,
        e: &mut Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), mc_encode::Error<W::Error>> {
        encode_entries(v.iter(), e, encode_value)
    }

    pub fn decode<C>(
        d: &mut Decoder<'_>,
        _ctx: &mut C,
    ) -> Result<Map<String, Value>, mc_decode::Error> {
        decode_map(d, 0)
    }
}

/// Codec for `Vec<serde_json::Value>` as a native CBOR array.
pub mod vec {
    use super::*;

    pub fn encode<C, W: mc_encode::Write>(
        v: &[Value],
        e: &mut Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), mc_encode::Error<W::Error>> {
        e.array(v.len() as u64)?;
        for item in v {
            encode_value(item, e)?;
        }
        Ok(())
    }

    pub fn decode<C>(
        d: &mut Decoder<'_>,
        _ctx: &mut C,
    ) -> Result<Vec<Value>, mc_decode::Error> {
        decode_items(d, |d| decode_value(d, 0))
    }
}

/// Codec for `BTreeMap<String, serde_json::Value>` as a native CBOR map.
/// Of a key written twice, the last value is kept.
pub mod btree {
    use super::*;

    pub fn encode<C, W: mc_encode::Write>(
        v: &BTreeMap<String, Value>,
        e: &mut Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), mc_encode::Error<W::Error>> {
        encode_entries(v.iter(), e, encode_value)
    }

    pub fn decode<C>(
        d: &mut Decoder<'_>,
        _ctx: &mut C,
    ) -> Result<BTreeMap<String, Value>, mc_decode::Error> {
        let mut out = BTreeMap::new();
        decode_entries(
            d,
            |d| decode_value(d, 0),
            |k, v| {
                out.insert(k, v);
                Ok(())
            },
        )?;
        Ok(out)
    }

    /// Codec for a map of such maps, as a CBOR map of CBOR maps.
    pub mod nested {
        use super::*;

        pub fn encode<C, W: mc_encode::Write>(
            v: &BTreeMap<String, BTreeMap<String, Value>>,
            e: &mut Encoder<W>,
            _ctx: &mut C,
        ) -> Result<(), mc_encode::Error<W::Error>> {
            encode_entries(v.iter(), e, |inner, e| {
                encode_entries(inner.iter(), e, encode_value)
            })
        }

        pub fn decode<C>(
            d: &mut Decoder<'_>,
            ctx: &mut C,
        ) -> Result<BTreeMap<String, BTreeMap<String, Value>>, mc_decode::Error>
        {
            let mut out = BTreeMap::new();
            decode_entries(
                d,
                |d| super::decode(d, ctx),
                |k, v| {
                    out.insert(k, v);
                    Ok(())
                },
            )?;
            Ok(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use minicbor::{Decode, Encode};
    use serde_json::{Map, Value, json};

    #[derive(Debug, PartialEq, Encode, Decode)]
    struct Holder {
        #[cbor(n(0), with = "super")]
        value: Value,
        #[cbor(n(1), with = "super::option")]
        opt: Option<Value>,
        #[cbor(n(2), with = "super::map")]
        map: Map<String, Value>,
    }

    #[test]
    fn round_trips_all_json_variants_as_native_cbor() {
        let val = json!({
            "null": null,
            "bool_t": true,
            "bool_f": false,
            "pos": 42,
            "neg": -7,
            "float": 3.25,
            "text": "hello",
            "nested": [1, {"a": "b"}, [true, null]],
        });
        let mut map = Map::new();
        map.insert("k".into(), json!([1, 2, 3]));
        let h = Holder {
            value: val.clone(),
            opt: Some(Value::Null),
            map,
        };
        let bytes = minicbor::to_vec(&h).unwrap();
        // Verify the first field is a native CBOR map, not a JSON bstr.
        let mut d = minicbor::Decoder::new(&bytes);
        assert_eq!(d.array().unwrap(), Some(3));
        assert_eq!(d.datatype().unwrap(), minicbor::data::Type::Map);

        let back: Holder = minicbor::decode(&bytes).unwrap();
        assert_eq!(back, h);
    }

    #[test]
    fn option_distinguishes_none_from_some_null() {
        let none_h = Holder {
            value: Value::Null,
            opt: None,
            map: Map::new(),
        };
        let some_null_h = Holder {
            value: Value::Null,
            opt: Some(Value::Null),
            map: Map::new(),
        };
        let b_none = minicbor::to_vec(&none_h).unwrap();
        let b_some = minicbor::to_vec(&some_null_h).unwrap();
        assert_ne!(b_none, b_some);
        assert_eq!(minicbor::decode::<Holder>(&b_none).unwrap(), none_h);
        assert_eq!(minicbor::decode::<Holder>(&b_some).unwrap(), some_null_h);
    }

    #[test]
    fn rejects_excessive_nesting_depth() {
        // 70 nested 1-element CBOR arrays (0x81) followed by null (0xf6).
        let mut bytes = vec![0x81; 70];
        bytes.push(0xf6);
        let mut d = minicbor::Decoder::new(&bytes);
        assert!(super::decode(&mut d, &mut ()).is_err());
    }

    /// One field through one codec, so the bytes after the one-element
    /// array head (`0x81`) are the codec's own.
    macro_rules! one {
        ($name:ident, $ty:ty, $with:literal) => {
            #[derive(Debug, PartialEq, Encode, Decode)]
            struct $name(#[cbor(n(0), with = $with)] $ty);
        };
    }

    one!(OneValue, Value, "super");
    one!(OneOption, Option<Value>, "super::option");
    one!(OneMap, Map<String, Value>, "super::map");
    one!(OneVec, Vec<Value>, "super::vec");
    one!(OneBtree, BTreeMap<String, Value>, "super::btree");
    one!(
        OneNested,
        BTreeMap<String, BTreeMap<String, Value>>,
        "super::btree::nested"
    );

    /// `{"a": [1, -7, 3.25, "x", true, null]}` as native CBOR.
    const SAMPLE: &[u8] = &[
        0xa1, 0x61, b'a', 0x86, 0x01, 0x26, 0xfb, 0x40, 0x0a, 0, 0, 0, 0, 0, 0,
        0x61, b'x', 0xf5, 0xf6,
    ];

    fn sample() -> Value {
        json!({"a": [1, -7, 3.25, "x", true, null]})
    }

    fn pinned<T>(value: &T, rest: &[u8])
    where
        T: Encode<()> + for<'b> Decode<'b, ()> + PartialEq + std::fmt::Debug,
    {
        let bytes = minicbor::to_vec(value).unwrap();
        assert_eq!(bytes, [&[0x81], rest].concat());
        assert_eq!(&minicbor::decode::<T>(&bytes).unwrap(), value);
    }

    #[test]
    fn value_bytes_are_pinned() {
        pinned(&OneValue(sample()), SAMPLE);
    }

    #[test]
    fn option_bytes_are_pinned() {
        pinned(&OneOption(None), &[0x80]);
        pinned(&OneOption(Some(Value::Null)), &[0x81, 0xf6]);
        pinned(&OneOption(Some(sample())), &[&[0x81], SAMPLE].concat());
    }

    #[test]
    fn map_bytes_are_pinned() {
        let Value::Object(map) = sample() else {
            unreachable!()
        };
        pinned(&OneMap(map), SAMPLE);
    }

    #[test]
    fn vec_bytes_are_pinned() {
        pinned(&OneVec(Vec::new()), &[0x80]);
        pinned(
            &OneVec(vec![sample(), json!("x")]),
            &[&[0x82], SAMPLE, &[0x61, b'x']].concat(),
        );
    }

    fn btree() -> BTreeMap<String, Value> {
        BTreeMap::from([
            ("b".to_owned(), json!(2)),
            ("a".to_owned(), sample()),
        ])
    }

    /// `btree()`: keys in order, `a` then `b`.
    fn btree_bytes() -> Vec<u8> {
        [&[0xa2, 0x61, b'a'], SAMPLE, &[0x61, b'b', 0x02]].concat()
    }

    #[test]
    fn btree_bytes_are_pinned() {
        pinned(&OneBtree(btree()), &btree_bytes());
    }

    #[test]
    fn nested_btree_bytes_are_pinned() {
        let nested = BTreeMap::from([("p".to_owned(), btree())]);
        pinned(
            &OneNested(nested),
            &[&[0xa1, 0x61, b'p'], &btree_bytes()[..]].concat(),
        );
    }

    /// `{"a": 1, "a": 2}`: the last value is kept.
    #[test]
    fn a_key_written_twice_keeps_the_last() {
        let bytes = [0x81, 0xa2, 0x61, b'a', 0x01, 0x61, b'a', 0x02];
        let kept: OneBtree = minicbor::decode(&bytes).unwrap();
        assert_eq!(kept.0, BTreeMap::from([("a".to_owned(), json!(2))]));
    }

    /// Both length forms decode alike, for arrays and maps.
    #[test]
    fn indefinite_lengths_decode() {
        // [_ {_ "a": 1}, 2]
        let bytes = [0x81, 0x9f, 0xbf, 0x61, b'a', 0x01, 0xff, 0x02, 0xff];
        let got: OneVec = minicbor::decode(&bytes).unwrap();
        assert_eq!(got.0, vec![json!({"a": 1}), json!(2)]);
    }
}
