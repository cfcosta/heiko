//! `minicbor` `with = "..."` codecs for `serde_json` values encoded as native
//! CBOR data items (null, bool, integer, float, text string, array, map)
//! rather than UTF-8 JSON wrapped inside a byte string.
//!
//! The bytes are a wire and storage format: the tests below pin them
//! for each codec. A map that writes a key twice is refused by every
//! codec, at any depth: no writer here makes one, so such bytes are
//! damaged or foreign.

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    fmt,
};

use minicbor::{
    Decoder,
    Encoder,
    data::Type,
    decode as mc_decode,
    encode as mc_encode,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Maximum nesting depth allowed when decoding arbitrary CBOR into a
/// `serde_json::Value` so malformed input cannot overflow the stack.
const MAX_DEPTH: usize = 64;

pub fn encode<C, W: mc_encode::Write>(
    v: &Value,
    e: &mut Encoder<W>,
    _ctx: &mut C,
) -> Result<(), mc_encode::Error<W::Error>> {
    encode_serde(&NormalizedValue(v), e)
}

pub fn decode<C>(
    d: &mut Decoder<'_>,
    _ctx: &mut C,
) -> Result<Value, mc_decode::Error> {
    decode_serde(d)
}

/// Bridges an arbitrary `minicbor::encode::Write` (whose error type may not
/// implement `core::error::Error + 'static`) into `minicbor_serde::Serializer`.
struct WriteBridge<'a, W: mc_encode::Write> {
    writer: &'a mut W,
    err: Option<W::Error>,
}

#[derive(Debug)]
struct BridgeError;

impl fmt::Display for BridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CBOR writer error")
    }
}

impl std::error::Error for BridgeError {}

impl<W: mc_encode::Write> mc_encode::Write for WriteBridge<'_, W> {
    type Error = BridgeError;

    fn write_all(&mut self, buf: &[u8]) -> Result<(), BridgeError> {
        self.writer.write_all(buf).map_err(|err| {
            self.err = Some(err);
            BridgeError
        })
    }
}

/// Normalizes `-0.0` floats to `+0.0` while delegating all other `Value`
/// serialization to `serde_json` + `minicbor-serde`.
struct NormalizedValue<'a>(&'a Value);

impl Serialize for NormalizedValue<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match self.0 {
            Value::Number(n) if n.is_f64() && n.as_f64() == Some(0.0) => {
                serializer.serialize_f64(0.0)
            }
            Value::Array(items) => {
                serializer.collect_seq(items.iter().map(NormalizedValue))
            }
            Value::Object(map) => serializer
                .collect_map(map.iter().map(|(k, v)| (k, NormalizedValue(v)))),
            other => other.serialize(serializer),
        }
    }
}

struct NormalizedMap<'a>(&'a Map<String, Value>);

impl Serialize for NormalizedMap<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer
            .collect_map(self.0.iter().map(|(k, v)| (k, NormalizedValue(v))))
    }
}

struct NormalizedSlice<'a>(&'a [Value]);

impl Serialize for NormalizedSlice<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.iter().map(NormalizedValue))
    }
}

struct NormalizedBtree<'a>(&'a BTreeMap<String, Value>);

impl Serialize for NormalizedBtree<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer
            .collect_map(self.0.iter().map(|(k, v)| (k, NormalizedValue(v))))
    }
}

struct NormalizedNestedBtree<'a>(&'a BTreeMap<String, BTreeMap<String, Value>>);

impl Serialize for NormalizedNestedBtree<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer
            .collect_map(self.0.iter().map(|(k, v)| (k, NormalizedBtree(v))))
    }
}

fn encode_serde<T: Serialize + ?Sized, W: mc_encode::Write>(
    value: &T,
    e: &mut Encoder<W>,
) -> Result<(), mc_encode::Error<W::Error>> {
    let mut bridge = WriteBridge {
        writer: e.writer_mut(),
        err: None,
    };
    let mut ser = minicbor_serde::Serializer::new(&mut bridge);
    ser.serialize_unit_as_null(true);
    if let Err(ser_err) = value.serialize(&mut ser) {
        return match bridge.err.take() {
            Some(write_err) => Err(mc_encode::Error::write(write_err)),
            None => Err(mc_encode::Error::message(ser_err.to_string())),
        };
    }
    Ok(())
}

