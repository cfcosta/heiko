//! Durable command values shared by native clients and the host.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

use serde::{Deserialize, Serialize, de};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

use crate::{
    ContractError,
    PackageId,
    RecordRef,
    Revision,
    activation::Proposal,
    contract::{CommandTarget, Scope, is_identifier, unique_names},
    decode_json,
    resolve::PublicPin,
};

pub mod create;

const MAX_BYTES: usize = 64 * 1024;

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
        let array: [u8; 16] = bytes.try_into().map_err(|_| {
            minicbor::decode::Error::message("expected 16-byte operation UUID")
        })?;
        let id = Uuid::from_bytes(array);
        if id.is_nil() {
            return Err(minicbor::decode::Error::message(
                "expected a nonzero operation UUID",
            ));
        }
        Ok(Self(id))
    }
}

/// Versions of the submitted form fields, assigned by the client that owns
/// the draft. They remain exact strings across languages.
pub type SubmittedFields = BTreeMap<String, Revision>;

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
pub struct Request {
    #[n(0)]
    pub id: OperationId,
    #[n(1)]
    pub pin: PublicPin,
    #[n(2)]
    pub project: String,
    #[n(3)]
    pub method: String,
    #[n(4)]
    pub target: RecordRef,
    #[serde(deserialize_with = "unique_names")]
    #[cbor(n(5), with = "crate::cbor_json::map")]
    pub arguments: BTreeMap<String, Value>,
    #[serde(deserialize_with = "unique_names")]
    #[cbor(n(6), with = "crate::cbor_unique_map")]
    pub submitted: SubmittedFields,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frozen {
    request: Request,
    bytes: Vec<u8>,
    hash: [u8; 32],
}

impl<C> minicbor::Encode<C> for Frozen {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.bytes(&self.bytes)?;
        Ok(())
    }
}

impl<'b, C> minicbor::Decode<'b, C> for Frozen {
    fn decode(
        d: &mut minicbor::Decoder<'b>,
        _ctx: &mut C,
    ) -> Result<Self, minicbor::decode::Error> {
        Self::decode(d.bytes()?).map_err(minicbor::decode::Error::message)
    }
}

