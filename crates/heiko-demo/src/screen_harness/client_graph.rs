//! Fixtures for the packaged Issues Graph through the real app runner.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::OnceLock,
};

use heiko_crdt::dot::ReplicaId;
use heiko_remote::outbox::ClientScope;
use heiko_ui_client::{
    PackageId,
    RecordId,
    Revision,
    contract::{GraphLinkKind, ServiceContract},
    graph::{
        GraphRecord,
        GraphResult,
        Incomplete,
        Link,
        shared::{Access, Published},
    },
    imports::ServiceImport,
    read::FieldValue,
    resolve::{PublishedService, Resolution, resolve},
};
use heiko_ui_plugin::{PluginValue, ProjectId};
use heiko_ui_rune::RuneShellState;
use heiko_ui_state::{catalog::Project, route::Route, update::HostUpdate};
use serde_json::json;

const PROJECT: &str = "graph-work";
const FOREIGN: &str = "graph-archive";

pub(super) fn packaged() -> Result<heiko_ui_client::bundle::Verified, String> {
    use heiko_luau_plugins_host::{
        client_bundle::{pack_from_directory, standalone_contracts},
        runtime::{Files, PLUGIN},
    };
    use heiko_ui_client::bundle::Verified;
    use heiko_ui_rune::shell::packaged_root;

    static ARCHIVE: OnceLock<Result<Verified, String>> = OnceLock::new();
    ARCHIVE
        .get_or_init(|| {
            if std::env::var_os(packaged_root::BUNDLE_ENV).is_some() {
                return packaged_root::read();
            }
            let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../client/default");
            let files = Files::read(&folder, PLUGIN)?;
            let contracts = standalone_contracts(&files)?;
            let bundle = pack_from_directory(&folder, &files, &contracts, &[])?;
            Verified::verify(&bundle.bytes, &bundle.digest)
        })
        .clone()
}

pub(super) enum Scenario {
    Ready,
    BookOnly,
    OtherProject,
    Interrupted,
    Loading,
    Empty,
}

