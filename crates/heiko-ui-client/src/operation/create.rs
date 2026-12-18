//! An online creation request has a host-scoped pin and no prior resource.

pub mod confirmation;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{OperationId, SubmittedFields, check_identity, error};
#[cfg(test)]
use crate::decode_json;
use crate::{
    ContractError,
    contract::{CommandTarget, Scope, is_identifier, unique_names},
    resolve::PublicPin,
};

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
    pub method: String,
    #[serde(deserialize_with = "unique_names")]
    #[cbor(n(3), with = "heiko_cbor_json::btree")]
    pub arguments: BTreeMap<String, Value>,
    #[serde(deserialize_with = "unique_names")]
    #[cbor(n(4), with = "crate::cbor_unique_map")]
    pub submitted: SubmittedFields,
}

/// The exact approved command and field versions sent to the host later.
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
    pub fn submit(
        id: OperationId,
        pin: &PublicPin,
        method: &str,
        arguments: &BTreeMap<String, Value>,
        submitted: &SubmittedFields,
    ) -> Result<Self, ContractError> {
        Self::encode(Request {
            id,
            pin: pin.clone(),
            method: method.to_owned(),
            arguments: arguments.clone(),
            submitted: submitted.clone(),
        })
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ContractError> {
        Self::encode(super::decode_checked(bytes)?)
    }

    pub fn decode_for(
        bytes: &[u8],
        expected: &PublicPin,
    ) -> Result<Self, ContractError> {
        let request = Self::decode(bytes)?;
        if &request.request.pin != expected {
            return Err(error(
                "pin",
                "create request does not match the authorized service",
            ));
        }
        Ok(request)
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
        check_identity("pin.provider", request.pin.provider.as_str())?;
        if request.pin.scope != Scope::Host
            || !request.pin.row.is_empty()
            || !request.pin.queries.is_empty()
            || !request.pin.fingerprints_match()
            || !request.pin.name.split_once('.').is_some_and(
                |(package, service)| {
                    is_identifier(package) && is_identifier(service)
                },
            )
        {
            return Err(error("pin", "invalid host service contract"));
        }
        let command = request
            .pin
            .commands
            .get(&request.method)
            .filter(|command| {
                command.target == CommandTarget::Create
                    && is_identifier(&request.method)
            })
            .ok_or_else(|| {
                error(
                    "method",
                    "create command is absent from the resolved contract",
                )
            })?;
        command.validate_method(Scope::Host, "method")?;
        command.validate_arguments(&request.arguments)?;
        for (field, revision) in &request.submitted {
            check_identity("submitted field", field)?;
            check_identity("submitted revision", revision.as_str())?;
            if !command.arguments.contains_key(field) {
                return Err(error(
                    "submitted",
                    "field is absent from the create method",
                ));
            }
        }

        let (bytes, hash) = super::encode_checked(&request)?;
        Ok(Self {
            request,
            bytes,
            hash,
        })
    }
}

/// A host-issued repository identity carried by the terminal result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RepositoryRef(String);

impl RepositoryRef {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for RepositoryRef {
    type Error = ContractError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        check_identity("repository", &value)?;
        Ok(Self(value))
    }
}

impl From<RepositoryRef> for String {
    fn from(reference: RepositoryRef) -> Self {
        reference.0
    }
}

impl<C> minicbor::Encode<C> for RepositoryRef {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.str(&self.0)?;
        Ok(())
    }
}

impl<'b, C> minicbor::Decode<'b, C> for RepositoryRef {
    fn decode(
        d: &mut minicbor::Decoder<'b>,
        _ctx: &mut C,
    ) -> Result<Self, minicbor::decode::Error> {
        let value = d.str()?.to_owned();
        Self::try_from(value).map_err(minicbor::decode::Error::message)
    }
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
    Created {
        #[n(0)]
        repository: RepositoryRef,
    },
    #[n(1)]
    Rejected,
    #[n(2)]
    NeedsReview,
}

/// The exact operation and its terminal native result.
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
pub struct Receipt {
    #[n(0)]
    pub id: OperationId,
    #[n(1)]
    pub outcome: Outcome,
}

