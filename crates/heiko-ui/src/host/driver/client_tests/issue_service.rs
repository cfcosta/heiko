use std::collections::BTreeSet;

use heiko_luau_plugins_host::{
    built_in,
    registry::{
        Registry as PluginRegistry,
        client_authority::{Grant, Operation, Policy},
    },
    runtime::{self, Loaded},
    store::Stores,
};
use heiko_ui_client::{graph::GraphResult, read::FieldValue};
use heiko_ui_plugin::points::IssueBook;

use super::*;

const PROVIDER: &str = "heiko-issues";
const EDIT: &str = "heiko-issues.issue_edit";
const ISSUES: &str = "heiko-issues.issues";
const LAYOUT: &str = "edit-layout";
const TITLE: &str = "\u{a0}New title\u{a0}";

fn policy() -> Policy {
    Policy {
        host: "desk".into(),
        projects: BTreeMap::from([(
            "owner".into(),
            BTreeSet::from(["work".into()]),
        )]),
        approved_clients: BTreeSet::from([(
            "owner".into(),
            PackageId::new(LAYOUT),
        )]),
        selected_providers: [EDIT, ISSUES]
            .map(|service| (service.to_owned(), PackageId::new(PROVIDER)))
            .into(),
        grants: [
            (EDIT, Operation::Query("read".into())),
            (EDIT, Operation::Command("edit".into())),
            (ISSUES, Operation::Query("graph".into())),
        ]
        .into_iter()
        .map(|(service, operation)| Grant {
            principal: "owner".into(),
            caller: PackageId::new(LAYOUT),
            project: "work".into(),
            provider: PackageId::new(PROVIDER),
            service: service.into(),
            operation,
        })
        .collect(),
    }
}

fn load_registry(path: &std::path::Path, plugin: Loaded) -> PluginRegistry {
    let registry = PluginRegistry::at(
        path.join("plugins"),
        path.join("allowed.json"),
        || {},
    )
    .with_built_in(vec![plugin]);
    registry.lists_projects(&["work", "home"].map(|id| {
        heiko_ui_plugin::ProjectCtx {
            id: id.into(),
            name: id.into(),
            repos: Vec::new(),
        }
    }));
    registry.set_client_service_policy(policy());
    registry
}

fn pins(plugin: &Loaded) -> (PublicPin, PublicPin) {
    let exports: Vec<_> = plugin
        .services
        .iter()
        .map(|(name, service)| PublishedService {
            provider: PackageId::new(PROVIDER),
            name: format!("{PROVIDER}.{name}"),
            schema: service.schema.clone(),
        })
        .collect();
    let layout = runtime::Files::from_paths(
        &[
            (
                "heiko.toml".into(),
                br#"
name = "edit-layout"
description = "An Issues editor"
version = "1.0.0"

[client]
api = 1

[client.imports.tracker]
service = "heiko-issues.issue_edit"
version = 1
queries = ["read"]
commands = ["edit"]

[client.imports.graph]
service = "heiko-issues.issues"
version = 1
queries = ["graph"]
"#
                .to_vec(),
            ),
            ("src/client.luau".into(), b"return {}".to_vec()),
        ],
        runtime::PLUGIN,
    )
    .unwrap();
    assert!(!layout.client.as_ref().unwrap().has_host);
    let local = resolve(
        &PackageId::new(PROVIDER),
        &exports,
        &[],
        &BTreeMap::new(),
        [],
        &BTreeMap::new(),
    )
    .unwrap();
    let consumer = resolve(
        &PackageId::new(LAYOUT),
        &[],
        &exports,
        &policy().selected_providers,
        layout.manifest.client.unwrap().imports,
        &BTreeMap::new(),
    )
    .unwrap();
    let Resolution::Available(bundled) = &local["issue_edit"] else {
        panic!("bundled provider must resolve its service");
    };
    let Resolution::Available(edit) = &consumer["tracker"] else {
        panic!("layout-only consumer must resolve the versioned edit");
    };
    let Resolution::Available(graph) = &consumer["graph"] else {
        panic!("layout-only consumer must resolve graph");
    };
    assert_eq!(bundled.public, edit.public);
    assert_eq!(
        edit.commands["edit"].offline,
        heiko_ui_client::contract::OfflinePolicy::Queue
    );
    (edit.public.clone(), graph.public.clone())
}

fn origin() -> Origin {
    Origin {
        host: "desk".into(),
        principal: "owner".into(),
        package: PackageId::new(LAYOUT),
    }
}

