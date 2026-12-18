//! Idempotency identifier for client operations.

use std::fmt;

use serde::{Deserialize, Serialize, de};
use uuid::Uuid;

/// Allocated once at submission and reused for all deliveries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OperationId(Uuid);

impl OperationId {
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }
}

impl Default for OperationId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for OperationId {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(output)
    }
}

impl Serialize for OperationId {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl std::str::FromStr for OperationId {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let id =
            Uuid::parse_str(value).map_err(|_| "invalid operation UUID")?;
        if id.is_nil() || id.to_string() != value {
            return Err("expected a canonical nonzero UUID");
        }
        Ok(Self(id))
    }
}

impl<'de> Deserialize<'de> for OperationId {
    fn deserialize<D: de::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(de::Error::custom)
    }
}

impl<C> minicbor::Encode<C> for OperationId {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.bytes(self.0.as_bytes())?;
        Ok(())
    }
}

impl<'b, C> minicbor::Decode<'b, C> for OperationId {
    fn decode(
        d: &mut minicbor::Decoder<'b>,
        _ctx: &mut C,
    ) -> Result<Self, minicbor::decode::Error> {
        let bytes = d.bytes()?;
        let id = Uuid::from_slice(bytes)
            .map_err(|_| minicbor::decode::Error::message("invalid UUID"))?;
        if id.is_nil() {
            return Err(minicbor::decode::Error::message("nil operation UUID"));
        }
        Ok(Self(id))
    }
}
