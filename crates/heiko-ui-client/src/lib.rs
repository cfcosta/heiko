//! Values shared by UI clients, independent of their renderer and runtime.

use std::fmt;
pub mod activation;
pub mod agent_form;
pub mod binding;
pub mod bundle;
pub mod common;
pub mod composer;
pub mod contract;
pub mod diagnostic;
pub mod graph;
pub mod imports;
pub mod issue_form;
pub mod luau_sdk;
pub mod mcp_summary;
pub mod oauth_account;
pub mod operation;
pub mod plan;
pub mod points;
pub mod project_picker;
pub mod release;
pub mod resolve;
pub mod route;
pub mod search;
pub mod secret_entry;
pub mod slice;
pub mod workspace_filter;
pub mod workspace_terminal;

use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// Required client API version. Unknown versions are rejected on input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub enum ApiVersion {
    V1,
}

impl TryFrom<u32> for ApiVersion {
    type Error = String;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::V1),
            _ => Err(format!("unsupported client API version {value}")),
        }
    }
}

impl From<ApiVersion> for u32 {
    fn from(_: ApiVersion) -> Self {
        1
    }
}

impl<C> minicbor::Encode<C> for ApiVersion {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.u32(u32::from(*self))?;
        Ok(())
    }
}

impl<'b, C> minicbor::Decode<'b, C> for ApiVersion {
    fn decode(
        d: &mut minicbor::Decoder<'b>,
        _ctx: &mut C,
    ) -> Result<Self, minicbor::decode::Error> {
        let value = d.u32()?;
        Self::try_from(value).map_err(minicbor::decode::Error::message)
    }
}

pub(crate) mod cbor_unique_map {
    use std::collections::BTreeMap;

    use minicbor::{Decode, Decoder, Encode, Encoder};

    pub fn encode<T, C, W>(
        map: &BTreeMap<String, T>,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>>
    where
        T: Encode<C>,
        W: minicbor::encode::Write,
    {
        e.map(map.len() as u64)?;
        for (key, value) in map {
            e.str(key)?;
            value.encode(e, ctx)?;
        }
        Ok(())
    }

    pub fn decode<'b, T, C>(
        d: &mut Decoder<'b>,
        ctx: &mut C,
    ) -> Result<BTreeMap<String, T>, minicbor::decode::Error>
    where
        T: Decode<'b, C>,
    {
        let mut entries = BTreeMap::new();
        match d.map()? {
            Some(len) => {
                for _ in 0..len {
                    let key = d.str()?.to_owned();
                    let value = T::decode(d, ctx)?;
                    if entries.insert(key, value).is_some() {
                        return Err(minicbor::decode::Error::message(
                            "duplicate map key",
                        ));
                    }
                }
            }
            None => {
                while d.datatype()? != minicbor::data::Type::Break {
                    let key = d.str()?.to_owned();
                    let value = T::decode(d, ctx)?;
                    if entries.insert(key, value).is_some() {
                        return Err(minicbor::decode::Error::message(
                            "duplicate map key",
                        ));
                    }
                }
                d.skip()?;
            }
        }
        Ok(entries)
    }
}

macro_rules! string_identifier {
    ($name:ident) => {
        #[derive(
            Debug,
            Clone,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            Serialize,
            Deserialize,
            minicbor::Encode,
            minicbor::Decode,
        )]
        #[serde(transparent)]
        #[cbor(transparent)]
        pub struct $name(#[n(0)] String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
    };
}

string_identifier!(PackageId);
string_identifier!(ContributionId);
string_identifier!(RecordId);
string_identifier!(Revision);

/// A contribution's name within a package and the API it requires.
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
pub struct ClientContribution {
    #[n(0)]
    pub api: ApiVersion,
    #[n(1)]
    pub package: PackageId,
    #[n(2)]
    pub contribution: ContributionId,
}

/// A client action bound to the exact snapshot revision that offered it.
#[derive(Clone, Debug, PartialEq, Eq, minicbor::Encode, minicbor::Decode)]
pub struct RevisionBinding<A> {
    #[n(0)]
    pub action: A,
    #[n(1)]
    pub revision: String,
}

impl<A> RevisionBinding<A> {
    pub fn new(revision: impl Into<String>, action: A) -> Self {
        Self {
            action,
            revision: revision.into(),
        }
    }
}

/// A client action bound to both a run identifier and snapshot revision.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
pub struct RunBinding<A> {
    #[n(0)]
    pub run: String,
    #[n(1)]
    pub revision: String,
    #[n(2)]
    pub action: A,
}

impl<A> RunBinding<A> {
    pub fn new(
        run: impl Into<String>,
        revision: impl Into<String>,
        action: A,
    ) -> Self {
        Self {
            run: run.into(),
            revision: revision.into(),
            action,
        }
    }
}

/// A client action bound to a form instance identifier and snapshot revision.
#[derive(Clone, Debug, PartialEq, Eq, minicbor::Encode, minicbor::Decode)]
pub struct InstanceBinding<A> {
    #[n(0)]
    pub instance: String,
    #[n(1)]
    pub revision: String,
    #[n(2)]
    pub action: A,
}

impl<A> InstanceBinding<A> {
    pub fn new(
        instance: impl Into<String>,
        revision: impl Into<String>,
        action: A,
    ) -> Self {
        Self {
            instance: instance.into(),
            revision: revision.into(),
            action,
        }
    }
}

/// The exact reference for a row, including the revision the client saw.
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
pub struct RecordRef {
    #[n(0)]
    pub id: RecordId,
    #[n(1)]
    pub revision: Revision,
}