/// An array, map or tag being walked: the items left in it (`None` for
/// an indefinite length), and for a map the keys read so far.
struct Frame<'b> {
    left: Option<u64>,
    keys: Option<Keys<'b>>,
}

struct Keys<'b> {
    seen: BTreeSet<Cow<'b, str>>,
    key_next: bool,
}

impl<'b> Frame<'b> {
    fn items(left: Option<u64>) -> Self {
        Self { left, keys: None }
    }

    fn map(left: Option<u64>) -> Self {
        let keys = Keys {
            seen: BTreeSet::new(),
            key_next: true,
        };
        Self {
            left,
            keys: Some(keys),
        }
    }
}

/// Iteratively validates nesting depth (preventing stack overflow on malicious
/// input), rejects non-finite floats and refuses a map that writes a text
/// key twice, before `minicbor-serde` deserializes the CBOR item at
/// `d.position()`.
fn validate_cbor<'b>(
    d: &Decoder<'b>,
    max_depth: usize,
) -> Result<(), mc_decode::Error> {
    let mut probe = d.clone();
    let mut stack: Vec<Frame<'b>> = Vec::new();
    let mut remaining_root = true;

    loop {
        if let Some(top) = stack.last_mut() {
            match &mut top.left {
                Some(0) => {
                    stack.pop();
                    continue;
                }
                Some(n) => {
                    *n -= 1;
                }
                None => {
                    if probe.datatype()? == Type::Break {
                        probe.skip()?;
                        stack.pop();
                        continue;
                    }
                }
            }
            if let Some(keys) = &mut top.keys {
                let is_key = keys.key_next;
                keys.key_next = !is_key;
                let key = match probe.datatype()? {
                    Type::String if is_key => Some(Cow::Borrowed(probe.str()?)),
                    Type::StringIndef if is_key => {
                        let mut key = String::new();
                        for chunk in probe.str_iter()? {
                            key.push_str(chunk?);
                        }
                        Some(Cow::Owned(key))
                    }
                    _ => None,
                };
                if let Some(key) = key {
                    if !keys.seen.insert(key) {
                        return Err(mc_decode::Error::message(
                            "duplicate map key",
                        ));
                    }
                    continue;
                }
            }
        } else if remaining_root {
            remaining_root = false;
        } else {
            return Ok(());
        }

        match probe.datatype()? {
            Type::Array | Type::ArrayIndef => {
                if stack.len() >= max_depth {
                    return Err(mc_decode::Error::message(
                        "CBOR value exceeds maximum nesting depth",
                    ));
                }
                match probe.array()? {
                    Some(0) => {}
                    left => stack.push(Frame::items(left)),
                }
            }
            Type::Map | Type::MapIndef => {
                if stack.len() >= max_depth {
                    return Err(mc_decode::Error::message(
                        "CBOR map exceeds maximum nesting depth",
                    ));
                }
                match probe.map()? {
                    Some(n) if n > 0 => {
                        let items = n.checked_mul(2).ok_or_else(|| {
                            mc_decode::Error::message(
                                "CBOR map length overflow",
                            )
                        })?;
                        stack.push(Frame::map(Some(items)));
                    }
                    Some(_) => {}
                    None => stack.push(Frame::map(None)),
                }
            }
            Type::F32 | Type::F64 => {
                if !probe.f64()?.is_finite() {
                    return Err(mc_decode::Error::message(
                        "non-finite float in JSON value",
                    ));
                }
            }
            Type::Tag => {
                probe.tag()?;
                if stack.len() >= max_depth {
                    return Err(mc_decode::Error::message(
                        "CBOR value exceeds maximum nesting depth",
                    ));
                }
                stack.push(Frame::items(Some(1)));
            }
            _ => {
                probe.skip()?;
            }
        }
    }
}

