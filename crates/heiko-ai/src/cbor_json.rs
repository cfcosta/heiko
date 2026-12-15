//! `minicbor` `with = "..."` codecs for `serde_json` values, encoded as
//! UTF-8 JSON inside a CBOR byte string (`bstr`).

use minicbor::{Decoder, Encoder};
use serde_json::Value;

pub fn encode<C, W: minicbor::encode::Write>(
    v: &Value,
    e: &mut Encoder<W>,
    _ctx: &mut C,
) -> Result<(), minicbor::encode::Error<W::Error>> {
    let bytes =
        serde_json::to_vec(v).map_err(minicbor::encode::Error::custom)?;
    e.bytes(&bytes)?;
    Ok(())
}

pub fn decode<C>(
    d: &mut Decoder<'_>,
    _ctx: &mut C,
) -> Result<Value, minicbor::decode::Error> {
    let bytes = d.bytes()?;
    serde_json::from_slice(bytes).map_err(minicbor::decode::Error::custom)
}

/// Codec for `Option<serde_json::Value>`.
///
/// `None` encodes as CBOR `null`, while `Some(Value::Null)` encodes as a CBOR
/// byte string containing `b"null"`, preserving the distinction between an
/// absent field and an explicit JSON `null`.
pub mod option {
    use minicbor::{Decoder, Encoder, data::Type};
    use serde_json::Value;

    pub fn encode<C, W: minicbor::encode::Write>(
        v: &Option<Value>,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        match v {
            Some(val) => super::encode(val, e, ctx),
            None => {
                e.null()?;
                Ok(())
            }
        }
    }

    pub fn decode<C>(
        d: &mut Decoder<'_>,
        ctx: &mut C,
    ) -> Result<Option<Value>, minicbor::decode::Error> {
        if d.datatype()? == Type::Null {
            d.null()?;
            Ok(None)
        } else {
            super::decode(d, ctx).map(Some)
        }
    }
}

/// Codec for `serde_json::Map<String, serde_json::Value>`.
pub mod map {
    use minicbor::{Decoder, Encoder};
    use serde_json::{Map, Value};

    pub fn encode<C, W: minicbor::encode::Write>(
        v: &Map<String, Value>,
        e: &mut Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        let bytes =
            serde_json::to_vec(v).map_err(minicbor::encode::Error::custom)?;
        e.bytes(&bytes)?;
        Ok(())
    }

    pub fn decode<C>(
        d: &mut Decoder<'_>,
        _ctx: &mut C,
    ) -> Result<Map<String, Value>, minicbor::decode::Error> {
        let bytes = d.bytes()?;
        serde_json::from_slice(bytes).map_err(minicbor::decode::Error::custom)
    }
}