/// A malformed client value, with the path of the first invalid field.
#[derive(Debug, Clone, PartialEq, Eq, minicbor::Encode, minicbor::Decode)]
pub struct ContractError {
    #[n(0)]
    pub path: String,
    #[n(1)]
    pub message: String,
}

impl fmt::Display for ContractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

impl std::error::Error for ContractError {}

/// Decodes a client value and preserves the failing field's path.
pub fn decode_json<T: DeserializeOwned>(
    input: &str,
) -> Result<T, ContractError> {
    let mut decoder = serde_json::Deserializer::from_str(input);
    let value =
        serde_path_to_error::deserialize(&mut decoder).map_err(|error| {
            ContractError {
                path: error.path().to_string(),
                message: error.inner().to_string(),
            }
        })?;
    decoder.end().map_err(|error| ContractError {
        path: ".".to_owned(),
        message: error.to_string(),
    })?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Serialize, Deserialize)]
    struct Selection {
        target: RecordRef,
    }

    #[test]
    fn client_api_version_rejects_unknown_versions_and_numeric_identifiers() {
        let valid =
            r#"{"api":1,"package":"checklist","contribution":"overview"}"#;
        let contribution = decode_json::<ClientContribution>(valid).unwrap();
        assert_eq!(serde_json::to_string(&contribution).unwrap(), valid);
        let newer = valid.replace(r#""api":1"#, r#""api":2"#);
        let error = decode_json::<ClientContribution>(&newer).unwrap_err();
        assert_eq!(error.path, "api");
        assert!(error.message.contains("unsupported client API version 2"));

        for (input, field) in [
            (
                r#"{"target":{"id":9007199254740993,"revision":"007"}}"#,
                "target.id",
            ),
            (
                r#"{"target":{"id":"007","revision":{"invalid":true}}}"#,
                "target.revision",
            ),
        ] {
            let result = decode_json::<Selection>(input);
            assert_eq!(result.err().unwrap().path, field);
        }
        for (id, version) in [("9007199254740993", "007"), ("café/🏔", "零")]
        {
            assert_exact_strings(id, version);
        }
    }

    fn assert_exact_strings(id: &str, revision: &str) {
        let record = RecordRef {
            id: RecordId::new(id),
            revision: Revision::new(revision),
        };
        let once =
            decode_json::<RecordRef>(&serde_json::to_string(&record).unwrap())
                .unwrap();
        let twice =
            decode_json::<RecordRef>(&serde_json::to_string(&once).unwrap())
                .unwrap();
        assert_eq!(twice.id.as_str(), id);
        assert_eq!(twice.revision.as_str(), revision);
    }

    /// A request's `arguments`, as `operation` and `operation::create`
    /// encode them.
    #[derive(Debug, PartialEq, minicbor::Encode, minicbor::Decode)]
    struct Arguments(
        #[cbor(n(0), with = "heiko_cbor_json::btree")]
        std::collections::BTreeMap<String, serde_json::Value>,
    );

    /// The bytes of `{"a": [1, -7, 3.25, "x", true, null], "b": 2}`
    /// are what they were with this crate's own codec, keys in order.
    #[test]
    fn argument_bytes_are_pinned() {
        let arguments = Arguments(
            [
                ("b".to_owned(), serde_json::json!(2)),
                (
                    "a".to_owned(),
                    serde_json::json!([1, -7, 3.25, "x", true, null]),
                ),
            ]
            .into(),
        );
        let bytes = minicbor::to_vec(&arguments).unwrap();
        assert_eq!(
            bytes,
            [
                0x81, 0xa2, 0x61, b'a', 0x86, 0x01, 0x26, 0xfb, 0x40, 0x0a, 0,
                0, 0, 0, 0, 0, 0x61, b'x', 0xf5, 0xf6, 0x61, b'b', 0x02,
            ]
        );
        assert_eq!(minicbor::decode::<Arguments>(&bytes).unwrap(), arguments);
    }

    /// An argument named twice is refused, in both length forms and
    /// inside an argument's value.
    #[test]
    fn an_argument_written_twice_is_refused() {
        let twice: [&[u8]; 3] = [
            &[0x81, 0xa2, 0x61, b'a', 0x01, 0x61, b'a', 0x02],
            &[0x81, 0xbf, 0x61, b'a', 0x01, 0x61, b'a', 0x02, 0xff],
            &[
                0x81, 0xa1, 0x61, b'p', 0xa2, 0x61, b'a', 0x01, 0x61, b'a',
                0x02,
            ],
        ];
        for bytes in twice {
            let error = minicbor::decode::<Arguments>(bytes).unwrap_err();
            assert!(
                error.to_string().contains("duplicate map key"),
                "{error}"
            );
        }
    }

    #[test]
    fn client_api_version_dependency_boundary() {
        let output = std::process::Command::new(env!("CARGO"))
            .args([
                "tree",
                "--offline",
                "--locked",
                "-p",
                "heiko-ui-client",
                "-e",
                "normal",
                "--prefix",
                "none",
                "--format",
                "{p}",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        for line in String::from_utf8(output.stdout).unwrap().lines() {
            let name = line.split_whitespace().next().unwrap();
            // The one heiko crate allowed: the JSON-as-CBOR codec. It
            // depends on no heiko crate, so it brings none with it.
            assert!(
                matches!(name, "heiko-ui-client" | "heiko-cbor-json")
                    || !name.starts_with("heiko-"),
                "{line}"
            );
            assert!(
                !matches!(name, "mlua" | "mlua-sys" | "rune" | "rune-core"),
                "{line}"
            );
        }
    }
}
