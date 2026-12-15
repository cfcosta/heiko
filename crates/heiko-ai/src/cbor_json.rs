//! `minicbor` `with = "..."` codecs for `serde_json` values encoded as native
//! CBOR data items (null, bool, integer, float, text string, array, map)
//! rather than UTF-8 JSON wrapped inside a byte string.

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
            let len = d.array()?;
            let mut items = Vec::new();
            match len {
                Some(n) => {
                    for _ in 0..n {
                        items.push(decode_value(d, depth + 1)?);
                    }
                }
                None => {
                    while d.datatype()? != Type::Break {
                        items.push(decode_value(d, depth + 1)?);
                    }
                    d.skip()?;
                }
            }
            Ok(Value::Array(items))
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
    let len = d.map()?;
    let mut map = Map::new();
    match len {
        Some(n) => {
            for _ in 0..n {
                let k = d.str()?.to_owned();
                let v = decode_value(d, depth)?;
                map.insert(k, v);
            }
        }
        None => {
            while d.datatype()? != Type::Break {
                let k = d.str()?.to_owned();
                let v = decode_value(d, depth)?;
                map.insert(k, v);
            }
            d.skip()?;
        }
    }
    Ok(map)
}

/// Codec for `Option<serde_json::Value>`.
///
/// Encodes `None` as a 0-element CBOR array (`[]`) and `Some(val)` as a
/// 1-element CBOR array (`[val]`) so `None` and `Some(Value::Null)` remain
/// cleanly distinguishable while keeping `val` native CBOR.
pub mod option {
    use minicbor::{
        Decoder,
        Encoder,
        decode as mc_decode,
        encode as mc_encode,
    };
    use serde_json::Value;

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
    use minicbor::{
        Decoder,
        Encoder,
        decode as mc_decode,
        encode as mc_encode,
    };
    use serde_json::{Map, Value};

    pub fn encode<C, W: mc_encode::Write>(
        v: &Map<String, Value>,
        e: &mut Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), mc_encode::Error<W::Error>> {
        e.map(v.len() as u64)?;
        for (k, val) in v {
            e.str(k)?;
            super::encode_value(val, e)?;
        }
        Ok(())
    }

    pub fn decode<C>(
        d: &mut Decoder<'_>,
        _ctx: &mut C,
    ) -> Result<Map<String, Value>, mc_decode::Error> {
        super::decode_map(d, 0)
    }
}

#[cfg(test)]
mod tests {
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
}
