//! Freshness and local authority for a replicated project graph.

use std::num::NonZeroU64;

use heiko_remote::outbox::ClientScope;
use heiko_ui_client::{
    RecordId,
    graph::{
        GraphResult,
        Incomplete,
        shared::{Access, Published},
    },
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Replica {
    scope: Option<Access>,
    pairing: Option<String>,
    head: Option<Published>,
    complete: Option<Published>,
    revoked_through: Option<NonZeroU64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View<'a> {
    Waiting,
    Ready(&'a GraphResult),
    Stale {
        previous: Option<&'a GraphResult>,
        incomplete: Option<Incomplete>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PageState {
    Missing,
    Loading,
    Denied,
    Ready,
    Cached,
    Stale,
    Incomplete,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Page {
    pub project: String,
    pub state: PageState,
    pub edge_limit: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested: Option<RecordId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projection: Option<GraphResult>,
    #[serde(skip)]
    authority: Option<Access>,
}

impl Page {
    pub(crate) fn new(
        project: &str,
        requested: Option<&RecordId>,
        state: PageState,
    ) -> Self {
        Self {
            project: project.to_owned(),
            state,
            edge_limit: heiko_ui_client::plan::Limits::default().children,
            requested: requested.cloned(),
            projection: None,
            authority: None,
        }
    }

    pub fn same_authority(&self, incoming: &Self) -> bool {
        self.authority == incoming.authority
    }

    pub(crate) fn observe(
        mut self,
        head: &Published,
        complete: Option<&Published>,
        offline: bool,
    ) -> Self {
        use heiko_ui_client::contract::FieldType;

        if head.access().method != "graph"
            || ["type", "title", "column"].iter().any(|name| {
                head.access().pin.row.get(*name) != Some(&FieldType::String)
            })
        {
            self.state = PageState::Denied;
            return self;
        }
        self.authority = Some(head.access().clone());
        let requested = self.requested.as_ref();
        let current = head.graph();
        let previous = complete
            .map(Published::graph)
            .filter(|graph| matches!(graph, GraphResult::Complete { .. }));
        let projection = match current {
            GraphResult::Complete { epic, .. }
                if requested.is_none() || epic.as_ref() == requested =>
            {
                self.state = if offline {
                    PageState::Cached
                } else {
                    PageState::Ready
                };
                Some(current)
            }
            GraphResult::Incomplete { .. }
                if requested.is_none() || head.requested() == requested =>
            {
                self.state = PageState::Incomplete;
                previous
            }
            _ => {
                self.state = if offline {
                    PageState::Stale
                } else {
                    PageState::Loading
                };
                previous
            }
        };
        self.projection = projection.cloned();
        self
    }
}

impl Replica {
    pub(crate) fn is_empty(&self) -> bool {
        self.scope.is_none()
    }

    pub(crate) fn bind(&mut self, peer: &ClientScope, scope: Option<Access>) {
        let scope = scope.filter(|access| access.host == peer.host.to_string());
        if self.scope != scope
            || self.pairing.as_deref() != Some(peer.pairing.as_str())
        {
            self.scope = scope;
            self.pairing = self.scope.as_ref().map(|_| peer.pairing.clone());
            self.head = None;
            self.complete = None;
            self.revoked_through = None;
        }
    }

    pub(crate) fn retain_peer(&mut self, peer: Option<&ClientScope>) {
        let current = self.scope.as_ref().zip(self.pairing.as_deref());
        if current.is_some_and(|(scope, pairing)| {
            peer.is_none_or(|peer| {
                scope.host != peer.host.to_string() || pairing != peer.pairing
            })
        }) {
            *self = Self::default();
        }
    }

    pub(crate) fn scope(&self) -> Option<&Access> {
        self.scope.as_ref()
    }

    pub(crate) fn page(&self, page: Page, offline: bool) -> Page {
        match &self.head {
            Some(head) => page.observe(head, self.complete.as_ref(), offline),
            None => page,
        }
    }

    pub(crate) fn observe(&mut self, graph: Published) -> bool {
        if self.scope.as_ref() != Some(graph.access())
            || self
                .revoked_through
                .is_some_and(|generation| generation >= graph.generation())
            || self
                .head
                .as_ref()
                .is_some_and(|old| old.generation() >= graph.generation())
        {
            return false;
        }
        if matches!(graph.graph(), GraphResult::Complete { .. }) {
            self.complete = Some(graph.clone());
        }
        self.head = Some(graph);
        true
    }

    /// A newer authoritative catalog can remove the shared entry. Record
    /// its last accepted generation so an old leaf cannot expose it again.
    pub(crate) fn remove(&mut self) -> bool {
        let Some(head) = self.head.take() else {
            return false;
        };
        self.revoked_through = Some(head.generation());
        self.complete = None;
        true
    }

    pub(crate) fn view(
        &self,
        requested: Option<&RecordId>,
        offline: bool,
    ) -> View<'_> {
        let Some(head) = &self.head else {
            return View::Waiting;
        };
        if !offline
            && head.requested() == requested
            && matches!(head.graph(), GraphResult::Complete { .. })
        {
            return View::Ready(head.graph());
        }
        let incomplete = match head.graph() {
            GraphResult::Incomplete { reason, .. }
                if head.requested() == requested =>
            {
                Some(*reason)
            }
            _ => None,
        };
        View::Stale {
            previous: self.complete.as_ref().map(Published::graph),
            incomplete,
        }
    }

    pub(crate) fn validate(&mut self) {
        let Some(scope) = &self.scope else {
            *self = Self::default();
            return;
        };
        if self
            .pairing
            .as_ref()
            .is_none_or(|pairing| pairing.is_empty() || pairing.len() > 160)
        {
            *self = Self::default();
            return;
        }
        let checked = |candidate: Published| {
            if scope != candidate.access() {
                return None;
            }
            candidate
                .encode()
                .and_then(|encoded| Published::decode(&encoded))
                .ok()
        };
        self.head = self.head.take().and_then(checked);
        self.complete = self.complete.take().and_then(checked).filter(|last| {
            matches!(last.graph(), GraphResult::Complete { .. })
        });
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use heiko_crdt::dot::{DotContext, ReplicaId};
    use heiko_ui_client::{
        PackageId,
        Revision,
        contract::{GraphLinkKind, ServiceContract},
        graph::{GraphRecord, Link},
        imports::ServiceImport,
        read::FieldValue,
        resolve::{PublishedService, Resolution, resolve},
    };

    use super::*;
    use crate::{
        catalog::{Catalog, Project},
        class_b::{ClassBMerkleIndex, PersistedReplica, REPLICA_FILE},
        phones::PhoneUp,
        update::HostUpdate,
        workspace::{Synced, headless::HeadlessWorkspace},
    };

    fn peer(byte: u8) -> ClientScope {
        ClientScope {
            host: ReplicaId::from_bytes([byte; 16]),
            pairing: "local-pairing".into(),
        }
    }

    fn access(
        peer: &ClientScope,
        project: &str,
        provider: &str,
        revision: u64,
    ) -> Access {
        let contract = ServiceContract::parse_json(r#"{"issues":{"version":1,"scope":"project","row":{"title":"string"},"queries":{"graph":{"limit":30,"returns":{"graph":{"links":{"limit":8,"kinds":["parent","blocks"]}}}}}}}"#).unwrap();
        let service = PublishedService {
            provider: PackageId::new(provider),
            name: "provider.issues".into(),
            schema: contract.0["issues"].clone(),
        };
        let import = ServiceImport {
            service: service.name.clone(),
            version: service.schema.version,
            queries: BTreeSet::from(["graph".into()]),
            commands: BTreeSet::new(),
            optional: false,
        };
        let resolved = resolve(
            &PackageId::new("layout"),
            &[],
            &[service],
            &BTreeMap::new(),
            [("issues".into(), import)],
            &BTreeMap::new(),
        )
        .unwrap();
        let Resolution::Available(pin) = &resolved["issues"] else {
            panic!("available graph pin")
        };
        Access {
            host: peer.host.to_string(),
            project: project.into(),
            pin: pin.public.clone(),
            method: "graph".into(),
            revision: revision.try_into().unwrap(),
        }
    }

    fn graph(
        scope: &Access,
        sequence: u64,
        revision: &str,
        epic: &str,
    ) -> Published {
        let node = |title: &str, links| GraphRecord {
            fields: BTreeMap::from([(
                "title".into(),
                FieldValue::String(title.into()),
            )]),
            links,
        };
        let link = |kind, id: &str| Link {
            kind,
            id: RecordId::new(id),
        };
        Published::share(
            scope.clone(),
            sequence.try_into().unwrap(),
            Some(RecordId::new(epic)),
            GraphResult::Complete {
                project: scope.project.clone(),
                snapshot: Revision::new(revision),
                epic: Some(RecordId::new(epic)),
                picker: vec![RecordId::new("E"), RecordId::new("Z")],
                records: BTreeMap::from([
                    (epic.into(), node("Selected epic", vec![])),
                    (
                        "A".into(),
                        node(
                            "First issue",
                            vec![link(GraphLinkKind::Parent, epic)],
                        ),
                    ),
                    (
                        "B".into(),
                        node(
                            "Second issue",
                            vec![
                                link(GraphLinkKind::Parent, epic),
                                link(GraphLinkKind::Blocks, "A"),
                            ],
                        ),
                    ),
                ]),
            },
        )
        .unwrap()
    }

    fn catalog(scope: &Access, publication: Option<Published>) -> Catalog {
        let mut catalog = Catalog {
            projects: vec![
                Project::new("work", "Public project", []),
                Project::new("home", "Another project", []),
            ],
            ..Catalog::default()
        };
        catalog.set_shared_client_graphs(&scope.host, publication);
        catalog.for_phones()
    }

    fn install(phone: &mut HeadlessWorkspace, catalog: Catalog) {
        let _ = phone.apply(&HostUpdate::catalog(catalog), 1);
    }

    fn repair(phone: &mut HeadlessWorkspace, snapshot: Synced) {
        let mut index = ClassBMerkleIndex::new();
        let targets = index.root_digests_for_devices(
            &snapshot,
            &snapshot.crdt,
            vec![("phone".into(), DotContext::new(), BTreeMap::new())],
        );
        let (_, generation, root) = targets[0];
        let mut pending = phone.reconcile_heartbeat(generation, &root);
        assert!(!pending.is_empty());
        for _ in 0..24 {
            if pending.is_empty() {
                break;
            }
            let mut next = Vec::new();
            for ask in pending {
                match ask {
                    PhoneUp::MerkleProbe {
                        generation,
                        domain,
                        target_root,
                        prefixes,
                    } => {
                        let answers = index
                            .answer_probe_pinned(
                                "phone",
                                generation,
                                domain,
                                target_root,
                                &prefixes,
                            )
                            .unwrap();
                        next.extend(
                            phone
                                .apply_merkle_reply(
                                    generation,
                                    domain,
                                    target_root,
                                    &answers,
                                    2,
                                )
                                .ups,
                        );
                    }
                    PhoneUp::MerkleFetch {
                        generation,
                        domain,
                        target_root,
                        keys,
                    } => {
                        let (batches, removed) = index
                            .answer_fetch_pinned(
                                "phone",
                                generation,
                                domain,
                                target_root,
                                &keys,
                                heiko_crdt::DEFAULT_MERKLE_PUT_BUDGET,
                            )
                            .unwrap();
                        for batch in batches {
                            next.extend(
                                phone
                                    .apply_merkle_put(
                                        generation,
                                        domain,
                                        target_root,
                                        batch.entries,
                                        &batch.chunks,
                                        &removed,
                                        2,
                                    )
                                    .ups,
                            );
                        }
                    }
                    other => panic!("unexpected repair request: {other:?}"),
                }
            }
            pending = next;
        }
        assert!(pending.is_empty());
        assert_eq!(phone.root_digest().catalog, root.catalog);
    }

    #[test]
    fn client_graph_replica_repairs_a_dropped_graph_and_recovers_offline() {
        let peer = peer(8);
        let scope = access(&peer, "work", "provider", 1);
        let mut phone = HeadlessWorkspace::new(ReplicaId::from_bytes([1; 16]));
        phone.bind_client_graph_peer(Some(peer.clone()));
        phone.bind_client_graph_access(Some(scope.clone()));
        let first = graph(&scope, 1, "11", "E");
        let second = graph(&scope, 2, "12", "E");
        let wanted = RecordId::new("E");
        install(&mut phone, catalog(&scope, Some(first.clone())));
        assert_eq!(
            phone.client_graph_view(Some(&wanted), false),
            View::Ready(first.graph())
        );
        let mut updated = phone.synced.clone();
        updated.catalog = catalog(&scope, Some(second.clone()));
        repair(&mut phone, updated);
        assert_eq!(
            phone.client_graph_view(Some(&wanted), false),
            View::Ready(second.graph())
        );
        let GraphResult::Complete {
            snapshot, records, ..
        } = second.graph()
        else {
            panic!("complete fixture")
        };
        assert_eq!(snapshot.as_str(), "12");
        assert_eq!(
            records.keys().map(String::as_str).collect::<Vec<_>>(),
            ["A", "B", "E"]
        );
        assert_eq!(
            records["B"]
                .links
                .iter()
                .filter(|link| link.kind == GraphLinkKind::Blocks)
                .count(),
            1
        );

        let dir = tempfile::tempdir().unwrap();
        phone.persisted_replica().store(dir.path()).unwrap();
        let persisted = PersistedReplica::load(dir.path()).unwrap();
        let mut restored =
            HeadlessWorkspace::new(ReplicaId::from_bytes([2; 16]));
        restored.bind_client_graph_peer(Some(peer));
        restored.restore_replica(persisted, 3);
        assert_eq!(
            restored.client_graph_view(Some(&wanted), true),
            View::Stale {
                previous: Some(second.graph()),
                incomplete: None
            }
        );
        install(&mut restored, catalog(&scope, Some(first)));
        assert_eq!(
            restored.client_graph_view(Some(&wanted), false),
            View::Ready(second.graph()),
            "a replay cannot lower the accepted revision"
        );
    }

    #[test]
    fn client_graph_replica_rechecks_provider_project_grant_and_pairing_and_marks_incomplete()
     {
        let host = peer(8);
        let scope = access(&host, "work", "provider", 1);
        let mut phone = HeadlessWorkspace::new(ReplicaId::from_bytes([1; 16]));
        let e = RecordId::new("E");
        let z = RecordId::new("Z");
        let original = graph(&scope, 1, "11", "E");
        let next = graph(&scope, 3, "13", "Z");
        phone.bind_client_graph_peer(Some(host.clone()));
        phone.bind_client_graph_access(Some(scope.clone()));
        install(&mut phone, catalog(&scope, Some(original.clone())));
        assert_eq!(
            phone.client_graph_view(Some(&z), false),
            View::Stale {
                previous: Some(original.graph()),
                incomplete: None
            }
        );

        let incomplete = Published::share(
            scope.clone(),
            2.try_into().unwrap(),
            Some(z.clone()),
            GraphResult::Incomplete {
                project: "work".into(),
                snapshot: Revision::new("12"),
                reason: Incomplete::Bounds,
            },
        )
        .unwrap();
        install(&mut phone, catalog(&scope, Some(incomplete)));
        assert_eq!(
            phone.client_graph_view(Some(&z), false),
            View::Stale {
                previous: Some(original.graph()),
                incomplete: Some(Incomplete::Bounds)
            }
        );
        install(&mut phone, catalog(&scope, Some(next.clone())));
        assert_eq!(
            phone.client_graph_view(Some(&z), false),
            View::Ready(next.graph())
        );
        install(&mut phone, catalog(&scope, None));
        install(&mut phone, catalog(&scope, Some(next.clone())));
        assert_eq!(
            phone.client_graph_view(Some(&z), false),
            View::Waiting,
            "removed old leaf cannot return"
        );

        for changed in [
            access(&host, "home", "provider", 1),
            access(&host, "work", "other-provider", 1),
            access(&host, "work", "provider", 2),
        ] {
            phone.bind_client_graph_access(Some(scope.clone()));
            install(
                &mut phone,
                catalog(&scope, Some(graph(&scope, 4, "14", "E"))),
            );
            assert!(matches!(
                phone.client_graph_view(Some(&e), false),
                View::Ready(_)
            ));
            phone.bind_client_graph_access(Some(changed));
            install(&mut phone, catalog(&scope, Some(next.clone())));
            assert_eq!(phone.client_graph_view(Some(&z), false), View::Waiting);
        }
        let other_host = peer(9);
        phone.bind_client_graph_peer(Some(other_host.clone()));
        phone.bind_client_graph_access(Some(access(
            &other_host,
            "work",
            "provider",
            1,
        )));
        install(&mut phone, catalog(&scope, Some(next)));
        assert_eq!(phone.client_graph_view(Some(&z), false), View::Waiting);
        let dir = tempfile::tempdir().unwrap();
        phone.persisted_replica().store(dir.path()).unwrap();
        let reloaded = PersistedReplica::load(dir.path()).unwrap();
        let mut restarted =
            HeadlessWorkspace::new(ReplicaId::from_bytes([5; 16]));
        restarted.bind_client_graph_peer(Some(other_host));
        restarted.restore_replica(reloaded, 5);
        assert_eq!(restarted.client_graph_view(Some(&z), true), View::Waiting);
    }

    #[test]
    fn client_graph_replica_reserved_catalog_values_cannot_publish_private_results()
     {
        use heiko_ui_client::graph::shared::KEY;
        use heiko_ui_plugin::PluginValue;

        let peer = peer(8);
        let scope = access(&peer, "work", "provider", 1);
        let shared = graph(&scope, 1, "11", "E");
        let mut catalog = catalog(&scope, None);
        let marker = "PRIVATE_GRAPH_RESULT";
        let private_scope = access(&peer, "home", "provider", 1);
        let private = graph(&private_scope, 1, "32", "Z")
            .encode()
            .unwrap()
            .replace("Second issue", marker);
        let private = Published::decode(&private).unwrap();
        catalog.projects[1]
            .plugins
            .insert(KEY.into(), PluginValue::typed(private.encode().unwrap()));
        assert!(serde_json::to_string(&catalog).unwrap().contains(marker));

        catalog.set_shared_client_graphs(&scope.host, [shared.clone()]);
        assert!(!serde_json::to_string(&catalog).unwrap().contains(marker));
        let mut phone = HeadlessWorkspace::new(ReplicaId::from_bytes([1; 16]));
        phone.bind_client_graph_peer(Some(peer));
        phone.bind_client_graph_access(Some(scope));
        let mut updated = phone.synced.clone();
        updated.catalog = catalog.for_phones();
        repair(&mut phone, updated);
        assert_eq!(
            phone.client_graph_view(Some(&RecordId::new("E")), false),
            View::Ready(shared.graph())
        );
        let dir = tempfile::tempdir().unwrap();
        phone.persisted_replica().store(dir.path()).unwrap();
        let bytes = std::fs::read(dir.path().join(REPLICA_FILE)).unwrap();
        assert!(
            !bytes
                .windows(marker.len())
                .any(|part| part == marker.as_bytes())
        );
    }
}