impl Scenario {
    pub(super) fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "client-graph-ready" => Self::Ready,
            "client-graph-book-only" => Self::BookOnly,
            "client-graph-other-project" => Self::OtherProject,
            "client-graph-interrupted" => Self::Interrupted,
            "client-graph-loading" => Self::Loading,
            "client-graph-empty" => Self::Empty,
            _ => return None,
        })
    }

    fn project(&self) -> &str {
        if matches!(self, Self::OtherProject) {
            FOREIGN
        } else {
            PROJECT
        }
    }

    pub(super) fn open(self, state: &mut RuneShellState, phone: bool) {
        let peer = ClientScope {
            host: ReplicaId::from_bytes([55; 16]),
            pairing: "graph-test".into(),
        };
        let access = graph_access(&peer, self.project());
        let shared = self.publication(&access);
        state.update_workspace(|ws| {
            let mut catalog = ws.synced.catalog.clone();
            catalog.projects.retain(|project| ![PROJECT, FOREIGN].contains(&project.id.as_str()));
            let mut work = Project::new(PROJECT, "Graph work", []);
            // The legacy IssueBook omits the parent links needed by the graph.
            work.plugins.insert(
                heiko_luau_plugins::NAME.to_owned(),
                PluginValue::typed(heiko_luau_plugins::ProjectValues(BTreeMap::from([(
                    "heiko-issues".into(),
                    json!({ "issues": {
                        "columns": [{ "id": "ready", "title": "Ready" }],
                        "issues": [
                            { "id": "E", "title": "Legacy epic", "column": "ready" },
                            { "id": "A", "title": "Legacy A", "column": "ready" },
                            { "id": "B", "title": "Legacy B", "column": "ready" }
                        ]
                    } }),
                )]))),
            );
            catalog.projects.extend([work, Project::new(FOREIGN, "Graph archive", [])]);
            catalog.set_shared_client_graphs(&access.host, shared);
            ws.bind_client_graph_access(None);
            ws.bind_client_graph_peer(phone.then_some(peer));
            let _ = ws.apply(&HostUpdate::catalog(catalog), 1);
            let _ = ws.select_project(&ProjectId::from(PROJECT));
            if phone && !matches!(self, Self::BookOnly) {
                ws.bind_client_graph_access(Some(access));
            }
            ((), Vec::new())
        });
        state.navigate_workspace(Route::Plugin {
            plugin: "heiko-luau-plugins".into(),
            page: "luau-plugins".into(),
            params: BTreeMap::from([
                ("entry".into(), "heiko-issues".into()),
                ("page".into(), "board".into()),
                ("project".into(), PROJECT.into()),
            ]),
        });
        state.take_workspace_events();
    }

    fn publication(&self, access: &Access) -> Option<Published> {
        if matches!(self, Self::BookOnly | Self::Loading) {
            return None;
        }
        let snapshot = Revision::new("graph-demo-1");
        let project = access.project.clone();
        let epic = RecordId::new("E");
        let node = |kind: &str, title: &str, column: &str, links| GraphRecord {
            fields: BTreeMap::from([
                ("type".to_owned(), FieldValue::String(kind.into())),
                ("title".to_owned(), FieldValue::String(title.into())),
                ("column".to_owned(), FieldValue::String(column.into())),
            ]),
            links,
        };
        let link = |kind, id: &str| Link {
            kind,
            id: RecordId::new(id),
        };
        let graph = match self {
            Self::Interrupted => GraphResult::Incomplete {
                project,
                snapshot,
                reason: Incomplete::LinkClosure,
            },
            Self::Empty => GraphResult::Complete {
                project,
                snapshot,
                epic: None,
                picker: vec![],
                records: BTreeMap::new(),
            },
            _ => GraphResult::Complete {
                project,
                snapshot,
                epic: Some(epic.clone()),
                picker: vec![epic, RecordId::new("Z")],
                records: BTreeMap::from([
                    ("E".into(), node("epic", "Epic E", "ready", vec![])),
                    (
                        "A".into(),
                        node(
                            "task",
                            "First issue",
                            "done",
                            vec![link(GraphLinkKind::Parent, "E")],
                        ),
                    ),
                    (
                        "B".into(),
                        node(
                            "task",
                            "Second issue",
                            "ready",
                            vec![
                                link(GraphLinkKind::Parent, "E"),
                                link(GraphLinkKind::Blocks, "A"),
                            ],
                        ),
                    ),
                ]),
            },
        };
        Some(
            Published::share(
                access.clone(),
                1.try_into().unwrap(),
                None,
                graph,
            )
            .expect("fixture declares a bounded public graph"),
        )
    }
}

fn graph_access(peer: &ClientScope, project: &str) -> Access {
    let service = "heiko-issues.issues";
    let contract = ServiceContract::parse_json(r#"{
        "issues": { "version": 1, "scope": "project", "row": {
            "type": "string", "title": "string", "column": "string"
        }, "queries": { "graph": {
            "limit": 100, "returns": { "graph": { "links": {
                "limit": 32, "kinds": ["blocks", "parent", "found_while", "related"]
            } } }
        } } }
    }"#).unwrap();
    let providers = [PublishedService {
        provider: PackageId::new("heiko-issues"),
        name: service.into(),
        schema: contract.0["issues"].clone(),
    }];
    let import = ServiceImport {
        service: service.into(),
        version: providers[0].schema.version,
        queries: BTreeSet::from(["graph".into()]),
        commands: BTreeSet::new(),
        optional: false,
    };
    let resolved = resolve(
        &PackageId::new("heiko-default-root"),
        &[],
        &providers,
        &BTreeMap::new(),
        [("issues".into(), import)],
        &BTreeMap::new(),
    )
    .unwrap();
    let Resolution::Available(pin) = &resolved["issues"] else {
        panic!("fixture's graph pin is available");
    };
    Access {
        host: peer.host.to_string(),
        project: project.to_owned(),
        pin: pin.public.clone(),
        method: "graph".into(),
        revision: 1.try_into().unwrap(),
    }
}