#[derive(Debug, Clone, PartialEq, Eq, minicbor::Encode, minicbor::Decode)]
pub enum Status {
    #[n(0)]
    Unknown,
    #[n(1)]
    Pending,
    #[n(2)]
    Finished(#[n(0)] Receipt),
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::json;

    use super::*;
    use crate::{
        PackageId,
        Revision,
        contract::{Command, MAX_SERVER_NAMES, ServiceContract},
        imports::ServiceImport,
        resolve::{PublishedService, Resolution, Resolutions, resolve},
    };

    const AGENTS: &str = r#"
    {
        "manage": {
            "version": 1,
            "scope": "host",
            "row": {},
            "commands": {
                "create": {
                    "target": "create",
                    "returns": "repository",
                    "handler": "effect",
                    "offline": "online_only",
                    "arguments": {
                        "name": "nonempty_string",
                        "purpose": "nonempty_string",
                        "model": "optional_string",
                        "daily_cap": "optional_decimal",
                        "window_secs": "optional_decimal",
                        "servers": "server_names"
                    }
                }
            }
        }
    }
    "#;

    fn pin_for(contract: &str, provider: &str) -> PublicPin {
        let contract = ServiceContract::parse_json(contract).unwrap();
        let service = PublishedService {
            provider: PackageId::new(provider),
            name: "agents.manage".into(),
            schema: contract.0["manage"].clone(),
        };
        let import = ServiceImport {
            service: service.name.clone(),
            version: service.schema.version,
            queries: BTreeSet::new(),
            commands: ["create".to_owned()].into(),
            optional: false,
        };
        let resolved = resolve(
            &PackageId::new("layout"),
            &[],
            &[service],
            &BTreeMap::new(),
            [("agents".to_owned(), import)],
            &Resolutions::new(),
        )
        .unwrap();
        let Resolution::Available(resolved) = &resolved["agents"] else {
            panic!("expected an available pin");
        };
        resolved.public.clone()
    }

    fn pin(provider: &str) -> PublicPin {
        pin_for(AGENTS, provider)
    }

    fn arguments() -> BTreeMap<String, Value> {
        serde_json::from_value(json!({
            "name": "early-research",
            "purpose": "Summarize the new release notes",
            "model": "catalog/model",
            "daily_cap": "18446744073709551615",
            "window_secs": "9007199254740993",
            "servers": ["primary-search", "release_notes"],
        }))
        .unwrap()
    }

    #[test]
    fn client_effect_shape_round_trips_the_picker_server_name_boundary() {
        let pin = pin("agents-provider");
        for length in 0..=130 {
            for alphabet in ['s', '-', '_', 'Z', '9', '.', 'é'] {
                let name = alphabet.to_string().repeat(length);
                let mut arguments = arguments();
                arguments.insert("servers".into(), json!([name]));
                let result = Frozen::submit(
                    OperationId::new(),
                    &pin,
                    "create",
                    &arguments,
                    &SubmittedFields::new(),
                );
                let eligible = (1..=128).contains(&length)
                    && alphabet != '.'
                    && alphabet != 'é';
                assert_eq!(result.is_ok(), eligible, "{alphabet:?} × {length}");
                if let Ok(frozen) = result {
                    let decoded =
                        Frozen::decode_for(frozen.bytes(), &pin).unwrap();
                    assert_eq!(
                        decoded.request().arguments["servers"],
                        json!([name])
                    );
                }
            }
        }
    }

    #[test]
    fn client_effect_shape_freezes_host_creation_and_retains_the_row_encoding()
    {
        let current = pin("agents-provider");
        let same_schema_other_provider = pin("replacement-provider");
        assert_ne!(current.fingerprint, same_schema_other_provider.fingerprint);
        let id = OperationId::new();
        let args = arguments();
        let submitted =
            [("purpose".to_owned(), Revision::new("9007199254740993"))].into();
        let create =
            Frozen::submit(id, &current, "create", &args, &submitted).unwrap();
        let from_wire = Frozen::decode_for(create.bytes(), &current).unwrap();
        assert_eq!(from_wire, create);
        assert_eq!(from_wire.request().id, id);
        assert_eq!(from_wire.request().arguments, args);
        assert_eq!(from_wire.request().submitted, submitted);
        let encoded: Value = serde_json::from_slice(create.bytes()).unwrap();
        assert_eq!(
            encoded["arguments"]["window_secs"],
            json!("9007199254740993")
        );
        assert_eq!(
            encoded["arguments"]["daily_cap"],
            json!(u64::MAX.to_string())
        );
        assert!(encoded.get("target").is_none());
        assert!(encoded.get("project").is_none());
        assert!(
            Frozen::decode_for(create.bytes(), &same_schema_other_provider)
                .is_err()
        );

        let mut minimal = args.clone();
        minimal.remove("model");
        minimal.remove("daily_cap");
        minimal.remove("window_secs");
        assert!(
            Frozen::submit(id, &current, "create", &minimal, &submitted)
                .is_ok()
        );
        for required in ["name", "purpose", "servers"] {
            let mut incomplete = minimal.clone();
            incomplete.remove(required);
            assert_eq!(
                Frozen::submit(id, &current, "create", &incomplete, &submitted)
                    .unwrap_err()
                    .path,
                format!("arguments.{required}")
            );
        }

        let repository =
            RepositoryRef::try_from("9007199254740993".to_owned()).unwrap();
        let outcome = Outcome::Created { repository };
        let encoded = serde_json::to_string(&outcome).unwrap();
        assert_eq!(
            encoded,
            r#"{"status":"created","repository":"9007199254740993"}"#
        );
        assert_eq!(decode_json::<Outcome>(&encoded).unwrap(), outcome);

        let prior =
            r#"{"target":"row","returns":"row","offline":"online_only"}"#;
        assert_eq!(
            serde_json::to_string(&decode_json::<Command>(prior).unwrap())
                .unwrap(),
            prior
        );
    }

    #[test]
    fn client_effect_shape_rejects_queueing_forged_identity_and_invalid_arguments()
     {
        for (old, new) in [
            ("online_only", "queue"),
            ("\"returns\": \"repository\"", "\"returns\": \"row\""),
            ("\"scope\": \"host\"", "\"scope\": \"project\""),
            ("\"handler\": \"effect\"", "\"handler\": \"transaction\""),
        ] {
            assert!(
                ServiceContract::parse_json(&AGENTS.replace(old, new)).is_err(),
                "{new}"
            );
        }
        let pin = pin("agents-provider");
        let id = OperationId::new();
        let args = arguments();
        let submitted = SubmittedFields::new();
        for (name, value) in [
            ("operation_id", json!(id.to_string())),
            ("id", json!("arbitrary-row")),
            (
                "server",
                json!({"name":"search","headers":{"Authorization":"test-canary"}}),
            ),
            ("servers", json!([{"name":"search","token":"test-canary"}])),
            ("servers", json!(vec!["same"; MAX_SERVER_NAMES + 1])),
            ("servers", json!(["duplicate", "duplicate"])),
            ("servers", json!(["https://invalid.local"])),
            ("purpose", json!("   ")),
            ("daily_cap", json!(9007199254740993_u64)),
            ("daily_cap", json!("18446744073709551616")),
            ("daily_cap", json!("0001")),
            ("window_secs", json!("1e3")),
        ] {
            let mut invalid = args.clone();
            invalid.insert(name.to_owned(), value);
            assert!(
                Frozen::submit(id, &pin, "create", &invalid, &submitted)
                    .is_err(),
                "{name}"
            );
        }
        let valid =
            Frozen::submit(id, &pin, "create", &args, &submitted).unwrap();
        let mut fabricated: Value =
            serde_json::from_slice(valid.bytes()).unwrap();
        fabricated["target"] = json!({"id":"arbitrary-row","revision":"7"});
        assert!(
            Frozen::decode(&serde_json::to_vec(&fabricated).unwrap()).is_err()
        );
        assert!(super::super::Frozen::decode(valid.bytes()).is_err());
        for invalid in [
            r#"{"status":"created","repository":9007199254740993}"#,
            r#"{"status":"created","repository":""}"#,
            r#"{"status":"applied","resource":{"id":"row","revision":"7"}}"#,
        ] {
            assert!(decode_json::<Outcome>(invalid).is_err());
        }
    }

    #[test]
    fn client_effect_shape_preserves_the_existing_row_revision_requirement() {
        let contract = r#"{
            "manage": {
                "version": 1, "scope": "project", "row": {},
                "commands": { "create": { "target": "row", "returns": "row" } }
            }
        }"#;
        let pin = pin_for(contract, "existing-provider");
        let mut legacy = json!({
            "id": OperationId::new(), "pin": pin, "method": "create",
            "project": "garden", "target": { "id": "row", "revision": "01" },
            "arguments": {}, "submitted": {},
        });
        assert!(
            super::super::Frozen::decode(&serde_json::to_vec(&legacy).unwrap())
                .is_ok()
        );
        legacy["target"].as_object_mut().unwrap().remove("revision");
        assert!(
            super::super::Frozen::decode(&serde_json::to_vec(&legacy).unwrap())
                .is_err()
        );
    }
}
