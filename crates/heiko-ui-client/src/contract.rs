//! The public, versioned schema for a project service.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    num::NonZeroU32,
};

use serde::{Deserialize, Deserializer, Serialize, de};
use serde_json::Value;

use crate::{ContractError, PackageId, RecordId, Revision, decode_json};

mod arguments;

pub use arguments::{
    ArgumentType,
    MAX_SERVER_NAME_BYTES,
    MAX_SERVER_NAMES,
    valid_server_name,
};

/// A read is shared only by consumers with the same authorization and scope.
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
#[serde(deny_unknown_fields)]
pub struct QueryScope {
    #[n(0)]
    pub host: String,
    #[n(1)]
    pub principal: String,
    #[n(2)]
    pub provider: PackageId,
    #[n(3)]
    pub service: String,
    #[n(4)]
    pub project: String,
    #[n(5)]
    pub version: NonZeroU32,
    #[n(6)]
    pub query: String,
    #[n(7)]
    pub arguments: BTreeMap<String, FieldValue>,
}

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
#[serde(deny_unknown_fields)]
pub struct Cursor {
    #[n(0)]
    pub scope: QueryScope,
    #[n(1)]
    pub snapshot: Revision,
    #[n(2)]
    pub token: String,
}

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
#[serde(deny_unknown_fields)]
pub struct QueryKey {
    #[n(0)]
    pub scope: QueryScope,
    #[n(1)]
    pub cursor: Option<Cursor>,
}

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
#[serde(untagged)]
pub enum FieldValue {
    #[n(0)]
    Boolean(#[n(0)] bool),
    #[n(1)]
    String(#[n(0)] String),
}

pub const MAX_QUERY_LIMIT: u32 = 1000;
const MAX_QUERY_FILTER_BYTES: usize = 16 * 1024;
const MAX_COMMAND_ARGUMENTS: usize = 8;
const MAX_ARGUMENT_NAME_BYTES: usize = 64;
pub const MAX_COMMAND_ARGUMENT_BYTES: usize = 16 * 1024;
const MAX_COMMAND_ARGUMENT_TOTAL_BYTES: usize = 32 * 1024;

/// Published services indexed by their local name within the provider.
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
#[serde(transparent)]
#[cbor(transparent)]
pub struct ServiceContract(
    #[serde(deserialize_with = "unique_names")]
    #[cbor(n(0), with = "crate::cbor_unique_map")]
    pub BTreeMap<String, Service>,
);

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
pub struct Service {
    #[n(0)]
    pub version: NonZeroU32,
    #[n(1)]
    pub scope: Scope,
    #[serde(deserialize_with = "unique_names")]
    #[cbor(n(2), with = "crate::cbor_unique_map")]
    pub row: BTreeMap<String, FieldType>,
    #[serde(default, deserialize_with = "unique_names")]
    #[cbor(n(3), with = "crate::cbor_unique_map")]
    pub queries: BTreeMap<String, Query>,
    #[serde(default, deserialize_with = "unique_names")]
    #[cbor(n(4), with = "crate::cbor_unique_map")]
    pub commands: BTreeMap<String, Command>,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum Scope {
    #[n(0)]
    Project,
    #[n(1)]
    Host,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum FieldType {
    #[n(0)]
    String,
    #[n(1)]
    Boolean,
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
#[serde(deny_unknown_fields)]
pub struct Query {
    #[n(0)]
    pub returns: QueryResult,
    #[n(1)]
    pub limit: QueryLimit,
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
#[serde(rename_all = "snake_case")]
pub enum QueryResult {
    #[n(0)]
    Rows,
    #[n(1)]
    Paged(#[n(0)] PageQuery),
    #[n(2)]
    Graph(#[n(0)] GraphShape),
    #[n(3)]
    Record(#[n(0)] RecordQuery),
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
#[serde(deny_unknown_fields)]
pub struct PageQuery {
    /// Public row field sorted ascending, with the native record ID as a tie-breaker.
    #[n(0)]
    pub sort_by: String,
    /// When specified, the query requires one equality argument of this field's type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[n(1)]
    pub filter_by: Option<String>,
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
#[serde(deny_unknown_fields)]
pub struct RecordQuery {
    /// The revision-bound edit that consumes this query's returned row.
    #[n(0)]
    pub edit: String,
}

impl Query {
    pub fn record_target(
        &self,
        arguments: &BTreeMap<String, FieldValue>,
    ) -> Option<RecordId> {
        if !matches!(self.returns, QueryResult::Record(_))
            || arguments.len() != 1
        {
            return None;
        }
        let FieldValue::String(id) = arguments.get("id")? else {
            return None;
        };
        if id.is_empty()
            || id.len() > 1024
            || id.trim() != id
            || matches!(id.as_str(), "." | "..")
            || id.contains(['/', '\\'])
            || id.chars().any(char::is_control)
        {
            return None;
        }
        Some(RecordId::new(id))
    }

    pub fn accepts_arguments(
        &self,
        arguments: &BTreeMap<String, FieldValue>,
        row: &BTreeMap<String, FieldType>,
    ) -> bool {
        match &self.returns {
            QueryResult::Record(_) => self.record_target(arguments).is_some(),
            QueryResult::Paged(page) => match &page.filter_by {
                None => arguments.is_empty(),
                Some(field) => {
                    arguments.len() == 1
                        && match (row.get(field), arguments.get(field)) {
                            (
                                Some(FieldType::Boolean),
                                Some(FieldValue::Boolean(_)),
                            ) => true,
                            (
                                Some(FieldType::String),
                                Some(FieldValue::String(value)),
                            ) => value.len() <= MAX_QUERY_FILTER_BYTES,
                            _ => false,
                        }
                }
            },
            QueryResult::Rows | QueryResult::Graph(_) => arguments.is_empty(),
        }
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
#[serde(deny_unknown_fields)]
pub struct GraphShape {
    #[n(0)]
    pub links: GraphLinkShape,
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
#[serde(deny_unknown_fields)]
pub struct GraphLinkShape {
    /// Maximum links per record. The query limit bounds records and picker IDs.
    #[n(0)]
    pub limit: QueryLimit,
    #[n(1)]
    pub kinds: Vec<GraphLinkKind>,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum GraphLinkKind {
    #[n(0)]
    Blocks,
    #[n(1)]
    Parent,
    #[n(2)]
    FoundWhile,
    #[n(3)]
    Related,
}

impl GraphLinkKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Blocks => "blocks",
            Self::Parent => "parent",
            Self::FoundWhile => "found_while",
            Self::Related => "related",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub struct QueryLimit(u32);

impl TryFrom<u32> for QueryLimit {
    type Error = String;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        if (1..=MAX_QUERY_LIMIT).contains(&value) {
            Ok(Self(value))
        } else {
            Err(format!(
                "query limit must be between 1 and {MAX_QUERY_LIMIT}"
            ))
        }
    }
}

impl From<QueryLimit> for u32 {
    fn from(limit: QueryLimit) -> Self {
        limit.0
    }
}

impl<C> minicbor::Encode<C> for QueryLimit {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.u32(self.0)?;
        Ok(())
    }
}

impl<'b, C> minicbor::Decode<'b, C> for QueryLimit {
    fn decode(
        d: &mut minicbor::Decoder<'b>,
        _ctx: &mut C,
    ) -> Result<Self, minicbor::decode::Error> {
        let value = d.u32()?;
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
#[serde(deny_unknown_fields)]
pub struct Command {
    #[n(0)]
    pub target: CommandTarget,
    #[n(1)]
    pub returns: CommandResult,
    #[serde(default)]
    #[n(2)]
    pub offline: OfflinePolicy,
    #[serde(
        default,
        deserialize_with = "unique_names",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    #[cbor(n(3), with = "crate::cbor_unique_map")]
    pub arguments: BTreeMap<String, ArgumentType>,
    #[serde(default, skip_serializing_if = "CommandHandler::is_patch")]
    #[n(4)]
    pub handler: CommandHandler,
    #[serde(default, skip_serializing_if = "RowRevision::is_record")]
    #[n(5)]
    pub row_revision: RowRevision,
}

#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum CommandHandler {
    #[default]
    #[n(0)]
    Patch,
    #[n(1)]
    Transaction,
    #[n(2)]
    Effect,
}

impl CommandHandler {
    fn is_patch(&self) -> bool {
        *self == Self::Patch
    }
}

#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum RowRevision {
    #[default]
    #[n(0)]
    Record,
    #[n(1)]
    Project,
}

impl RowRevision {
    fn is_record(&self) -> bool {
        *self == Self::Record
    }
}

impl Command {
    fn validate_schema(&self, path: &str) -> Result<(), ContractError> {
        if self.arguments.len() > MAX_COMMAND_ARGUMENTS {
            return Err(ContractError {
                path: path.to_owned(),
                message: format!(
                    "at most {MAX_COMMAND_ARGUMENTS} command arguments are allowed"
                ),
            });
        }
        for name in self.arguments.keys() {
            let field = format!("{path}.{name}");
            check_identifier(name, &field)?;
            if name.len() > MAX_ARGUMENT_NAME_BYTES || reserved_argument(name) {
                return Err(ContractError {
                    path: field,
                    message: "argument name is reserved or too long".to_owned(),
                });
            }
        }
        Ok(())
    }

    pub(crate) fn validate_method(
        &self,
        scope: Scope,
        path: &str,
    ) -> Result<(), ContractError> {
        let message = match (self.target, self.returns, scope, self.handler) {
            (
                CommandTarget::Row,
                CommandResult::Row,
                Scope::Project,
                CommandHandler::Patch | CommandHandler::Transaction,
            ) if self
                .arguments
                .values()
                .all(|argument| argument.valid_for_row()) =>
            {
                None
            }
            (
                CommandTarget::Create,
                CommandResult::Repository,
                Scope::Host,
                CommandHandler::Effect,
            ) if self.offline == OfflinePolicy::OnlineOnly
                && self.row_revision == RowRevision::Record =>
            {
                None
            }
            (CommandTarget::Create, _, _, _) => Some(
                "create requires a host-scoped online effect returning a repository",
            ),
            _ => Some(
                "row commands require a project-scoped row handler and row result",
            ),
        };
        if let Some(message) = message {
            return Err(ContractError {
                path: path.to_owned(),
                message: message.to_owned(),
            });
        }
        if self.row_revision == RowRevision::Project
            && self.handler != CommandHandler::Transaction
        {
            return Err(ContractError {
                path: format!("{path}.row_revision"),
                message: "a project revision requires a transaction handler"
                    .to_owned(),
            });
        }
        Ok(())
    }

    /// Validate exact author-supplied values against this command's public pin.
    pub fn validate_arguments(
        &self,
        values: &BTreeMap<String, Value>,
    ) -> Result<(), ContractError> {
        self.validate_schema("arguments")?;
        for name in values.keys() {
            if !self.arguments.contains_key(name) {
                return Err(argument_error(name, "unexpected argument"));
            }
        }
        let mut total = 0;
        for (name, field) in &self.arguments {
            total += field
                .validate(values.get(name))
                .map_err(|message| argument_error(name, message))?;
        }
        if total > MAX_COMMAND_ARGUMENT_TOTAL_BYTES {
            return Err(ContractError {
                path: "arguments".to_owned(),
                message: "argument strings exceed the total byte limit"
                    .to_owned(),
            });
        }
        Ok(())
    }
}

fn argument_error(name: &str, message: &str) -> ContractError {
    ContractError {
        path: format!("arguments.{name}"),
        message: message.to_owned(),
    }
}

fn reserved_argument(name: &str) -> bool {
    let normalized = name.replace(['_', '-'], "").to_ascii_lowercase();
    matches!(
        normalized.as_str(),
        "id" | "target"
            | "targetid"
            | "record"
            | "recordid"
            | "revision"
            | "expectedrevision"
            | "provider"
            | "providerid"
            | "package"
            | "packageid"
            | "caller"
            | "callerid"
            | "principal"
            | "host"
            | "hostid"
            | "project"
            | "projectid"
            | "service"
            | "serviceversion"
            | "version"
            | "pin"
            | "scope"
            | "method"
            | "operation"
            | "operationid"
            | "submitted"
            | "grant"
            | "authorization"
            | "fingerprint"
            | "client"
            | "pairing"
    )
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum CommandTarget {
    #[n(0)]
    Row,
    #[n(1)]
    Create,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum CommandResult {
    #[n(0)]
    Row,
    #[n(1)]
    Repository,
}

#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum OfflinePolicy {
    #[default]
    #[n(0)]
    OnlineOnly,
    #[n(1)]
    Queue,
}

impl ServiceContract {
    pub fn parse_json(input: &str) -> Result<Self, ContractError> {
        let contract: Self = decode_json(input)?;
        contract.validate()?;
        Ok(contract)
    }

    pub fn validate(&self) -> Result<(), ContractError> {
        self.validate_operations(false)
    }

    /// Validates the operations a client imported. A record read can use
    /// the provider's edit revision even when this client cannot edit.
    pub fn validate_pin(&self) -> Result<(), ContractError> {
        self.validate_operations(true)
    }

    fn validate_operations(&self, subset: bool) -> Result<(), ContractError> {
        for (name, service) in &self.0 {
            check_identifier(name, name)?;
            for field in service.row.keys() {
                let path = format!("{name}.row.{field}");
                check_identifier(field, &path)?;
                if matches!(field.as_str(), "id" | "revision") {
                    return Err(ContractError {
                        path,
                        message: "record metadata is implicit".to_owned(),
                    });
                }
            }
            if service.scope == Scope::Host
                && (!service.row.is_empty() || !service.queries.is_empty())
            {
                return Err(ContractError {
                    path: name.clone(),
                    message: "host-scoped create services have no existing rows or queries".to_owned(),
                });
            }
            for query in service.queries.keys() {
                check_identifier(query, &format!("{name}.queries.{query}"))?;
            }
            for (query, result) in &service.queries {
                if let QueryResult::Paged(page) = &result.returns {
                    for (member, field) in [
                        ("sort_by", Some(&page.sort_by)),
                        ("filter_by", page.filter_by.as_ref()),
                    ] {
                        if let Some(field) = field
                            && !service.row.contains_key(field)
                        {
                            return Err(ContractError {
                                path: format!(
                                    "{name}.queries.{query}.returns.paged.{member}"
                                ),
                                message: "expected a declared public row field"
                                    .to_owned(),
                            });
                        }
                    }
                }
                if let QueryResult::Record(record) = &result.returns {
                    check_identifier(
                        &record.edit,
                        &format!("{name}.queries.{query}.returns.record.edit"),
                    )?;
                    let edit_is_valid = service
                        .commands
                        .get(&record.edit)
                        .map_or(subset, |edit| {
                            edit.handler == CommandHandler::Transaction
                                && edit.row_revision == RowRevision::Project
                        });
                    if u32::from(result.limit) != 1 || !edit_is_valid {
                        return Err(ContractError {
                            path: format!("{name}.queries.{query}"),
                            message: "a record read requires limit one and a declared project edit".to_owned(),
                        });
                    }
                }
                let QueryResult::Graph(graph) = &result.returns else {
                    continue;
                };
                let kinds = &graph.links.kinds;
                if kinds.is_empty()
                    || kinds.iter().collect::<BTreeSet<_>>().len()
                        != kinds.len()
                {
                    return Err(ContractError {
                        path: format!(
                            "{name}.queries.{query}.returns.graph.links.kinds"
                        ),
                        message: "graph link kinds must be nonempty and unique"
                            .to_owned(),
                    });
                }
                if !service.commands.is_empty() {
                    return Err(ContractError {
                        path: format!("{name}.commands"),
                        message: "graph services are read-only".to_owned(),
                    });
                }
            }
            for (command, descriptor) in &service.commands {
                let path = format!("{name}.commands.{command}");
                check_identifier(command, &path)?;
                descriptor.validate_schema(&format!("{path}.arguments"))?;
                descriptor.validate_method(service.scope, &path)?;
                if service.queries.contains_key(command) {
                    return Err(ContractError {
                        path,
                        message: "operation also declared as a query"
                            .to_owned(),
                    });
                }
            }
        }
        Ok(())
    }
}

/// Service and operation names are case-sensitive ASCII identifiers.
pub(crate) fn is_identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
        })
}

fn check_identifier(name: &str, path: &str) -> Result<(), ContractError> {
    if is_identifier(name) && name != "heiko" {
        Ok(())
    } else {
        Err(ContractError {
            path: path.to_owned(),
            message: format!("{name:?} is not an available identifier"),
        })
    }
}

pub fn unique_names<'de, D, T>(
    deserializer: D,
) -> Result<BTreeMap<String, T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct NamedValues<T>(std::marker::PhantomData<T>);

    impl<'de, T: Deserialize<'de>> de::Visitor<'de> for NamedValues<T> {
        type Value = BTreeMap<String, T>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a table with unique named fields")
        }

        fn visit_map<A: de::MapAccess<'de>>(
            self,
            mut fields: A,
        ) -> Result<Self::Value, A::Error> {
            let mut entries = BTreeMap::new();
            while let Some((name, value)) = fields.next_entry::<String, T>()? {
                if entries.insert(name.clone(), value).is_some() {
                    return Err(de::Error::custom(format!(
                        "duplicate name {name:?}"
                    )));
                }
            }
            Ok(entries)
        }
    }

    deserializer.deserialize_map(NamedValues(std::marker::PhantomData))
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    const TASKS: &str = r#"{"tasks":{"version":1,"scope":"project","row":{"title":"string","done":"boolean"},"queries":{"list":{"returns":"rows","limit":50}},"commands":{"finish":{"target":"row","returns":"row","offline":"queue"}}}}"#;

    #[test]
    fn client_command_arguments_keep_old_pins_and_check_schema_and_value_bounds()
     {
        use serde_json::json;

        use crate::{
            PackageId,
            imports::ServiceImport,
            resolve::{PublishedService, Resolution, resolve},
        };

        for source in [
            TASKS.to_owned(),
            TASKS.replace(
                r#""offline":"queue""#,
                r#""offline":"queue","arguments":{}"#,
            ),
        ] {
            let tasks = ServiceContract::parse_json(&source)
                .unwrap()
                .0
                .remove("tasks")
                .unwrap();
            let package = PackageId::new("tracker");
            let service = PublishedService {
                provider: package.clone(),
                name: "tracker.tasks".to_owned(),
                schema: tasks,
            };
            let request = ServiceImport {
                service: service.name.clone(),
                version: service.schema.version,
                queries: ["list".to_owned()].into(),
                commands: ["finish".to_owned()].into(),
                optional: false,
            };
            let resolved = resolve(
                &package,
                &[service],
                &[],
                &BTreeMap::new(),
                [("tasks".to_owned(), request)],
                &BTreeMap::new(),
            )
            .unwrap();
            let Resolution::Available(pin) = &resolved["tasks"] else {
                panic!("expected a pin")
            };
            assert_eq!(
                pin.fingerprint,
                "c6c2402bd4a05cef3e3f5214217e1a51b17b09483e3d32a201ef96fe3624251d"
            );
            assert!(
                !serde_json::to_string(&pin.public)
                    .unwrap()
                    .contains("arguments")
            );
            assert!(
                pin.commands["finish"]
                    .validate_arguments(&BTreeMap::new())
                    .is_ok()
            );
            assert!(
                pin.commands["finish"]
                    .validate_arguments(&[("done".into(), json!(true))].into())
                    .is_err()
            );
        }

        let schema = |arguments| {
            TASKS.replace(
                r#""offline":"queue""#,
                &format!(r#""offline":"queue","arguments":{arguments}"#),
            )
        };
        for name in [
            "target",
            "record-id",
            "Provider",
            "caller",
            "ExpectedRevision",
            "operation_id",
            "project",
        ] {
            let invalid =
                ServiceContract::parse_json(&schema(json!({name: "string"})))
                    .unwrap_err();
            assert_eq!(
                invalid.path,
                format!("tasks.commands.finish.arguments.{name}")
            );
        }
        let excessive = (0..9)
            .map(|n| (format!("a{n}"), ArgumentType::String))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(
            ServiceContract::parse_json(&schema(json!(excessive)))
                .unwrap_err()
                .path,
            "tasks.commands.finish.arguments"
        );
        let typed = ServiceContract::parse_json(&schema(
            json!({"confirmed":"boolean","title":"string"}),
        ))
        .unwrap();
        let edit = &typed.0["tasks"].commands["finish"];
        let mut args = [
            ("confirmed".into(), json!(true)),
            ("title".into(), json!("α".repeat(8192))),
        ]
        .into();
        assert!(edit.validate_arguments(&args).is_ok());
        args.insert("confirmed".into(), json!("true"));
        assert_eq!(
            edit.validate_arguments(&args).unwrap_err().path,
            "arguments.confirmed"
        );
    }

    #[test]
    fn client_contract_shape_round_trips_and_defaults_offline_to_online() {
        let contract = ServiceContract::parse_json(TASKS).unwrap();
        let tasks = &contract.0["tasks"];
        assert_eq!(tasks.version.get(), 1);
        assert_eq!(u32::from(tasks.queries["list"].limit), 50);
        assert_eq!(tasks.commands["finish"].offline, OfflinePolicy::Queue);
        assert_eq!(
            ServiceContract::parse_json(
                &serde_json::to_string(&contract).unwrap()
            )
            .unwrap(),
            contract
        );

        let online = ServiceContract::parse_json(
            &TASKS.replace(r#","offline":"queue""#, ""),
        )
        .unwrap();
        assert_eq!(
            online.0["tasks"].commands["finish"].offline,
            OfflinePolicy::OnlineOnly
        );
    }

    #[test]
    fn client_contract_shape_reports_exact_invalid_fields() {
        for (before, after, path) in [
            (r#""limit":50"#, r#""limit":0"#, "tasks.queries.list.limit"),
            (
                r#""limit":50"#,
                r#""limit":1001"#,
                "tasks.queries.list.limit",
            ),
            (r#""version":1"#, r#""version":1.5"#, "tasks.version"),
            (
                r#""title":"string""#,
                r#""title":"number""#,
                "tasks.row.title",
            ),
            (
                r#""title":"string""#,
                r#""revision":"string""#,
                "tasks.row.revision",
            ),
            (
                r#""title":"string""#,
                r#""title":"string","title":"string""#,
                "tasks.row",
            ),
            (r#""finish":"#, r#""list":"#, "tasks.commands.list"),
            (
                r#""offline":"queue""#,
                r#""offline":"later""#,
                "tasks.commands.finish.offline",
            ),
            (
                r#""returns":"rows""#,
                r#""returns":"rows","extra":true"#,
                "tasks.queries.list.extra",
            ),
        ] {
            let error =
                ServiceContract::parse_json(&TASKS.replace(before, after))
                    .unwrap_err();
            assert_eq!(error.path, path, "{error}");
        }
    }

    #[hegel::test(test_cases = 100)]
    fn client_contract_shape_is_deterministic_across_order_and_services(
        tc: TestCase,
    ) {
        let other = tc.draw(gs::from_regex("team_[a-z]{1,8}"));
        let limit = tc.draw(
            gs::integers::<u32>()
                .min_value(1)
                .max_value(MAX_QUERY_LIMIT),
        );
        let body = TASKS
            .strip_prefix(r#"{"tasks":"#)
            .unwrap()
            .strip_suffix('}')
            .unwrap()
            .replace(r#""limit":50"#, &format!(r#""limit":{limit}"#));
        let forward = format!(r#"{{"tasks":{body},"{other}":{body}}}"#);
        let reversed = format!(r#"{{"{other}":{body},"tasks":{body}}}"#);
        let parsed = ServiceContract::parse_json(&forward).unwrap();
        assert_eq!(parsed.0.len(), 2);
        assert_eq!(u32::from(parsed.0[&other].queries["list"].limit), limit);
        assert_eq!(
            serde_json::to_vec(&parsed).unwrap(),
            serde_json::to_vec(
                &ServiceContract::parse_json(&reversed).unwrap()
            )
            .unwrap()
        );
        let duplicate = format!(r#"{{"tasks":{body},"tasks":{body}}}"#);
        assert!(ServiceContract::parse_json(&duplicate).is_err());
    }
}