fn decode_serde<T: for<'de> Deserialize<'de>>(
    d: &mut Decoder<'_>,
) -> Result<T, mc_decode::Error> {
    validate_cbor(d, MAX_DEPTH)?;
    let mut de = minicbor_serde::Deserializer::from(d.clone());
    let value = T::deserialize(&mut de)
        .map_err(|err| mc_decode::Error::message(err.to_string()))?;
    d.set_position(de.decoder().position());
    Ok(value)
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
        encode_serde(&NormalizedMap(v), e)
    }

    pub fn decode<C>(
        d: &mut Decoder<'_>,
        _ctx: &mut C,
    ) -> Result<Map<String, Value>, mc_decode::Error> {
        decode_serde(d)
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
        encode_serde(&NormalizedSlice(v), e)
    }

    pub fn decode<C>(
        d: &mut Decoder<'_>,
        _ctx: &mut C,
    ) -> Result<Vec<Value>, mc_decode::Error> {
        decode_serde(d)
    }
}

/// Codec for `BTreeMap<String, serde_json::Value>` as a native CBOR map.
pub mod btree {
    use super::*;

    pub fn encode<C, W: mc_encode::Write>(
        v: &BTreeMap<String, Value>,
        e: &mut Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), mc_encode::Error<W::Error>> {
        encode_serde(&NormalizedBtree(v), e)
    }

    pub fn decode<C>(
        d: &mut Decoder<'_>,
        _ctx: &mut C,
    ) -> Result<BTreeMap<String, Value>, mc_decode::Error> {
        decode_serde(d)
    }

    /// Codec for a map of such maps, as a CBOR map of CBOR maps.
    pub mod nested {
        use super::*;

        pub fn encode<C, W: mc_encode::Write>(
            v: &BTreeMap<String, BTreeMap<String, Value>>,
            e: &mut Encoder<W>,
            _ctx: &mut C,
        ) -> Result<(), mc_encode::Error<W::Error>> {
            encode_serde(&NormalizedNestedBtree(v), e)
        }

        pub fn decode<C>(
            d: &mut Decoder<'_>,
            _ctx: &mut C,
        ) -> Result<BTreeMap<String, BTreeMap<String, Value>>, mc_decode::Error>
        {
            decode_serde(d)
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
        BTreeMap::from([("b".to_owned(), json!(2)), ("a".to_owned(), sample())])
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

    /// `{"a": 1, "a": 2}`, in both length forms.
    const TWICE: [&[u8]; 2] = [
        &[0xa2, 0x61, b'a', 0x01, 0x61, b'a', 0x02],
        &[0xbf, 0x61, b'a', 0x01, 0x61, b'a', 0x02, 0xff],
    ];

    fn refused<T>(rest: &[u8])
    where
        T: for<'b> Decode<'b, ()> + std::fmt::Debug,
    {
        let bytes = [&[0x81], rest].concat();
        let error = minicbor::decode::<T>(&bytes).unwrap_err();
        assert!(error.to_string().contains("duplicate map key"), "{error}");
    }

    /// A key written twice is refused by every codec that reads a map:
    /// at the top, inside an array, and inside another map.
    #[test]
    fn a_key_written_twice_is_refused() {
        for twice in TWICE {
            refused::<OneValue>(twice);
            refused::<OneMap>(twice);
            refused::<OneBtree>(twice);
            // `[twice]` and `{"p": twice}`.
            let listed = [&[0x81], twice].concat();
            let keyed = [&[0xa1, 0x61, b'p'], twice].concat();
            refused::<OneValue>(&listed);
            refused::<OneVec>(&listed);
            refused::<OneOption>(&listed);
            refused::<OneValue>(&keyed);
            refused::<OneMap>(&keyed);
            refused::<OneBtree>(&keyed);
            refused::<OneNested>(&keyed);
        }
        // `{"p": {}, "p": {}}`: the outer map of a map of maps.
        refused::<OneNested>(&[0xa2, 0x61, b'p', 0xa0, 0x61, b'p', 0xa0]);
        // `{"a": 1, (_ "a"): 2}`: a key in chunks is the same key.
        refused::<OneValue>(&[
            0xa2, 0x61, b'a', 0x01, 0x7f, 0x61, b'a', 0xff, 0x02,
        ]);
    }

    /// Arrays nest to depth 64 and no deeper; a map, even an empty one,
    /// is refused inside 64 arrays and read inside 63.
    #[test]
    fn the_depth_limit_is_pinned() {
        let nested = |arrays: usize, last: u8| {
            let mut bytes = vec![0x81; arrays];
            bytes.push(last);
            let mut d = minicbor::Decoder::new(&bytes);
            super::decode(&mut d, &mut ())
        };
        assert!(nested(64, 0xf6).is_ok());
        assert!(nested(65, 0xf6).is_err());
        assert!(nested(63, 0xa0).is_ok());
        let error = nested(64, 0xa0).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("CBOR map exceeds maximum nesting depth"),
            "{error}"
        );
    }

