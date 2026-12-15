//! Values shared by UI clients, independent of their renderer and runtime.

use std::fmt;
pub mod activation;
pub mod active_work;
pub mod agent_form;
pub mod agent_keys;
pub mod agent_panel;
pub mod agent_settings;
pub mod agent_wakes;
pub mod agents_notices;
pub mod agents_overview;
pub mod beads_page;
pub mod binding;
pub mod bundle;
pub mod chatgpt_account;
pub mod codemode_card;
pub mod common;
pub mod compare_forks;
pub mod composer;
pub mod composer_context;
pub mod composer_media;
pub mod composer_model;
pub mod composer_slash;
pub mod composer_submit;
pub mod contract;
pub mod decide_settings;
pub mod diagnostic;
pub mod direnv_contributions;
pub mod direnv_settings;
pub mod google_account;
pub mod graph;
pub mod history;
pub mod imports;
pub mod inbox_list;
pub mod inbox_preview;
pub mod inspector;
pub mod issue_detail;
pub mod issue_form;
pub mod issue_triage;
pub mod issues_board;
pub mod luau_sdk;
pub mod mcp_actions;
pub mod mcp_contributions;
pub mod mcp_editor;
pub mod mcp_summary;
pub mod models_page;
pub mod new_run;
pub mod oauth_account;
pub mod openrouter_account;
pub mod operation;
pub mod outputs_destination;
pub mod outputs_read;
pub mod pair_flow;
pub mod phone_navigation;
pub mod phones_management;
pub mod plan;
pub mod plugin_chats;
pub mod plugin_details;
pub mod plugin_directory;
pub mod points;
pub mod project_picker;
pub mod read;
pub mod release;
pub mod remote;
pub mod repository_add;
pub mod repository_rows;
pub mod resolve;
pub mod review_draft;
pub mod review_merge;
pub mod review_open;
pub mod review_status;
pub mod route;
pub mod run_fork;
pub mod run_header;
pub mod run_steer;
pub mod search;
pub mod secret_entry;
pub mod setup;
pub mod setup_ready;
pub mod setup_repos;
pub mod sidebar;
pub mod slice;
#[cfg(test)]
pub(crate) mod test_kit;
pub mod tool_artifacts;
pub mod tool_output;
pub mod transcript_page;
pub mod transcript_text;
pub mod transcript_tools;
pub mod type_names;
pub mod vcs_cards;
pub mod vcs_landed;
pub mod workspace_conflicts;
pub mod workspace_diff;
pub mod workspace_discard;
pub mod workspace_extract;
pub mod workspace_filter;
pub mod workspace_move;
pub mod workspace_rail;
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

pub(crate) mod cbor_json {
    use std::collections::BTreeMap;

    use minicbor::{Decoder, Encoder, data::Type};
    use serde_json::{Map, Number, Value};

    const MAX_DEPTH: usize = 64;

    pub fn encode<C, W>(
        value: &Value,
        e: &mut Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>>
    where
        W: minicbor::encode::Write,
    {
        encode_value(value, e)
    }

    pub fn decode<'b, C>(
        d: &mut Decoder<'b>,
        _ctx: &mut C,
    ) -> Result<Value, minicbor::decode::Error> {
        decode_value(d, 0)
    }

    fn encode_value<W: minicbor::encode::Write>(
        value: &Value,
        e: &mut Encoder<W>,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        match value {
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
                    return Err(minicbor::encode::Error::message(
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
    ) -> Result<Value, minicbor::decode::Error> {
        if depth > MAX_DEPTH {
            return Err(minicbor::decode::Error::message(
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
                    minicbor::decode::Error::message(
                        "non-finite float in JSON value",
                    )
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
                let len = d.map()?;
                let mut map = Map::new();
                match len {
                    Some(n) => {
                        for _ in 0..n {
                            let k = d.str()?.to_owned();
                            let v = decode_value(d, depth + 1)?;
                            map.insert(k, v);
                        }
                    }
                    None => {
                        while d.datatype()? != Type::Break {
                            let k = d.str()?.to_owned();
                            let v = decode_value(d, depth + 1)?;
                            map.insert(k, v);
                        }
                        d.skip()?;
                    }
                }
                Ok(Value::Object(map))
            }
            other => Err(minicbor::decode::Error::message(format!(
                "unsupported CBOR type {other:?} for JSON value"
            ))),
        }
    }

    pub mod map {
        use super::*;

        pub fn encode<C, W>(
            map: &BTreeMap<String, Value>,
            e: &mut Encoder<W>,
            ctx: &mut C,
        ) -> Result<(), minicbor::encode::Error<W::Error>>
        where
            W: minicbor::encode::Write,
        {
            e.map(map.len() as u64)?;
            for (key, value) in map {
                e.str(key)?;
                super::encode(value, e, ctx)?;
            }
            Ok(())
        }

        pub fn decode<'b, C>(
            d: &mut Decoder<'b>,
            ctx: &mut C,
        ) -> Result<BTreeMap<String, Value>, minicbor::decode::Error> {
            let mut entries = BTreeMap::new();
            match d.map()? {
                Some(len) => {
                    for _ in 0..len {
                        let key = d.str()?.to_owned();
                        let value = super::decode(d, ctx)?;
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
                        let value = super::decode(d, ctx)?;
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

    #[hegel::test(test_cases = 100)]
    fn client_api_version_preserves_generated_exact_ids(tc: hegel::TestCase) {
        let id = tc.draw(hegel::generators::text().max_size(60));
        let revision = tc.draw(hegel::generators::text().max_size(60));
        assert_exact_strings(&id, &revision);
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
            assert!(
                name == "heiko-ui-client" || !name.starts_with("heiko-"),
                "{line}"
            );
            assert!(
                !matches!(name, "mlua" | "mlua-sys" | "rune" | "rune-core"),
                "{line}"
            );
        }
    }
}
