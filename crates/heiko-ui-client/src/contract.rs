//! The public, versioned schema for a project service.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    num::NonZeroU32,
};

use serde::{Deserialize, Deserializer, Serialize, de};

use crate::{ContractError, decode_json};

pub const MAX_QUERY_LIMIT: u32 = 1000;

/// Published services indexed by their local name within the provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ServiceContract(
    #[serde(deserialize_with = "unique_names")] pub BTreeMap<String, Service>,
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    pub version: NonZeroU32,
    pub scope: Scope,
    #[serde(deserialize_with = "unique_names")]
    pub row: BTreeMap<String, FieldType>,
    #[serde(default, deserialize_with = "unique_names")]
    pub queries: BTreeMap<String, Query>,
    #[serde(default, deserialize_with = "unique_names")]
    pub commands: BTreeMap<String, Command>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Project,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldType {
    String,
    Boolean,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub returns: QueryResult,
    pub limit: QueryLimit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryResult {
    Rows,
    Graph(GraphShape),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphShape {
    pub links: GraphLinkShape,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphLinkShape {
    /// Maximum links per record. The query limit bounds records and picker IDs.
    pub limit: QueryLimit,
    pub kinds: Vec<GraphLinkKind>,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum GraphLinkKind {
    Blocks,
    Parent,
    FoundWhile,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    /// Row commands always require a record ID and expected revision.
    pub target: Row,
    pub returns: Row,
    #[serde(default)]
    pub offline: OfflinePolicy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Row {
    Row,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum OfflinePolicy {
    #[default]
    OnlineOnly,
    Queue,
}

impl ServiceContract {
    pub fn parse_json(input: &str) -> Result<Self, ContractError> {
        let contract: Self = decode_json(input)?;
        contract.validate()?;
        Ok(contract)
    }

    pub fn validate(&self) -> Result<(), ContractError> {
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
            for query in service.queries.keys() {
                check_identifier(query, &format!("{name}.queries.{query}"))?;
            }
            for (query, result) in &service.queries {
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
            for command in service.commands.keys() {
                let path = format!("{name}.commands.{command}");
                check_identifier(command, &path)?;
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
pub fn is_identifier(name: &str) -> bool {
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
