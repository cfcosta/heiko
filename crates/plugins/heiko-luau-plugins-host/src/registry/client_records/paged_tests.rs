use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use heiko_ui_client::{
    PackageId,
    imports::ServiceImport,
    remote::{ClientCursor, ClientQuery, ClientReadReply, ClientReadStatus},
    resolve::{PublicPin, PublishedService, Resolution, Resolutions, resolve},
};
use heiko_ui_plugin::client_services::{Error as PortError, Port, Read};
use serde_json::json;

use super::*;
use crate::{
    agent::Active,
    registry::client_authority::{Grant, Policy, tests::caller},
    runtime::{Files, Loaded, PLUGIN, load},
};

const LIMIT: usize = 4;
const CONTRACT: &str = r#"
return { tasks = {
    version = 1, scope = "project", row = { rank = "string", kept = "boolean" },
    queries = {
        page = { returns = { paged = { sort_by = "rank", filter_by = "kept" } }, limit = 4 },
        other = { returns = { paged = { sort_by = "rank" } }, limit = 4 },
        complete = { returns = "rows", limit = 4 },
    },
}}
"#;
const HOST: &str = r#"
local h = require("heiko")
return h.plugin({ uses = { store = true }, services = { tasks = {
    records = { prefix = "task/" },
    queries = { page = h.records.page, other = h.records.page, complete = h.records.list },
}}})
"#;

async fn provider(name: &str) -> Loaded {
    let manifest = format!(
        "name = \"{name}\"\nversion = \"1.0.0\"\ndescription = \"Tasks\"\ncontract = \"src/contract.luau\"\n"
    );
    let files = Files::from_paths(
        &[
            ("heiko.toml".into(), manifest.into_bytes()),
            ("src/plugin.luau".into(), HOST.as_bytes().to_vec()),
            ("src/contract.luau".into(), CONTRACT.as_bytes().to_vec()),
        ],
        PLUGIN,
    )
    .unwrap();
    load(name, files).await.unwrap()
}

fn policy(provider: &str) -> Policy {
    let grants: BTreeSet<_> = ["owner", "guest"]
        .into_iter()
        .flat_map(|principal| {
            ["work", "home"].map(|project| (principal, project))
        })
        .flat_map(|(principal, project)| {
            ["page", "other", "complete"].map(|query| Grant {
                principal: principal.into(),
                caller: PackageId::new("layout"),
                project: project.into(),
                provider: PackageId::new(provider),
                service: "checklist.tasks".into(),
                operation: Operation::Query(query.into()),
            })
        })
        .collect();
    Policy {
        host: "desk".into(),
        projects: ["owner", "guest"]
            .map(|person| {
                (person.into(), ["work", "home"].map(str::to_owned).into())
            })
            .into(),
        approved_clients: ["owner", "guest"]
            .map(|person| (person.into(), PackageId::new("layout")))
            .into(),
        selected_providers: [(
            "checklist.tasks".into(),
            PackageId::new(provider),
        )]
        .into(),
        grants,
    }
}

fn pin(loaded: &Loaded) -> PublicPin {
    let provider = PublishedService {
        provider: PackageId::new(loaded.declaration.name.clone()),
        name: "checklist.tasks".into(),
        schema: loaded.services["tasks"].schema.clone(),
    };
    let import = ServiceImport {
        service: provider.name.clone(),
        version: provider.schema.version,
        queries: provider.schema.queries.keys().cloned().collect(),
        commands: BTreeSet::new(),
        optional: false,
    };
    let result = resolve(
        &PackageId::new("layout"),
        &[],
        &[provider],
        &BTreeMap::new(),
        [("tasks".to_owned(), import)],
        &Resolutions::new(),
    )
    .unwrap();
    let Resolution::Available(pin) = &result["tasks"] else {
        panic!("expected the installed provider");
    };
    pin.public.clone()
}