    fn drawn(tc: &hegel::TestCase, depth: usize) -> Value {
        use hegel::generators as gs;

        if depth == 0 || tc.draw(gs::booleans()) {
            return match tc.draw(gs::integers::<u8>().max_value(5)) {
                0 => Value::Null,
                1 => Value::Bool(tc.draw(gs::booleans())),
                2 => Value::from(tc.draw(gs::integers::<i64>())),
                3 => Value::from(tc.draw(gs::integers::<u64>())),
                4 => Value::from(tc.draw(
                    gs::floats::<f64>().allow_nan(false).allow_infinity(false),
                )),
                _ => Value::String(tc.draw(gs::text().max_size(6))),
            };
        }
        let n = tc.draw(gs::integers::<usize>().max_value(3));
        if tc.draw(gs::booleans()) {
            Value::Array((0..n).map(|_| drawn(tc, depth - 1)).collect())
        } else {
            Value::Object(
                (0..n)
                    .map(|_| {
                        let key = tc.draw(gs::text().max_size(3));
                        (key, drawn(tc, depth - 1))
                    })
                    .collect(),
            )
        }
    }

    /// `value` as this crate writes it, alone.
    fn written(value: &Value) -> Vec<u8> {
        minicbor::to_vec(OneValue(value.clone())).unwrap()[1..].to_vec()
    }

    /// What is written reads back as it was; and a map that gives one key
    /// two values, at any depth inside arrays and maps, is refused.
    #[hegel::test(test_cases = 300)]
    fn values_round_trip_and_a_second_key_is_refused(tc: hegel::TestCase) {
        use hegel::generators as gs;

        let value = drawn(&tc, 3);
        let bytes = minicbor::to_vec(OneValue(value.clone())).unwrap();
        let back: OneValue = minicbor::decode(&bytes).unwrap();
        // `-0.0` is written as `0.0`: compare what is written.
        assert_eq!(written(&back.0), written(&value));

        let key = written(&Value::String(tc.draw(gs::text().max_size(3))));
        let mut twice = vec![0xa2];
        for part in [&value, &drawn(&tc, 1)] {
            twice.extend(&key);
            twice.extend(written(part));
        }
        let wraps = tc.draw(gs::integers::<usize>().max_value(4));
        for _ in 0..wraps {
            twice = if tc.draw(gs::booleans()) {
                [&[0x81][..], &twice].concat()
            } else {
                [&[0xa1, 0x61, b'k'][..], &twice].concat()
            };
        }
        refused::<OneValue>(&twice);
    }

    /// Both length forms decode alike, for arrays and maps.
    #[test]
    fn indefinite_lengths_decode() {
        // [_ {_ "a": 1}, 2]
        let bytes = [0x81, 0x9f, 0xbf, 0x61, b'a', 0x01, 0xff, 0x02, 0xff];
        let got: OneVec = minicbor::decode(&bytes).unwrap();
        assert_eq!(got.0, vec![json!({"a": 1}), json!(2)]);
    }

    #[test]
    fn normalizes_negative_zero_and_rejects_non_finite_floats() {
        let neg_zero = OneValue(json!({"z": -0.0, "arr": [-0.0]}));
        let pos_zero = OneValue(json!({"z": 0.0, "arr": [0.0]}));
        assert_eq!(
            minicbor::to_vec(&neg_zero).unwrap(),
            minicbor::to_vec(&pos_zero).unwrap(),
        );
        // CBOR f64 NaN: 0xfb 7ff8000000000000
        let nan_bytes = [0x81, 0xfb, 0x7f, 0xf8, 0, 0, 0, 0, 0, 0];
        assert!(minicbor::decode::<OneValue>(&nan_bytes).is_err());
    }
}