impl Frozen {
    /// Copies the exact payload accepted by the native activation gate.
    /// Host and principal are supplied independently by authenticated transport.
    pub fn submit(
        id: OperationId,
        proposal: &Proposal,
        submitted: &SubmittedFields,
    ) -> Result<Self, ContractError> {
        if proposal.scope.provider != proposal.pin.provider
            || proposal.scope.service != proposal.pin.name
            || proposal.scope.version != proposal.pin.version
        {
            return Err(error("pin", "submission and resolved service differ"));
        }
        Self::encode(Request {
            id,
            pin: proposal.pin.clone(),
            project: proposal.scope.project.clone(),
            method: proposal.command.clone(),
            target: proposal.record.clone(),
            arguments: proposal.arguments.clone(),
            submitted: submitted.clone(),
        })
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ContractError> {
        Self::encode(decode_checked(bytes)?)
    }

    pub fn request(&self) -> &Request {
        &self.request
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn hash(&self) -> [u8; 32] {
        self.hash
    }

    fn encode(request: Request) -> Result<Self, ContractError> {
        if request.id.0.is_nil() {
            return Err(error("id", "operation ID must be assigned"));
        }
        let pin = &request.pin;
        for (path, text) in [
            ("pin.provider", pin.provider.as_str()),
            ("project", &request.project),
            ("target.id", request.target.id.as_str()),
            ("target.revision", request.target.revision.as_str()),
        ] {
            check_identity(path, text)?;
        }
        if !pin.name.split_once('.').is_some_and(|(owner, name)| {
            is_identifier(owner) && is_identifier(name)
        }) || !pin.fingerprints_match()
            || pin.scope != Scope::Project
        {
            return Err(error("pin", "invalid project service contract"));
        }
        let method = pin
            .commands
            .get(&request.method)
            .filter(|command| {
                command.target == CommandTarget::Row
                    && is_identifier(&request.method)
            })
            .ok_or_else(|| {
                error("method", "command is absent from the resolved contract")
            })?;
        method.validate_method(Scope::Project, "method")?;
        for (field, revision) in &request.submitted {
            check_identity("submitted field", field)?;
            check_identity("submitted revision", revision.as_str())?;
        }
        method.validate_arguments(&request.arguments)?;
        let (bytes, hash) = encode_checked(&request)?;
        Ok(Self {
            request,
            bytes,
            hash,
        })
    }
}

pub(crate) fn decode_checked<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
) -> Result<T, ContractError> {
    if bytes.len() > MAX_BYTES {
        return Err(error(".", "operation exceeds the payload limit"));
    }
    let json =
        std::str::from_utf8(bytes).map_err(|_| error(".", "invalid UTF-8"))?;
    decode_json::<UniqueKeys>(json)?;
    decode_json(json)
}

pub(crate) fn encode_checked<T: Serialize>(
    request: &T,
) -> Result<(Vec<u8>, [u8; 32]), ContractError> {
    let bytes = serde_json::to_vec(request)
        .map_err(|why| error(".", &why.to_string()))?;
    if bytes.len() > MAX_BYTES {
        return Err(error(".", "operation exceeds the payload limit"));
    }
    let hash = Sha256::digest(&bytes).into();
    Ok((bytes, hash))
}

/// Stable resource address carried by a terminal answer.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
pub struct Resource {
    #[n(0)]
    pub provider: PackageId,
    #[n(1)]
    pub service: String,
    #[n(2)]
    pub project: String,
    #[n(3)]
    pub record: RecordRef,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum Outcome {
    #[n(0)]
    Accepted,
    #[n(1)]
    Applied {
        #[n(0)]
        resource: Resource,
    },
    #[n(2)]
    Invalid,
    #[n(3)]
    Denied,
    #[n(4)]
    Conflict {
        #[n(0)]
        current: Option<Resource>,
    },
    #[n(5)]
    Unsupported,
    #[n(6)]
    NeedsReview,
}

/// The safe, versioned projection of a stored command receipt.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum Status {
    #[n(0)]
    Pending,
    #[n(1)]
    Terminal {
        #[n(0)]
        version: u32,
        #[n(1)]
        outcome: Outcome,
    },
    #[n(2)]
    NeedsReview,
}

fn error(path: &str, message: &str) -> ContractError {
    ContractError {
        path: path.to_owned(),
        message: message.to_owned(),
    }
}

fn check_identity(path: &str, value: &str) -> Result<(), ContractError> {
    if value.is_empty()
        || value.len() > 1024
        || value.trim() != value
        || value.chars().any(char::is_control)
    {
        Err(error(path, "invalid identifier"))
    } else {
        Ok(())
    }
}

// Validate object key uniqueness before serde_json::Value can discard repeats.
struct UniqueKeys;

impl<'de> Deserialize<'de> for UniqueKeys {
    fn deserialize<D: de::Deserializer<'de>>(
        decoder: D,
    ) -> Result<Self, D::Error> {
        struct Check;

        impl<'de> de::Visitor<'de> for Check {
            type Value = UniqueKeys;

            fn expecting(
                &self,
                output: &mut fmt::Formatter<'_>,
            ) -> fmt::Result {
                output.write_str("JSON with unique object keys")
            }

            fn visit_map<M: de::MapAccess<'de>>(
                self,
                mut map: M,
            ) -> Result<UniqueKeys, M::Error> {
                let mut keys = BTreeSet::new();
                while let Some(key) = map.next_key::<String>()? {
                    if !keys.insert(key.clone()) {
                        return Err(de::Error::custom(format!(
                            "duplicate name {key:?}"
                        )));
                    }
                    map.next_value::<UniqueKeys>()?;
                }
                Ok(UniqueKeys)
            }

            fn visit_seq<S: de::SeqAccess<'de>>(
                self,
                mut seq: S,
            ) -> Result<UniqueKeys, S::Error> {
                while seq.next_element::<UniqueKeys>()?.is_some() {}
                Ok(UniqueKeys)
            }

            fn visit_unit<E: de::Error>(self) -> Result<UniqueKeys, E> {
                Ok(UniqueKeys)
            }

            fn visit_bool<E: de::Error>(
                self,
                _: bool,
            ) -> Result<UniqueKeys, E> {
                Ok(UniqueKeys)
            }

            fn visit_str<E: de::Error>(self, _: &str) -> Result<UniqueKeys, E> {
                Ok(UniqueKeys)
            }

            fn visit_i64<E: de::Error>(self, _: i64) -> Result<UniqueKeys, E> {
                Ok(UniqueKeys)
            }

            fn visit_u64<E: de::Error>(self, _: u64) -> Result<UniqueKeys, E> {
                Ok(UniqueKeys)
            }