fn record_key(
    origin: &Origin,
    pin: &PublicPin,
    project: &str,
    id: &str,
) -> QueryKey {
    QueryKey {
        scope: QueryScope {
            host: origin.host.clone(),
            principal: origin.principal.clone(),
            provider: pin.provider.clone(),
            service: pin.name.clone(),
            project: project.into(),
            version: pin.version,
            query: "read".into(),
            arguments: BTreeMap::from([(
                "id".into(),
                FieldValue::String(id.into()),
            )]),
        },
        cursor: None,
    }
}

async fn read_record(
    local: &LocalClient,
    origin: &Origin,
    pin: &PublicPin,
) -> Page {
    let mount = Registry::<()>::default()
        .mount(Owner {
            window: 1,
            surface: "desktop".into(),
            package: origin.package.clone(),
            contribution: ContributionId::new("edit"),
            project: Some("work".into()),
        })
        .unwrap();
    let key = record_key(origin, pin, "work", "A");
    let mut reads = Subscriptions::default();
    let changes = reads.select(mount, [key.clone()]);
    let [ReadRequest::Fetch(ticket)] = changes.requests.as_slice() else {
        panic!("one read must be dispatched");
    };
    local
        .read(ticket.clone(), pin.clone())
        .await
        .deliver(&mut reads);
    let snapshot = reads.snapshot(mount);
    let ReadState::Ready(page) = &*snapshot[&key] else {
        panic!("edit record read failed: {:?}", snapshot[&key]);
    };
    page.clone()
}

async fn seed(registry: &PluginRegistry) -> serde_json::Value {
    let original = json!({
        "id": "A", "type": "task", "title": "Before", "description": "Old body",
        "column": "ready", "priority": 2, "created": 10, "updated": 11,
        "labels": ["untouched"], "links": [{"kind": "parent", "id": "E"}],
    });
    for project in ["work", "home"] {
        let stores = registry.stores();
        let store = stores.of(PROVIDER, project).await.unwrap();
        let mut session = store.session().await;
        session.put("rev", json!(7));
        session.put("issue/A", original.clone());
        session.put("issue/E", json!({
            "id": "E", "type": "epic", "title": "Epic", "description": "",
            "column": "ready", "priority": 2, "created": 10, "updated": 11, "links": [],
        }));
        session.commit().await.unwrap();
    }
    original
}

async fn graph_title(
    port: &Port,
    origin: &Origin,
    pin: &PublicPin,
) -> (Revision, FieldValue) {
    let result = port
        .read_graph(
            origin.clone(),
            Read {
                project: "work".into(),
                pin: pin.clone(),
                method: "graph".into(),
                arguments: BTreeMap::from([(
                    "epic".into(),
                    FieldValue::String("E".into()),
                )]),
                cursor: None,
            },
        )
        .await
        .unwrap();
    let GraphResult::Complete {
        snapshot, records, ..
    } = result
    else {
        panic!("contained graph must close");
    };
    (snapshot, records["A"].fields["title"].clone())
}

fn edit(pin: &PublicPin, page: &Page) -> Frozen {
    Frozen::submit(
        OperationId::new(),
        &Proposal {
            scope: page.key().scope.clone(),
            pin: pin.clone(),
            command: "edit".into(),
            record: page.rows()[0].reference.clone(),
            arguments: BTreeMap::from([
                ("title".into(), json!(TITLE)),
                ("description".into(), json!("Updated body")),
            ]),
        },
        &SubmittedFields::default(),
    )
    .unwrap()
}

async fn deliver(local: &LocalClient, frozen: &Frozen) -> Outcome {
    local
        .submit(frozen.clone())
        .answer
        .await
        .unwrap()
        .result
        .unwrap()
}

async fn check_receipt(local: &LocalClient, frozen: &Frozen, outcome: Outcome) {
    let answer = local.status("work".into(), frozen.request().id).await;
    assert_eq!(
        answer.result,
        Ok(Status::Terminal {
            version: 1,
            outcome
        })
    );
}