async fn setup(path: &Path) -> (Registry, Port, PublicPin, PublicPin) {
    let registry =
        Registry::at(path.join("plugins"), path.join("allowed.json"), || {});
    let first = provider("first").await;
    let second = provider("second").await;
    let first_pin = pin(&first);
    let second_pin = pin(&second);
    registry.lists_projects(&["work", "home"].map(|id| {
        heiko_ui_plugin::ProjectCtx {
            id: id.into(),
            name: id.to_owned(),
            repos: Vec::new(),
        }
    }));
    registry.0.state.write().unwrap().active = [first, second]
        .map(|loaded| Active {
            settings: loaded.declaration.default_settings(),
            loaded,
        })
        .into();
    registry.set_client_service_policy(policy("first"));
    let port = registry.client_service_port();
    (registry, port, first_pin, second_pin)
}

fn read(pin: &PublicPin, project: &str, method: &str, keep: bool) -> Read {
    Read {
        project: project.to_owned(),
        pin: pin.clone(),
        method: method.to_owned(),
        arguments: if method == "page" {
            [("kept".into(), FieldValue::Boolean(keep))].into()
        } else {
            BTreeMap::new()
        },
        cursor: None,
    }
}

async fn seed(
    registry: &Registry,
    provider: &str,
    project: &str,
    count: usize,
) -> Vec<(String, String, bool)> {
    let store = registry.stores().of(provider, project).await.unwrap();
    let mut session = store.session().await;
    let mut expected = Vec::new();
    for index in (0..count).rev() {
        let id = format!("row-{index:04}");
        let rank = match index % 19 {
            1 => "",
            5 => "é",
            14 => "A",
            _ => "same",
        };
        let kept = count <= LIMIT || index % 7 != 0;
        session.put(
            &format!("task/{id}"),
            json!({"id":id, "revision":"r1", "rank":rank, "kept":kept}),
        );
        expected.push((rank.into(), id, kept));
    }
    session.put("task-private/other", json!({"private": true}));
    session.commit().await.unwrap();
    expected.sort();
    expected
}

async fn round_trip(origin: &Caller, port: &Port, read: Read) -> Page {
    let query = ClientQuery {
        project: read.project,
        limit: u32::from(read.pin.queries[&read.method].limit),
        cursor: read.cursor.map(|cursor| ClientCursor {
            schema: read.pin.fingerprint.clone(),
            cursor,
        }),
        pin: read.pin,
        method: read.method,
        arguments: read.arguments,
    };
    let query: ClientQuery =
        serde_json::from_slice(&serde_json::to_vec(&query).unwrap()).unwrap();
    let key = query.key(&origin.host, &origin.principal).unwrap();
    let page = port
        .read(
            origin.clone(),
            Read {
                project: query.project.clone(),
                pin: query.pin.clone(),
                method: query.method.clone(),
                arguments: query.arguments.clone(),
                cursor: key.cursor.clone(),
            },
        )
        .await
        .unwrap();
    let reply = ClientReadReply {
        answer: ClientReadStatus::Ready {
            page: page.into_raw(),
        },
    };
    let reply: ClientReadReply =
        serde_json::from_slice(&serde_json::to_vec(&reply).unwrap()).unwrap();
    let ClientReadStatus::Ready { page } = reply.answer else {
        panic!("expected ready page");
    };
    Page::validate(key, page, &query.pin.queries[&query.method], &query.pin.row)
        .unwrap()
}

#[tokio::test]
async fn client_paged_query_walks_generated_ties_and_preserves_complete_list_overflow()
 {
    let root = tempfile::tempdir().unwrap();
    let (registry, port, pin, _) = setup(root.path()).await;
    let origin = caller("owner");
    for size in [0, LIMIT, LIMIT + 1, 13, 121, 257] {
        let expected = seed(&registry, "first", "work", size).await;
        for (query, filtered) in [("other", false), ("page", true)] {
            let mut request = read(&pin, "work", query, true);
            let mut accumulated =
                round_trip(&origin, &port, request.clone()).await;
            assert!(accumulated.rows().len() <= LIMIT);
            let mut pages = 1;
            while let Some(cursor) = accumulated.next() {
                request.cursor = Some(cursor.clone());
                let page = round_trip(&origin, &port, request.clone()).await;
                assert!(page.rows().len() <= LIMIT);
                pages += 1;
                assert!(pages <= 1 + size / LIMIT);
                accumulated.append(page).unwrap();
            }
            let expected_ids: Vec<_> = expected
                .iter()
                .filter(|(_, _, keep)| !filtered || *keep)
                .map(|(_, id, _)| id.as_str())
                .collect();
            assert_eq!(
                accumulated
                    .rows()
                    .iter()
                    .map(|row| row.reference.id.as_str())
                    .collect::<Vec<_>>(),
                expected_ids
            );
            assert_eq!(pages, expected_ids.len().div_ceil(LIMIT).max(1));
        }
        let complete = port
            .read(origin.clone(), read(&pin, "work", "complete", false))
            .await;
        if size > LIMIT {
            assert_eq!(complete, Err(PortError::Overflow { limit: LIMIT }));
        } else {
            assert_eq!(complete.unwrap().rows().len(), size);
        }
    }
}

