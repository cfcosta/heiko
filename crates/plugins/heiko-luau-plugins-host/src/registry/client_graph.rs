//! Bounded graph projection over one authorized project-store turn.

use std::{collections::BTreeMap, time::Duration};

use heiko_ui_client::{
    RecordId,
    Revision,
    contract::{FieldType, GraphLinkKind, Query, QueryResult},
    graph::{GraphRecord, GraphResult, Incomplete, Link},
    read::{FieldValue, QueryKey, QueryScope},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{
    Registry,
    client_authority::{Call, Caller, Operation, Refusal},
    client_records::valid_record_id,
};
use crate::{
    client_services::RegisteredService,
    runtime,
    store::{ListOpts, Session},
};

const MAX_SOURCE_ROWS: usize = 1_000;
const READ_BATCH: usize = 16;
const MAX_PROJECTION_BYTES: usize = 256 * 1024;
const LIMIT: Duration = Duration::from_millis(500);

const PROJECT: &str = r#"
local service = require("plugin").services[__service]
return service.queries[__query](__records, __params)
"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Refused(Refusal),
    InvalidArguments,
    Storage(String),
    InvalidRecord { key: String },
    Projection(String),
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
enum Projection {
    Complete {
        epic: Option<RecordId>,
        picker: Vec<RecordId>,
        records: BTreeMap<String, GraphRecord>,
    },
    Incomplete {
        reason: Incomplete,
    },
}

impl Registry {
    /// Captures the bounded public input to the query, releases the store turn,
    /// and runs the projection with no plugin capabilities or store handles.
    pub async fn query_client_graph(
        &self,
        caller: Caller,
        call: Call,
    ) -> Result<GraphResult, Error> {
        let reserved = self
            .reserve_client_service(caller.clone(), call.clone())
            .map_err(Error::Refused)?;
        let digest = reserved.digest().to_owned();
        let store = self
            .stores()
            .of(call.pin.provider.as_str(), &call.project)
            .await
            .map_err(Error::Storage)?;
        let session = store.session().await;
        let (key, service_name, query, service, modules) = reserved
            .start(|authorized| {
                let Operation::Query(name) = &call.operation else {
                    return Err(Error::InvalidArguments);
                };
                let service = authorized.service;
                let query = &service.schema.queries[name];
                if !matches!(query.returns, QueryResult::Graph(_)) {
                    return Err(Error::InvalidArguments);
                }
                let arguments = arguments(&call.arguments)?;
                let scope = QueryScope {
                    host: caller.host.clone(),
                    principal: caller.principal.clone(),
                    provider: call.pin.provider.clone(),
                    project: call.project.clone(),
                    service: call.pin.name.clone(),
                    version: call.pin.version,
                    query: name.clone(),
                    arguments,
                };
                let (_, service_name) = call
                    .pin
                    .name
                    .split_once('.')
                    .ok_or(Error::InvalidArguments)?;
                Ok((
                    QueryKey {
                        scope,
                        cursor: None,
                    },
                    service_name,
                    query.clone(),
                    service.clone(),
                    authorized.provider.modules.clone(),
                ))
            })
            .map_err(Error::Refused)??;
        let snapshot = match session.get("rev").await.map_err(Error::Storage)? {
            None => 0,
            Some(value) => value
                .as_u64()
                .ok_or_else(|| Error::InvalidRecord { key: "rev".into() })?,
        };
        let snapshot = Revision::new(snapshot.to_string());
        let source = capture(&session, &service, &query).await?;
        drop(session);

        // Permission or provider changes can race the store turn or the pure
        // projection. Check current authority again before exposing a result.
        let recheck = || {
            self.with_authorized(&caller, &call, Some(&digest), |_| ())
                .map_err(Error::Refused)
        };
        recheck()?;
        let projection = match source {
            Some(records) => {
                let QueryResult::Graph(shape) = &query.returns else {
                    unreachable!("graph queries were checked at reservation");
                };
                let params = json!({
                    "epic": key.scope.arguments.get("epic"),
                    "limit": u32::from(query.limit),
                    "link_limit": u32::from(shape.links.limit),
                });
                let output = runtime::evaluate_with_inputs(
                    call.pin.provider.as_str(),
                    modules,
                    PROJECT.into(),
                    vec![
                        ("__service".into(), json!(service_name)),
                        ("__query".into(), json!(key.scope.query)),
                        ("__records".into(), json!(records)),
                        ("__params".into(), params),
                    ],
                    LIMIT,
                    CancellationToken::new(),
                )
                .await
                .map_err(Error::Projection)?;
                if serde_json::to_vec(&output).map_err(projection_error)?.len()
                    > MAX_PROJECTION_BYTES
                {
                    Projection::Incomplete {
                        reason: Incomplete::Bounds,
                    }
                } else {
                    serde_json::from_value(output).map_err(projection_error)?
                }
            }
            None => Projection::Incomplete {
                reason: Incomplete::Bounds,
            },
        };
        recheck()?;
        let project = key.scope.project.clone();
        let result = match projection {
            Projection::Complete {
                epic,
                picker,
                records,
            } => GraphResult::Complete {
                project,
                snapshot,
                epic,
                picker,
                records,
            },
            Projection::Incomplete { reason } => GraphResult::Incomplete {
                project,
                snapshot,
                reason,
            },
        };
        result
            .validate(&key, &query, &service.schema.row)
            .map_err(|error| Error::Projection(error.to_string()))
    }
}

fn arguments(arguments: &Value) -> Result<BTreeMap<String, FieldValue>, Error> {
    let arguments = arguments.as_object().ok_or(Error::InvalidArguments)?;
    arguments
        .iter()
        .map(|(key, value)| {
            let id = value
                .as_str()
                .filter(|id| id.len() <= 128)
                .ok_or(Error::InvalidArguments)?;
            if key != "epic" || !valid_record_id(&RecordId::new(id)) {
                return Err(Error::InvalidArguments);
            }
            Ok((key.clone(), FieldValue::String(id.to_owned())))
        })
        .collect()
}

async fn capture(
    session: &Session,
    service: &RegisteredService,
    query: &Query,
) -> Result<Option<BTreeMap<String, GraphRecord>>, Error> {
    let QueryResult::Graph(shape) = &query.returns else {
        return Err(Error::InvalidArguments);
    };
    let mut source = BTreeMap::new();
    let mut cursor = None;
    let mut bytes = 0usize;
    loop {
        let entries = session
            .list_range(
                &service.prefix,
                ListOpts {
                    from: cursor.as_deref(),
                    limit: Some(READ_BATCH + 1),
                    ..ListOpts::default()
                },
            )
            .await
            .map_err(Error::Storage)?;
        let more = entries.len() == READ_BATCH + 1;
        for (key, value) in entries {
            if cursor.as_deref() == Some(key.as_str()) {
                continue;
            }
            if source.len() >= MAX_SOURCE_ROWS {
                return Ok(None);
            }
            let id = key.strip_prefix(&service.prefix).unwrap_or_default();
            let invalid = || Error::InvalidRecord { key: key.clone() };
            if !valid_record_id(&RecordId::new(id))
                || value["id"].as_str() != Some(id)
            {
                return Err(invalid());
            }
            let item = record(&value, &service.schema.row, &shape.links.kinds)
                .ok_or_else(invalid)?;
            bytes += key.len()
                + serde_json::to_vec(&item).map_err(projection_error)?.len();
            if bytes > MAX_PROJECTION_BYTES {
                return Ok(None);
            }
            source.insert(id.to_owned(), item);
            cursor = Some(key);
        }
        if !more {
            return Ok(Some(source));
        }
    }
}

fn record(
    value: &Value,
    schema: &BTreeMap<String, FieldType>,
    allowed_links: &[GraphLinkKind],
) -> Option<GraphRecord> {
    let fields = schema
        .iter()
        .map(|(name, kind)| {
            let value = value.get(name)?;
            let field = match kind {
                FieldType::Boolean => FieldValue::Boolean(value.as_bool()?),
                FieldType::String => {
                    FieldValue::String(value.as_str()?.to_owned())
                }
            };
            Some((name.clone(), field))
        })
        .collect::<Option<_>>()?;
    let mut links = Vec::new();
    if let Some(stored) = value.get("links").filter(|stored| !stored.is_null())
    {
        // Legacy empty Luau tables can be encoded as an empty object.
        if !stored.as_object().is_some_and(serde_json::Map::is_empty) {
            for link in stored.as_array()? {
                let kind = link.get("kind")?.as_str()?;
                let kind = allowed_links
                    .iter()
                    .find(|value| value.as_str() == kind)?;
                let id = RecordId::new(link.get("id")?.as_str()?);
                if !valid_record_id(&id) {
                    return None;
                }
                links.push(Link { kind: *kind, id });
            }
        }
    }
    Some(GraphRecord { fields, links })
}

fn projection_error(error: impl std::fmt::Display) -> Error {
    Error::Projection(error.to_string())
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeSet,
        future::{Future, poll_fn},
        task::Poll,
    };

    use heiko_ui_client::{
        PackageId,
        imports::ServiceImport,
        resolve::{PublicPin, PublishedService, Resolution, resolve},
    };

    use super::*;
    use crate::{
        built_in,
        registry::client_authority::{Grant, Policy, tests::caller},
        runtime::Loaded,
        store::Stores,
    };

    const PROVIDER: &str = "heiko-issues";
    const SERVICE: &str = "heiko-issues.issues";
    const GRAPH: &str = "graph";

    fn policy() -> Policy {
        Policy {
            host: "desk".into(),
            projects: BTreeMap::from([
                (
                    "owner".into(),
                    BTreeSet::from(["work".into(), "home".into()]),
                ),
                ("guest".into(), BTreeSet::from(["home".into()])),
            ]),
            approved_clients: ["owner", "guest"]
                .into_iter()
                .map(|principal| (principal.into(), PackageId::new("layout")))
                .collect(),
            selected_providers: BTreeMap::from([(
                SERVICE.into(),
                PackageId::new(PROVIDER),
            )]),
            grants: BTreeSet::from([Grant {
                principal: "owner".into(),
                caller: PackageId::new("layout"),
                project: "work".into(),
                provider: PackageId::new(PROVIDER),
                service: SERVICE.into(),
                operation: Operation::Query(GRAPH.into()),
            }]),
        }
    }

    async fn registry() -> (tempfile::TempDir, Registry, Loaded, PublicPin) {
        let root = tempfile::tempdir().unwrap();
        let files = built_in::files(PROVIDER).unwrap();
        let plugin = runtime::load(PROVIDER, files).await.unwrap();
        let schema = plugin.services["issues"].schema.clone();
        let services = resolve(
            &PackageId::new("layout"),
            &[],
            &[PublishedService {
                provider: PackageId::new(PROVIDER),
                name: SERVICE.into(),
                schema: schema.clone(),
            }],
            &BTreeMap::new(),
            [(
                GRAPH.into(),
                ServiceImport {
                    service: SERVICE.into(),
                    version: schema.version,
                    queries: BTreeSet::from([GRAPH.into()]),
                    commands: BTreeSet::new(),
                    optional: false,
                },
            )],
            &BTreeMap::new(),
        )
        .unwrap();
        let Resolution::Available(pin) = &services[GRAPH] else {
            panic!("Issues graph must resolve")
        };
        let registry = Registry::at(
            root.path().join("plugins"),
            root.path().join("allowed.json"),
            || {},
        )
        .with_stores(std::sync::Arc::new(Stores::at(
            root.path().join("stores"),
        )))
        .with_built_in(vec![plugin.clone()]);
        registry.lists_projects(&["work", "home"].map(|id| {
            heiko_ui_plugin::ProjectCtx {
                id: id.into(),
                name: id.into(),
                repos: Vec::new(),
            }
        }));
        registry.load_built_in().await;
        registry.set_client_service_policy(policy());
        (root, registry, plugin, pin.public.clone())
    }

    fn query(pin: &PublicPin, project: &str, epic: &str) -> Call {
        Call {
            project: project.into(),
            pin: pin.clone(),
            operation: Operation::Query(GRAPH.into()),
            arguments: json!({ "epic": epic }),
        }
    }

    fn issue(id: &str, category: &str, column: &str, links: Value) -> Value {
        json!({
            "id": id,
            "type": category,
            "title": format!("Issue {id}"),
            "column": column,
            "links": links,
            "description": "PRIVATE_DESCRIPTION",
            "notes": ["PRIVATE_NOTES"],
        })
    }

    async fn seed(
        registry: &Registry,
        project: &str,
        rev: u64,
        rows: &BTreeMap<String, Value>,
    ) {
        let store = registry.stores().of(PROVIDER, project).await.unwrap();
        let mut session = store.session().await;
        session.put("rev", json!(rev));
        for (id, issue) in rows {
            session.put(&format!("issue/{id}"), issue.clone());
        }
        session.commit().await.unwrap();
    }

    fn fixture() -> BTreeMap<String, Value> {
        [
            ("E", issue("E", "epic", "ready", json!([]))),
            (
                "A",
                issue(
                    "A",
                    "task",
                    "done",
                    json!([{ "kind": "parent", "id": "E" }]),
                ),
            ),
            (
                "B",
                issue(
                    "B",
                    "bug",
                    "ready",
                    json!([
                        { "kind": "blocks", "id": "A" },
                        { "kind": "parent", "id": "E" },
                    ]),
                ),
            ),
            ("Z", issue("Z", "epic", "ready", json!([]))),
            (
                "PRIVATE_UNRELATED",
                issue("PRIVATE_UNRELATED", "task", "ready", json!([])),
            ),
        ]
        .into_iter()
        .map(|(id, issue)| (id.into(), issue))
        .collect()
    }

    #[tokio::test]
    async fn client_graph_provider_projects_the_selected_epic_from_the_real_issues_store()
     {
        let (_root, registry, plugin, pin) = registry().await;
        let originals = fixture();
        seed(&registry, "work", 17, &originals).await;
        seed(
            &registry,
            "home",
            99,
            &BTreeMap::from([(
                "PRIVATE_OTHER_PROJECT".into(),
                issue("PRIVATE_OTHER_PROJECT", "epic", "ready", json!([])),
            )]),
        )
        .await;

        let actual = registry
            .query_client_graph(caller("owner"), query(&pin, "work", "E"))
            .await
            .unwrap();
        let encoded = serde_json::to_string(&actual).unwrap();
        for private in [
            "PRIVATE_DESCRIPTION",
            "PRIVATE_NOTES",
            "PRIVATE_UNRELATED",
            "PRIVATE_OTHER_PROJECT",
        ] {
            assert!(!encoded.contains(private), "{encoded}");
        }
        let GraphResult::Complete {
            project,
            snapshot,
            epic,
            picker,
            records,
        } = &actual
        else {
            panic!("stored Issues must produce a complete graph: {actual:?}");
        };
        assert_eq!(project, "work");
        assert_eq!(snapshot.as_str(), "17");
        assert_eq!(epic.as_ref().unwrap().as_str(), "E");
        assert_eq!(
            picker.iter().map(RecordId::as_str).collect::<Vec<_>>(),
            ["E", "Z"]
        );
        assert_eq!(
            records.keys().map(String::as_str).collect::<Vec<_>>(),
            ["A", "B", "E"]
        );
        assert_eq!(
            records["B"].links,
            [
                Link {
                    kind: GraphLinkKind::Blocks,
                    id: RecordId::new("A")
                },
                Link {
                    kind: GraphLinkKind::Parent,
                    id: RecordId::new("E")
                },
            ]
        );
        assert_eq!(
            records["A"].fields["column"],
            FieldValue::String("done".into())
        );

        let semantic = runtime::evaluate_with_inputs(
            PROVIDER,
            plugin.modules.clone(),
            r#"
local graph = require("graph")
local unpacked = {}
for id, record in pairs(__projected.records) do
    unpacked[id] = {
        type = record.fields.type, title = record.fields.title,
        column = record.fields.column, links = record.links,
    }
end
for _, id in ipairs(__projected.picker) do
    unpacked[id] = unpacked[id] or { type = "epic" }
end
return {
    actual = graph.presentation(unpacked, { epic = __projected.epic }),
    expected = graph.presentation(__source, { epic = __projected.epic }),
}
"#
            .into(),
            vec![
                ("__projected".into(), json!(actual)),
                ("__source".into(), json!(originals)),
            ],
            LIMIT,
            CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(semantic["actual"], semantic["expected"]);
        assert_eq!(semantic["actual"]["edges"], json!([["A", "B"]]));
        assert_eq!(semantic["actual"]["done"], 1);
        assert_eq!(semantic["actual"]["total"], 2);
        assert_eq!(
            registry
                .query_client_graph(caller("guest"), query(&pin, "work", "E"))
                .await,
            Err(Error::Refused(Refusal::UnknownProject))
        );
        assert_eq!(
            registry
                .query_client_graph(caller("owner"), query(&pin, "home", "E"))
                .await,
            Err(Error::Refused(Refusal::GrantRequired))
        );
        let mut wrong = caller("owner");
        wrong.host = "another-computer".into();
        assert_eq!(
            registry
                .query_client_graph(wrong, query(&pin, "work", "E"))
                .await,
            Err(Error::Refused(Refusal::WrongHost))
        );
    }

    #[tokio::test]
    async fn client_graph_provider_reads_one_revision_and_rechecks_permission_after_waiting()
     {
        let (_root, registry, _, pin) = registry().await;
        seed(&registry, "work", 17, &fixture()).await;
        let store = registry.stores().of(PROVIDER, "work").await.unwrap();
        let mut edit = store.session().await;
        let mut pending = std::pin::pin!(
            registry
                .query_client_graph(caller("owner"), query(&pin, "work", "E"))
        );
        assert!(
            poll_fn(|cx| Poll::Ready(pending.as_mut().poll(cx).is_pending()))
                .await
        );
        edit.put("rev", json!(18));
        edit.put(
            "issue/A",
            issue(
                "A",
                "task",
                "ready",
                json!([{ "kind": "parent", "id": "E" }]),
            ),
        );
        edit.commit().await.unwrap();
        let GraphResult::Complete {
            snapshot, records, ..
        } = pending.await.unwrap()
        else {
            panic!("complete graph")
        };
        assert_eq!(snapshot.as_str(), "18");
        assert_eq!(
            records["A"].fields["column"],
            FieldValue::String("ready".into())
        );

        let turn = store.session().await;
        let mut revoked = std::pin::pin!(
            registry
                .query_client_graph(caller("owner"), query(&pin, "work", "E"))
        );
        assert!(
            poll_fn(|cx| Poll::Ready(revoked.as_mut().poll(cx).is_pending()))
                .await
        );
        let mut disabled = policy();
        disabled.grants.clear();
        registry.set_client_service_policy(disabled);
        drop(turn);
        assert_eq!(revoked.await, Err(Error::Refused(Refusal::GrantRequired)));
    }

    #[tokio::test]
    async fn client_graph_provider_reports_bounds_and_missing_dependencies_without_partial_edges()
     {
        let (_root, registry, _, pin) = registry().await;
        let mut items = fixture();
        items.insert(
            "A".into(),
            issue(
                "A",
                "task",
                "ready",
                json!([
                    { "kind": "parent", "id": "E" },
                    { "kind": "blocks", "id": "missing" },
                ]),
            ),
        );
        seed(&registry, "work", 1, &items).await;
        assert_eq!(
            registry
                .query_client_graph(caller("owner"), query(&pin, "work", "E"))
                .await
                .unwrap(),
            GraphResult::Incomplete {
                project: "work".into(),
                snapshot: Revision::new("1"),
                reason: Incomplete::LinkClosure
            },
        );
        for index in 0..110 {
            let id = format!("child-{index}");
            items.insert(
                id.clone(),
                issue(
                    &id,
                    "task",
                    "ready",
                    json!([{ "kind": "parent", "id": "Z" }]),
                ),
            );
        }
        seed(&registry, "work", 2, &items).await;
        assert_eq!(
            registry
                .query_client_graph(caller("owner"), query(&pin, "work", "Z"))
                .await
                .unwrap(),
            GraphResult::Incomplete {
                project: "work".into(),
                snapshot: Revision::new("2"),
                reason: Incomplete::Bounds
            },
        );
    }
}