#[test]
fn client_issue_service_edits_real_record_and_refreshes_book_detail_and_graph_once()
 {
    let root = tempfile::tempdir().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let plugin = runtime
        .block_on(runtime::load(PROVIDER, built_in::files(PROVIDER).unwrap()))
        .unwrap();
    let (pin, graph_pin) = pins(&plugin);
    let registry = load_registry(root.path(), plugin);
    let port = registry.client_service_port();
    let (_host_root, host) = with_port(port.clone());
    let origin = origin();
    let local = client(&host, &origin);
    host.runtime.block_on(async {
        registry.load_built_in().await;
        let original = seed(&registry).await;
        let before = registry.project_data("work").await;
        let old_graph = graph_title(&port, &origin, &graph_pin).await;
        let page = read_record(&local, &origin, &pin).await;
        assert_eq!(
            page.rows()[0].fields["title"],
            FieldValue::String("Before".into())
        );
        assert_eq!(old_graph.1, FieldValue::String("Before".into()));
        assert_eq!(before.0[PROVIDER]["rev"], json!(7));
        let frozen = edit(&pin, &page);
        let mut forbidden = frozen.request().clone();
        forbidden.arguments.insert("column".into(), json!("done"));
        assert!(
            Frozen::decode(&serde_json::to_vec(&forbidden).unwrap()).is_err()
        );
        let mut invalid = frozen.request().clone();
        invalid.id = OperationId::new();
        invalid
            .arguments
            .insert("title".into(), json!("\u{a0} \u{2002}"));
        let invalid =
            Frozen::decode(&serde_json::to_vec(&invalid).unwrap()).unwrap();
        assert_eq!(deliver(&local, &invalid).await, Outcome::Invalid);
        check_receipt(&local, &invalid, Outcome::Invalid).await;
        let mut foreign = frozen.request().clone();
        foreign.id = OperationId::new();
        foreign.project = "home".to_owned();
        let foreign =
            Frozen::decode(&serde_json::to_vec(&foreign).unwrap()).unwrap();
        assert_eq!(deliver(&local, &foreign).await, Outcome::Denied);
        let outcome = deliver(&local, &frozen).await;
        let Outcome::Applied { resource } = &outcome else {
            panic!("real transaction failed: {outcome:?}");
        };
        assert_eq!(resource.project, "work");
        assert_eq!(resource.service, EDIT);
        assert_eq!(resource.record.id, RecordId::new("A"));
        assert_ne!(resource.record.revision, page.rows()[0].reference.revision);
        let after = registry.project_data("work").await;
        assert_eq!(after.0[PROVIDER]["rev"], json!(8));
        let book: IssueBook =
            serde_json::from_value(after.0[PROVIDER]["issues"].clone())
                .unwrap();
        let detail = book.issue("A").unwrap();
        assert_eq!(
            (&*detail.title, &*detail.description),
            (TITLE, "Updated body")
        );
        let fresh = read_record(&local, &origin, &pin).await;
        assert_eq!(fresh.rows()[0].reference, resource.record);
        assert_eq!(
            fresh.rows()[0].fields["description"],
            FieldValue::String("Updated body".into())
        );
        let new_graph = graph_title(&port, &origin, &graph_pin).await;
        assert_ne!(old_graph.0, new_graph.0);
        assert_eq!(new_graph.1, FieldValue::String(TITLE.into()));
        check_receipt(&local, &frozen, outcome.clone()).await;
        assert_eq!(deliver(&local, &frozen).await, outcome);
        check_receipt(&local, &frozen, outcome).await;
        let stores = registry.stores();
        let work = stores.of(PROVIDER, "work").await.unwrap();
        let home = stores.of(PROVIDER, "home").await.unwrap();
        let stored = work.session().await;
        let home = home.session().await;
        assert_eq!(home.get("issue/A").await.unwrap(), Some(original.clone()));
        assert_eq!(home.get("rev").await.unwrap(), Some(json!(7)));
        assert_eq!(stored.get("rev").await.unwrap(), Some(json!(8)));
        let mut updated = stored.get("issue/A").await.unwrap().unwrap();
        for name in ["title", "description", "updated"] {
            assert_ne!(updated[name], original[name]);
            updated[name] = original[name].clone();
        }
        assert_eq!(updated, original);
        assert!(
            work.client_receipt(&origin, frozen.request().id)
                .await
                .unwrap()
                .is_some()
        );
    });
}

