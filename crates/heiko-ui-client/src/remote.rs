//! Shared wire values for authenticated client services.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    PackageId,
    contract::QueryResult,
    operation::{OperationId, Status},
    read::{Cursor, FieldValue, QueryKey, QueryScope, RawPage},
    release::chunks::ChunkRequest,
    resolve::PublicPin,
};

/// Serializes a `Vec<u8>` as a native CBOR byte string (`bstr`) in binary
/// formats while still accepting byte sequences in human-readable formats.
pub(crate) mod serde_bstr {
    use std::fmt;

    use serde::{
        Deserializer,
        Serializer,
        de::{self, SeqAccess, Visitor},
    };

    pub fn serialize<S: Serializer>(
        bytes: &[u8],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(bytes)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<u8>, D::Error> {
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
                let mut out = Vec::with_capacity(seq.size_hint().unwrap_or(0));
                while let Some(byte) = seq.next_element::<u8>()? {
                    out.push(byte);
                }
                Ok(out)
            }
        }

        deserializer.deserialize_bytes(BytesVisitor)
    }
}

/// The service body carries no host or pairing identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub enum ClientRequest {
    Command {
        package: PackageId,
        #[serde(with = "serde_bstr")]
        frozen: Vec<u8>,
    },
    Lookup {
        correlation: u64,
        package: PackageId,
        project: String,
        operation: OperationId,
    },
    Read {
        correlation: u64,
        package: PackageId,
        query: ClientQuery,
    },
    Consume {
        correlation: u64,
        package: PackageId,
        project: String,
        operation: OperationId,
        status: Status,
    },
    ReleaseChunk {
        correlation: u64,
        request: ChunkRequest,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientConsumedReply {
    pub operation: OperationId,
    pub project: String,
    pub consumed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientStatusReply {
    pub operation: OperationId,
    pub project: String,
    pub answer: ClientStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClientStatus {
    Report { status: Status },
    Unavailable,
}

/// A pinned query specification. The transport supplies the caller's identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientQuery {
    pub project: String,
    pub pin: PublicPin,
    pub method: String,
    pub arguments: BTreeMap<String, FieldValue>,
    pub limit: u32,
    pub cursor: Option<ClientCursor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientCursor {
    pub schema: String,
    pub cursor: Cursor,
}

impl ClientQuery {
    pub fn key(&self, host: &str, principal: &str) -> Option<QueryKey> {
        let query = self.pin.queries.get(&self.method)?;
        if self.project.is_empty()
            || !query.accepts_arguments(&self.arguments, &self.pin.row)
            || (matches!(query.returns, QueryResult::Record(_))
                && self.cursor.is_some())
            || !self.pin.fingerprints_match()
            || self.limit != u32::from(query.limit)
        {
            return None;
        }
        let scope = QueryScope {
            host: host.to_owned(),
            principal: principal.to_owned(),
            provider: self.pin.provider.clone(),
            service: self.pin.name.clone(),
            project: self.project.clone(),
            version: self.pin.version,
            query: self.method.clone(),
            arguments: self.arguments.clone(),
        };
        if self.cursor.as_ref().is_some_and(|token| {
            token.schema != self.pin.fingerprint
                || token.cursor.scope != scope
                || token.cursor.snapshot.as_str().is_empty()
                || token.cursor.token.is_empty()
        }) {
            return None;
        }
        Some(QueryKey {
            scope,
            cursor: self.cursor.as_ref().map(|token| token.cursor.clone()),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientReadReply {
    pub answer: ClientReadStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClientReadStatus {
    Ready { page: RawPage },
    Unavailable,
    Denied,
    Invalid,
    Overflow { limit: u32 },
    RefreshRequired,
    Failed,
}