#[tokio::test]
async fn client_paged_query_requires_refresh_for_mutation_and_refuses_scope_replay()
 {
    let root = tempfile::tempdir().unwrap();
    let (registry, port, pin, alternative) = setup(root.path()).await;
    let owner = caller("owner");
    seed(&registry, "first", "work", 15).await;
    seed(&registry, "first", "home", 15).await;
    seed(&registry, "second", "work", 15).await;
    let request = read(&pin, "work", "page", true);
    let first = round_trip(&owner, &port, request.clone()).await;
    let cursor = first.next().unwrap().clone();
    let store = registry.stores().of("first", "work").await.unwrap();
    let mut private_write = store.session().await;
    private_write.put("task-private/other", json!({"private": false}));
    private_write.commit().await.unwrap();
    let mut continuation = request.clone();
    continuation.cursor = Some(cursor.clone());
    assert_eq!(
        round_trip(&owner, &port, continuation).await.snapshot(),
        first.snapshot()
    );
    let mut tampered = request.clone();
    let mut invalid_token = cursor.clone();
    let replacement = if invalid_token.token.starts_with('A') {
        "B"
    } else {
        "A"
    };
    invalid_token.token.replace_range(..1, replacement);
    tampered.cursor = Some(invalid_token);
    assert_eq!(
        port.read(owner.clone(), tampered).await,
        Err(PortError::RefreshRequired)
    );
    let assert_replay = |origin: Caller, mut call: Read| {
        let mut token = cursor.clone();
        token.scope.principal.clone_from(&origin.principal);
        token.scope.project.clone_from(&call.project);
        token.scope.provider.clone_from(&call.pin.provider);
        token.scope.query.clone_from(&call.method);
        token.scope.arguments.clone_from(&call.arguments);
        call.cursor = Some(token);
        let port = port.clone();
        async move {
            assert_eq!(
                port.read(origin, call).await,
                Err(PortError::RefreshRequired)
            );
        }
    };
    assert_replay(caller("guest"), request.clone()).await;
    assert_replay(owner.clone(), read(&pin, "home", "page", true)).await;
    assert_replay(owner.clone(), read(&pin, "work", "other", true)).await;
    assert_replay(owner.clone(), read(&pin, "work", "page", false)).await;
    registry.set_client_service_policy(policy("second"));
    assert_replay(owner.clone(), read(&alternative, "work", "page", true))
        .await;
    let mut revoked = policy("first");
    revoked
        .grants
        .retain(|grant| grant.principal != owner.principal);
    registry.set_client_service_policy(revoked);
    let mut stale = request.clone();
    stale.cursor = Some(cursor);
    assert_eq!(
        port.read(owner.clone(), stale).await,
        Err(PortError::Denied)
    );
    registry.set_client_service_policy(policy("first"));

    for change in ["insert", "delete", "reorder"] {
        let first = round_trip(&owner, &port, request.clone()).await;
        let mut stale = request.clone();
        stale.cursor = first.next().cloned();
        let mut session = store.session().await;
        match change {
            "delete" => session.delete("task/row-0002"),
            "insert" => session.put("task/new", json!({"id": "new", "revision": "r1", "rank": "", "kept": true})),
            "reorder" => session.put("task/row-0003", json!({"id": "row-0003", "revision": "r2", "rank": "z", "kept": true})),
            _ => unreachable!(),
        }
        session.commit().await.unwrap();
        assert_eq!(
            port.read(owner.clone(), stale).await,
            Err(PortError::RefreshRequired)
        );
        let fresh = round_trip(&owner, &port, request.clone()).await;
        assert_ne!(fresh.snapshot(), first.snapshot());
    }
}