            fn visit_f64<E: de::Error>(self, _: f64) -> Result<UniqueKeys, E> {
                Ok(UniqueKeys)
            }
        }

        decoder.deserialize_any(Check)
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use serde_json::json;

    use super::*;
    use crate::{
        RecordId,
        contract::ServiceContract,
        imports::ServiceImport,
        read::QueryScope,
        resolve::{PublishedService, Resolution, resolve},
    };

    fn proposal(version: u32, record: String) -> Proposal {
        let contract = ServiceContract::parse_json(&format!(
            r#"{{"tasks":{{"version":{version},"scope":"project","row":{{"done":"boolean"}},"commands":{{"edit":{{"target":"row","returns":"row","offline":"queue","arguments":{{"title":"string","description":"string"}}}}}}}}}}"#
        )).unwrap();
        let provider = PackageId::new("tracker");
        let service = "tracker.tasks".to_owned();
        let version = NonZeroU32::new(version).unwrap();
        let resolved = resolve(
            &provider,
            &[PublishedService {
                provider: provider.clone(),
                name: service.clone(),
                schema: contract.0["tasks"].clone(),
            }],
            &[],
            &BTreeMap::new(),
            [(
                "tasks".to_owned(),
                ServiceImport {
                    service: service.clone(),
                    version,
                    queries: [].into(),
                    commands: ["edit".to_owned()].into(),
                    optional: false,
                },
            )],
            &BTreeMap::new(),
        )
        .unwrap();
        let Resolution::Available(resolved) = &resolved["tasks"] else {
            panic!("resolved local service")
        };
        Proposal {
            scope: QueryScope {
                host: "authenticated-host".to_owned(),
                principal: "authenticated-principal".to_owned(),
                provider,
                service,
                project: "garden".to_owned(),
                version,
                query: "list".to_owned(),
                arguments: BTreeMap::new(),
            },
            pin: resolved.public.clone(),
            command: "edit".to_owned(),
            record: RecordRef {
                id: RecordId::new(record),
                revision: Revision::new("base:1"),
            },
            arguments: [
                ("title".to_owned(), json!("A → B")),
                ("description".to_owned(), json!("Line one\nLine two")),
            ]
            .into(),
        }
    }

    #[test]
    fn client_command_arguments_canonicalize_named_keys_and_round_trip_exact_ids()
     {
        let id = OperationId::new();
        for record in [
            "9007199254740993".to_owned(),
            "mail:α".to_owned(),
            "ticket_18446744073709551615".to_owned(),
        ]
        .into_iter()
        .chain((100..150).map(|n| format!("run:{n:x}")))
        {
            let frozen = Frozen::submit(
                id,
                &proposal(1, record.clone()),
                &SubmittedFields::new(),
            )
            .unwrap();
            let encoded = std::str::from_utf8(frozen.bytes()).unwrap();
            let reordered = encoded.replace(
                r#""description":"Line one\nLine two","title":"A → B""#,
                r#""title":"A → B", "description":"Line one\nLine two""#,
            );
            assert_ne!(reordered, encoded);
            let read = Frozen::decode(reordered.as_bytes()).unwrap();
            assert_eq!(read, frozen);
            assert_eq!(read.request().target.id.as_str(), record);
            assert!(!encoded.contains("authenticated-"));
        }
    }

    #[test]
    fn client_command_arguments_freeze_scope_args_and_frontier_and_refuse_bad_input()
     {
        let mut draft = proposal(1, "9007199254740993".to_owned());
        let id = OperationId::new();
        let mut fields =
            SubmittedFields::from([("title".to_owned(), Revision::new("v1"))]);
        let frozen = Frozen::submit(id, &draft, &fields).unwrap();
        let exact = frozen.bytes().to_owned();
        let old = draft.clone();
        let different = |draft: &Proposal, fields: &SubmittedFields| {
            assert_ne!(
                Frozen::submit(id, draft, fields).unwrap().hash(),
                frozen.hash()
            );
        };
        draft
            .arguments
            .insert("title".to_owned(), json!("after submission"));
        different(&draft, &fields);
        draft = old.clone();
        fields.insert("title".to_owned(), Revision::new("v2"));
        different(&draft, &fields);
        fields = frozen.request().submitted.clone();
        draft.scope.project = "office".to_owned();
        different(&draft, &fields);
        draft = old.clone();
        draft.record.id = RecordId::new("other");
        different(&draft, &fields);
        different(&proposal(2, "9007199254740993".to_owned()), &fields);
        assert_eq!(frozen.bytes(), exact);
        assert_eq!(Frozen::decode(&exact).unwrap(), frozen);

        let encoded = std::str::from_utf8(&exact).unwrap();
        let invalid = [
            encoded.replace(r#""scope":"project","#, ""),
            encoded.replace(
                r#""title":"A → B""#,
                r#""title":"A → B","title":"B → C""#,
            ),
            encoded.replace(r#""id":"9007199254740993""#, r#""id":"\n""#),
            encoded.replace(r#""method":"edit""#, r#""method":"drop""#),
            encoded.replace(
                r#""project":"garden""#,
                r#""project":"garden","principal":"someone""#,
            ),
        ];
        for invalid in invalid {
            assert_ne!(invalid, encoded);
            assert!(Frozen::decode(invalid.as_bytes()).is_err(), "{invalid}");
        }
        for (name, value) in [
            ("id", json!("other")),
            ("expected_revision", json!("new")),
            ("title", json!(false)),
            ("title", Value::Null),
            ("title", json!(["nested"])),
            ("description", json!("α".repeat(8193))),
        ] {
            let mut invalid = old.clone();
            invalid.arguments.insert(name.to_owned(), value);
            let error = Frozen::submit(id, &invalid, &fields).unwrap_err();
            assert_eq!(error.path, format!("arguments.{name}"));
        }
        let mut missing = old.clone();
        missing.arguments.remove("description");
        assert_eq!(
            Frozen::submit(id, &missing, &fields).unwrap_err().path,
            "arguments.description"
        );
        let answer = Outcome::Applied {
            resource: Resource {
                provider: old.pin.provider,
                service: old.pin.name,
                project: old.scope.project,
                record: old.record,
            },
        };
        assert_eq!(
            decode_json::<Outcome>(&serde_json::to_string(&answer).unwrap())
                .unwrap(),
            answer
        );
    }
}