#[test]
fn client_issue_service_refuses_disabled_revoked_and_replaced_before_delivery()
{
    let root = tempfile::tempdir().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let plugin = runtime
        .block_on(runtime::load(PROVIDER, built_in::files(PROVIDER).unwrap()))
        .unwrap();
    let (pin, _) = pins(&plugin);
    let registry = load_registry(root.path(), plugin.clone());
    let stores = Arc::new(Stores::at(root.path().join("stores")));
    let registry = registry.with_stores(stores.clone());
    let (_host_root, host) = with_port(registry.client_service_port());
    let origin = origin();
    let local = client(&host, &origin);
    let mut files = plugin.files;
    let contract = files.contract.as_mut().unwrap();
    *contract = contract.replace(
        "issue_edit = {\n\t\tversion = 1,",
        "issue_edit = {\n\t\tversion = 2,",
    );
    let v2 = runtime.block_on(runtime::load(PROVIDER, files)).unwrap();
    assert_eq!(v2.services["issue_edit"].schema.version.get(), 2);
    let replacement =
        load_registry(root.path(), v2).with_stores(stores.clone());
    let (_new_host_root, new_host) = super::super::tests::test_host_on(
        tokio::runtime::Runtime::new().unwrap(),
    );
    let new_host = Arc::new(
        Arc::into_inner(new_host)
            .expect("unique test host")
            .with_service(replacement.client_service_port()),
    );
    let new = client(&new_host, &origin);
    host.runtime.block_on(async {
        registry.load_built_in().await;
        let original = seed(&registry).await;
        let page = read_record(&local, &origin, &pin).await;
        let disabled = edit(&pin, &page);
        registry.set_enabled(PROVIDER, false).await.unwrap();
        assert_eq!(deliver(&local, &disabled).await, Outcome::Denied);
        check_receipt(&local, &disabled, Outcome::Denied).await;
        registry.set_enabled(PROVIDER, true).await.unwrap();
        assert_eq!(deliver(&local, &disabled).await, Outcome::Denied);

        let revoked = edit(&pin, &page);
        let mut without_project = policy();
        without_project.projects.clear();
        registry.set_client_service_policy(without_project);
        assert_eq!(deliver(&local, &revoked).await, Outcome::Denied);
        registry.set_client_service_policy(policy());
        check_receipt(&local, &revoked, Outcome::Denied).await;
        assert_eq!(deliver(&local, &revoked).await, Outcome::Denied);

        let incompatible = edit(&pin, &page);
        replacement.load_built_in().await;
        assert_eq!(deliver(&new, &incompatible).await, Outcome::Unsupported);
        check_receipt(&new, &incompatible, Outcome::Unsupported).await;
        assert_eq!(deliver(&local, &incompatible).await, Outcome::Unsupported);
        let work = stores.of(PROVIDER, "work").await.unwrap();
        let stored = work.session().await;
        assert_eq!(stored.get("issue/A").await.unwrap(), Some(original));
        assert_eq!(stored.get("rev").await.unwrap(), Some(json!(7)));
    });
}

#[test]
fn client_issue_service_installed_editor_uses_the_native_host_and_store() {
    let root = tempfile::tempdir().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let plugin = runtime
        .block_on(runtime::load(PROVIDER, built_in::files(PROVIDER).unwrap()))
        .unwrap();
    let registry = load_registry(root.path(), plugin)
        .with_stores(Arc::new(Stores::at(root.path().join("stores"))));
    let (_host_root, host) = with_port(registry.client_service_port());
    let (tx, _rx) = mpsc::unbounded_channel();
    let events = HostEventsTx {
        tx,
        host: Arc::downgrade(&host),
    };
    host.runtime.block_on(async {
        registry.load_built_in().await;
        let original = seed(&registry).await;
        let (origin, pin) = events.bundled_issue_edit().unwrap();
        assert_eq!(origin.host, host.effect_host.to_string());
        let query = Read {
            project: "work".into(),
            pin: pin.clone(),
            method: "read".into(),
            arguments: [("id".into(), FieldValue::String("A".into()))].into(),
            cursor: None,
        };
        let watcher =
            host.watch_installed_client_read(&origin, &query).unwrap();
        let ReadState::Ready(before) = host
            .read_installed_client(origin.clone(), query.clone())
            .await
        else {
            panic!("native installed issue read was refused")
        };
        assert_eq!(
            before.rows()[0].fields["title"],
            FieldValue::String("Before".into())
        );
        let frozen = edit(&pin, &before);
        let foreign = Origin {
            host: "other-host".into(),
            ..origin.clone()
        };
        assert_eq!(
            host.read_installed_client(foreign.clone(), query.clone())
                .await,
            ReadState::Denied
        );
        assert_eq!(
            deliver(&events.installed_client(foreign), &frozen).await,
            Outcome::Denied
        );
        let native = events.installed_client(origin.clone());
        let outcome = deliver(&native, &frozen).await;
        let Outcome::Applied { resource } = &outcome else {
            panic!("native installed issue command failed: {outcome:?}")
        };
        assert!(watcher.has_changed().unwrap());
        let ReadState::Ready(after) =
            host.read_installed_client(origin, query).await
        else {
            panic!("native installed issue refresh was refused")
        };
        assert_eq!(after.rows()[0].reference, resource.record);
        assert_eq!(
            after.rows()[0].fields["title"],
            FieldValue::String(TITLE.into())
        );
        check_receipt(&native, &frozen, outcome.clone()).await;
        assert_eq!(deliver(&native, &frozen).await, outcome);
        let store = registry.stores().of(PROVIDER, "home").await.unwrap();
        let session = store.session().await;
        assert_eq!(session.get("issue/A").await.unwrap(), Some(original));
        assert_eq!(
            registry.project_data("work").await.0[PROVIDER]["rev"],
            json!(8)
        );
    });
}
