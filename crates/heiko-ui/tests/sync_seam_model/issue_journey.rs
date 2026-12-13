//! Collaboration and a revision-bound Issues command on the real sync seams.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use heiko_luau_plugins_host::{
    built_in,
    registry::{
        Registry,
        client_authority::{Grant, Operation, Policy},
    },
    runtime::{self, Loaded},
    store::{Fuse, Stores},
};
use heiko_remote::outbox::ClientScope;
use heiko_ui_client::{
    PackageId,
    RecordId,
    activation::Proposal,
    binding::MountId,
    operation::{Frozen, OperationId, Outcome, Status},
    read::{FieldValue, Page, QueryKey, QueryScope},
    remote::{
        ClientConsumedReply,
        ClientReadReply,
        ClientReadStatus,
        ClientRequest,
        ClientStatus,
        ClientStatusReply,
    },
    resolve::PublicPin,
};
use heiko_ui_plugin::{
    ProjectCtx,
    client_services::{Origin, Read},
};
use heiko_ui_state::{
    client_edit_sessions::{NAMESPACE, Open, Session},
    client_fields::Scope,
    client_operations::State,
    client_saved_frontier::FormVersion,
    remote::{ClientReadInput, ClientReadSelection},
};
use serde_json::{Value, json};

use super::*;

const PROJECT: &str = "proj-0";
const PROVIDER: &str = "heiko-issues";
const SERVICE: &str = "heiko-issues.issue_edit";
const ORIGINAL_LAYOUT: &str = "client-issue-sheet";
const REPLACEMENT: &str = "client-issue-sheet-recovered";
const ID: &str = "42";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Restart {
    BeforeAdmission,
    AfterAdmission,
    AfterAck,
    AfterCommit,
    AfterMarker,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case {
    Applied,
    Stale,
    Revoked,
    ChangedSchema,
}

struct Provider {
    root: PathBuf,
    loaded: Loaded,
    scope: ClientScope,
}

impl Provider {
    async fn new(root: &Path, scope: ClientScope) -> Self {
        let loaded =
            runtime::load(PROVIDER, built_in::files(PROVIDER).unwrap())
                .await
                .unwrap();
        Self {
            root: root.to_owned(),
            loaded,
            scope,
        }
    }

    fn origin(&self, package: &str) -> Origin {
        Origin {
            host: self.scope.host.to_string(),
            principal: self.scope.pairing.clone(),
            package: PackageId::new(package),
        }
    }

    fn policy(&self, allow: bool) -> Policy {
        let host = self.scope.host.to_string();
        let principal = self.scope.pairing.clone();
        let provider = PackageId::new(PROVIDER);
        let layouts = [ORIGINAL_LAYOUT, REPLACEMENT].map(PackageId::new);
        Policy {
            host,
            projects: [(principal.clone(), [PROJECT.to_owned()].into())].into(),
            approved_clients: layouts
                .iter()
                .cloned()
                .map(|package| (principal.clone(), package))
                .collect(),
            selected_providers: [(SERVICE.to_owned(), provider.clone())].into(),
            grants: layouts
                .into_iter()
                .flat_map(move |caller| {
                    let provider = provider.clone();
                    let principal = principal.clone();
                    [
                        Operation::Query("read".into()),
                        Operation::Command("edit".into()),
                    ]
                    .into_iter()
                    .filter(move |operation| {
                        allow || matches!(operation, Operation::Query(_))
                    })
                    .map(move |operation| Grant {
                        service: SERVICE.into(),
                        project: PROJECT.into(),
                        provider: provider.clone(),
                        principal: principal.clone(),
                        caller: caller.clone(),
                        operation,
                    })
                })
                .collect(),
        }
    }

    async fn open(&self) -> Registry {
        self.open_with(self.loaded.clone(), Fuse::never()).await
    }

    async fn open_with(&self, loaded: Loaded, fuse: Arc<Fuse>) -> Registry {
        let registry = Registry::at(
            self.root.join("plugins"),
            self.root.join("allowed.json"),
            || {},
        )
        .with_built_in(vec![loaded])
        .with_stores(Arc::new(
            Stores::at(self.root.join("stores")).with_fuse(fuse),
        ));
        registry.load_built_in().await;
        registry.lists_projects(&[ProjectCtx {
            id: PROJECT.into(),
            name: "Issues".into(),
            repos: Vec::new(),
        }]);
        registry.set_client_service_policy(self.policy(true));
        registry
    }

    async fn replacement_schema(&self) -> Loaded {
        let mut files = self.loaded.files.clone();
        let contract = files.contract.as_mut().unwrap();
        let old = "issue_edit = {\n\t\tversion = 1,";
        assert!(contract.contains(old));
        *contract = contract.replace(old, "issue_edit = {\n\t\tversion = 2,");
        runtime::load(PROVIDER, files).await.unwrap()
    }

    async fn seed(&self, registry: &Registry) {
        let store = registry.stores().of(PROVIDER, PROJECT).await.unwrap();
        let mut session = store.session().await;
        session.put("rev", json!(7));
        session.put("issue/42", json!({
            "id": ID, "type": "task", "title": "Original", "description": "Old body",
            "column": "ready", "priority": 2, "created": 10, "updated": 11, "labels": [], "links": [],
        }));
        session.commit().await.unwrap();
    }

    async fn stored(&self, registry: &Registry) -> (Value, Value) {
        let store = registry.stores().of(PROVIDER, PROJECT).await.unwrap();
        let session = store.session().await;
        (
            session.get("rev").await.unwrap().unwrap(),
            session.get("issue/42").await.unwrap().unwrap(),
        )
    }
}

fn drain_frames(seam: &mut SyncSeamHarness) {
    for _ in 0..128 {
        let up = seam.deliver_next_up();
        let commit = seam.commit_pending_up(false, true, true);
        let down = seam.deliver_next_down();
        if !up && !commit && !down {
            return;
        }
    }
    panic!("wire did not settle");
}

fn phone_event(seam: &mut SyncSeamHarness, event: MachineEvent) {
    let step = seam.phone_machine.handle(event);
    seam.process_machine_step(step);
    drain_frames(seam);
}

fn has_saved_version(state: &ClassAState, version: &FormVersion) -> bool {
    let hash = canonical::hash_value(&(
        "heiko/edit-form/saved/v1",
        version.submitted(),
    ))
    .unwrap();
    let key = format!("saved/v1/{}", canonical::hex_encode(&hash));
    state.ui_value(NAMESPACE, &key) == Some(Some(&Value::Bool(true)))
}

fn fields(state: &ClassAState, draft: &Session) -> [String; 2] {
    ["title", "description"].map(|name| {
        state
            .shared_edit_text(draft, name)
            .expect("shared form field")
            .to_owned()
    })
}

fn pending_command(
    seam: &mut SyncSeamHarness,
    origin: &Origin,
    expected: &Frozen,
) -> Dot {
    drain_frames(seam);
    let pending = seam
        .pending_client_ups
        .pop_front()
        .expect("durable client command reached the computer");
    assert_eq!(pending.device, origin.principal);
    let ClientRequest::Command { package, frozen } =
        pending.body.decode::<ClientRequest>().unwrap()
    else {
        panic!("expected a client command")
    };
    assert_eq!(package, origin.package);
    assert_eq!(frozen, expected.bytes());
    pending.dot.expect("command carries durable delivery")
}

async fn receive_read(
    seam: &mut SyncSeamHarness,
    provider: &Provider,
    registry: &Registry,
    expected: &Origin,
) -> Page {
    let pending = seam
        .pending_client_ups
        .pop_front()
        .expect("native read request");
    assert!(pending.dot.is_none());
    assert_eq!(pending.device, expected.principal);
    let ClientRequest::Read {
        correlation,
        package,
        query,
    } = pending.body.decode::<ClientRequest>().unwrap()
    else {
        panic!("expected a client read")
    };
    assert_eq!(provider.origin(package.as_str()), *expected);
    let page = registry
        .client_service_port()
        .read(
            expected.clone(),
            Read {
                pin: query.pin,
                project: query.project,
                method: query.method,
                arguments: query.arguments,
                cursor: query.cursor.map(|cursor| cursor.cursor),
            },
        )
        .await
        .unwrap();
    let payload = Payload::encode_wire(&ClientReadReply {
        answer: ClientReadStatus::Ready {
            page: page.clone().into_raw(),
        },
    })
    .unwrap();
    let reply = seam
        .server
        .client_reply(&pending.target, correlation, payload, &seam.devices)
        .unwrap();
    seam.down_wire.push_back(reply);
    drain_frames(seam);
    page
}

fn select(
    seam: &mut SyncSeamHarness,
    provider: &Provider,
    origin: &Origin,
    pin: &PublicPin,
    mount: MountId,
) {
    phone_event(
        seam,
        MachineEvent::ClientRead {
            scope: provider.scope.clone(),
            input: ClientReadInput::Select {
                mount,
                queries: vec![ClientReadSelection {
                    package: origin.package.clone(),
                    pin: pin.clone(),
                    key: QueryKey {
                        scope: QueryScope {
                            host: origin.host.clone(),
                            principal: origin.principal.clone(),
                            provider: pin.provider.clone(),
                            service: pin.name.clone(),
                            version: pin.version,
                            project: PROJECT.into(),
                            query: "read".into(),
                            arguments: [(
                                "id".into(),
                                FieldValue::String(ID.into()),
                            )]
                            .into(),
                        },
                        cursor: None,
                    },
                }],
            },
        },
    );
}

async fn recover_receipt(
    seam: &mut SyncSeamHarness,
    registry: &Registry,
    original: &Origin,
    id: OperationId,
    lose: bool,
) -> Status {
    drain_frames(seam);
    while seam.pending_client_ups.is_empty() {
        let Some(timer) = seam.client_timers.pop_front() else {
            break;
        };
        phone_event(seam, timer);
    }
    let pending = seam
        .pending_client_ups
        .pop_front()
        .expect("phone looked up the saved receipt");
    assert!(pending.dot.is_none());
    assert_eq!(pending.device, original.principal);
    let ClientRequest::Lookup {
        correlation,
        package,
        project,
        operation,
    } = pending.body.decode::<ClientRequest>().unwrap()
    else {
        panic!("expected a receipt lookup")
    };
    assert_eq!(package, original.package);
    assert_eq!(project, PROJECT);
    assert_eq!(operation, id);
    let status = registry
        .records_operation_status(original, &project, operation)
        .await
        .unwrap();
    if !lose {
        let payload = Payload::encode_wire(&ClientStatusReply {
            operation,
            project,
            answer: ClientStatus::Report {
                status: status.clone(),
            },
        })
        .unwrap();
        let reply = seam
            .server
            .client_reply(&pending.target, correlation, payload, &seam.devices)
            .unwrap();
        seam.down_wire.push_back(reply);
        drain_frames(seam);
    }
    status
}

async fn consume_receipt(
    seam: &mut SyncSeamHarness,
    registry: &Registry,
    original: &Origin,
    id: OperationId,
    expected: &Status,
) {
    let pending = seam
        .pending_client_ups
        .pop_front()
        .expect("marked result scheduled a consumption confirmation");
    let ClientRequest::Consume {
        correlation,
        package,
        project,
        operation,
        status,
    } = pending.body.decode::<ClientRequest>().unwrap()
    else {
        panic!("expected a consumption confirmation")
    };
    assert!(pending.dot.is_none());
    assert_eq!(pending.device, original.principal);
    assert_eq!(package, original.package);
    assert_eq!(operation, id);
    assert_eq!(project, PROJECT);
    assert_eq!(&status, expected);
    let consumed = registry
        .client_service_port()
        .consume(original.clone(), project.clone(), operation, status)
        .await
        .unwrap();
    assert!(consumed);
    let body = Payload::encode_wire(&ClientConsumedReply {
        operation,
        project,
        consumed,
    })
    .unwrap();
    let reply = seam
        .server
        .client_reply(&pending.target, correlation, body, &seam.devices)
        .unwrap();
    seam.down_wire.push_back(reply);
    drain_frames(seam);
}

fn reject_foreign_host_reply(
    old: &SyncSeamHarness,
    origin: &Origin,
    id: OperationId,
    version: &FormVersion,
    terminal: Status,
) {
    let old_target = old
        .server
        .client_reply_target(
            old.phone_conn_id.unwrap(),
            &origin.principal,
            &old.devices,
        )
        .unwrap();
    let body = Payload::encode_wire(&ClientStatusReply {
        operation: id,
        project: PROJECT.into(),
        answer: ClientStatus::Report { status: terminal },
    })
    .unwrap();

    let mut other = SyncSeamHarness::with_client_protocol(true);
    assert!(other.pair_phone(true));
    assert_ne!(other.devices.host_id(), old.devices.host_id());
    other.phone_disk_outbox = old.phone_disk_outbox.clone();
    other.phone_disk_replica = old.phone_disk_replica.clone();
    other.phone_restart();
    drain_frames(&mut other);
    assert!(
        other
            .server
            .client_reply(&old_target, 1, body.clone(), &other.devices)
            .is_err()
    );
    let conn_id = other.phone_conn_id.unwrap().0;
    phone_event(
        &mut other,
        MachineEvent::ClientReply {
            conn_id,
            correlation: 1,
            body,
        },
    );
    assert_eq!(other.phone_machine.client_operation_state(id), None);
    assert!(!has_saved_version(&other.phone_ws.synced.crdt, version));
}

async fn exercise(restart: Restart, case: Case, write_cut: Option<i64>) {
    let directory = tempfile::tempdir().unwrap();
    let mut seam = SyncSeamHarness::with_client_protocol(true);
    let stale = case == Case::Stale;
    let applied = case == Case::Applied;
    seam.log(format!("issue journey restart={restart:?} case={case:?} write_cut={write_cut:?}"));
    assert!(seam.pair_phone(true));
    drain_frames(&mut seam);
    let scope = ClientScope::from(seam.phone_creds.as_ref().unwrap());
    let provider = Provider::new(directory.path(), scope.clone()).await;
    let mut registry = provider.open().await;
    provider.seed(&registry).await;
    let origin = provider.origin(ORIGINAL_LAYOUT);
    let pin = registry
        .client_service_port()
        .bundled_issue_edit_pin()
        .unwrap();
    let mount = MountId::allocate().unwrap();
    select(&mut seam, &provider, &origin, &pin, mount);
    let first_read =
        receive_read(&mut seam, &provider, &registry, &origin).await;
    phone_event(
        &mut seam,
        MachineEvent::ClientRead {
            scope: scope.clone(),
            input: ClientReadInput::Select {
                mount,
                queries: Vec::new(),
            },
        },
    );
    let base = first_read.rows()[0].reference.clone();

    let mut inline = HeadlessWorkspace::new(ReplicaId::from_bytes([63; 16]));
    inline.apply(&HostUpdate::catalog(seam.host_synced.catalog.clone()), 2);
    inline.select_project(&PROJECT.into());
    seam.phone_ws.select_project(&PROJECT.into());
    let draft_scope = Scope {
        host: origin.host.clone(),
        workflow: format!("{SERVICE}/edit"),
        project: PROJECT.into(),
        entity: RecordId::new(ID),
        schema: pin.fingerprint.clone(),
        edit_session: None,
    };
    let initial = [
        ("title".to_owned(), "Original".to_owned()),
        ("description".to_owned(), "Old body".to_owned()),
    ]
    .into();
    let (created, event) = inline
        .open_client_edit_session(
            draft_scope.clone(),
            base.revision.clone(),
            &initial,
            3,
        )
        .unwrap();
    let Open::Created { session, .. } = created else {
        panic!("desktop created the shared form")
    };
    seam.apply_host_workspace_event(&event.unwrap());
    seam.persisted_host_synced = seam.host_synced.clone();
    drain_frames(&mut seam);
    assert_eq!(
        seam.phone_ws
            .synced
            .crdt
            .shared_edit_session(&draft_scope, session.id()),
        Some(session.clone())
    );

    seam.disconnect_phone();
    let event = seam
        .phone_ws
        .change_client_edit_text(
            &session,
            "description",
            "Phone body".into(),
            4,
        )
        .unwrap();
    phone_event(&mut seam, MachineEvent::Workspace(event));
    let submitted =
        FormVersion::capture(&seam.phone_ws.synced.crdt, &session).unwrap();
    let operation = Frozen::submit(
        OperationId::new(),
        &Proposal {
            scope: first_read.key().scope.clone(),
            pin: pin.clone(),
            command: "edit".into(),
            record: base.clone(),
            arguments: [
                ("title".into(), json!("Original")),
                ("description".into(), json!("Phone body")),
            ]
            .into(),
        },
        submitted.submitted(),
    )
    .unwrap();
    let id = operation.request().id;
    for _ in 0..2 {
        phone_event(
            &mut seam,
            MachineEvent::ClientSubmit {
                scope: scope.clone(),
                package: origin.package.clone(),
                operation: operation.clone(),
            },
        );
    }
    assert_eq!(
        seam.phone_machine
            .outbox()
            .client_operations(&scope)
            .count(),
        1
    );
    assert!(seam.pending_client_ups.is_empty());
    assert!(!has_saved_version(&seam.phone_ws.synced.crdt, &submitted));

    let later = inline
        .change_client_edit_text(&session, "title", "Desktop title".into(), 5)
        .unwrap();
    seam.apply_host_workspace_event(&later);
    seam.persisted_host_synced = seam.host_synced.clone();
    for text in ["temporary local text", "Phone body"] {
        let event = seam
            .phone_ws
            .change_client_edit_text(&session, "description", text.into(), 6)
            .unwrap();
        phone_event(&mut seam, MachineEvent::Workspace(event));
    }
    let later_version =
        FormVersion::capture(&seam.phone_ws.synced.crdt, &session).unwrap();
    assert_ne!(
        later_version.submitted()["description"],
        submitted.submitted()["description"]
    );

    if stale {
        let store = registry.stores().of(PROVIDER, PROJECT).await.unwrap();
        let mut stored = store.session().await;
        let mut row = stored.get("issue/42").await.unwrap().unwrap();
        row["title"] = json!("Another saved issue");
        stored.put("issue/42", row);
        stored.put("rev", json!(8));
        stored.commit().await.unwrap();
    }

    if restart == Restart::BeforeAdmission {
        seam.host_restart();
        seam.phone_restart();
        registry = provider.open().await;
    } else {
        assert!(seam.reconnect_phone(true));
    }
    let mut delivery = pending_command(&mut seam, &origin, &operation);
    assert_eq!(
        registry
            .reserve_records_operation(&origin, &operation)
            .await
            .unwrap(),
        Outcome::Accepted
    );
    if restart == Restart::AfterAdmission {
        seam.host_restart();
        seam.phone_restart();
        registry = provider.open().await;
        delivery = pending_command(&mut seam, &origin, &operation);
        assert_eq!(
            registry
                .reserve_records_operation(&origin, &operation)
                .await
                .unwrap(),
            Outcome::Accepted
        );
    }
    seam.commit_dot_now(delivery, true, true);
    drain_frames(&mut seam);
    assert_eq!(
        seam.phone_machine.client_operation_state(id),
        Some(&State::Waiting)
    );
    assert!(!has_saved_version(&seam.phone_ws.synced.crdt, &submitted));
    if restart == Restart::AfterAck {
        seam.host_restart();
        seam.phone_restart();
        registry = provider.open().await;
    }

    if let Some(cut) = write_cut {
        drop(registry);
        let interrupted = provider
            .open_with(provider.loaded.clone(), Fuse::after(cut))
            .await;
        assert!(
            interrupted
                .execute_records_operation(&origin, id)
                .await
                .is_err()
        );
        assert_eq!(provider.stored(&interrupted).await.0, json!(7));
        assert_eq!(
            interrupted
                .records_operation_status(&origin, PROJECT, id)
                .await
                .unwrap(),
            Status::Pending
        );
        drop(interrupted);
        seam.host_restart();
        seam.phone_restart();
        registry = provider.open().await;
    }
    match case {
        Case::Revoked => {
            registry.set_client_service_policy(provider.policy(false))
        }
        Case::ChangedSchema => {
            drop(registry);
            registry = provider
                .open_with(provider.replacement_schema().await, Fuse::never())
                .await;
        }
        _ => {}
    }

    let outcome = registry
        .execute_records_operation(&origin, id)
        .await
        .unwrap()
        .unwrap();
    assert!(match case {
        Case::Applied => matches!(outcome, Outcome::Applied { .. }),
        Case::Stale => matches!(outcome, Outcome::Conflict { .. }),
        Case::Revoked => outcome == Outcome::Denied,
        Case::ChangedSchema => outcome == Outcome::Unsupported,
    });
    if case == Case::Revoked {
        assert_eq!(
            registry
                .records_operation_status(&origin, PROJECT, id)
                .await
                .unwrap(),
            Status::NeedsReview
        );
        registry.set_client_service_policy(provider.policy(true));
    }
    if case == Case::ChangedSchema {
        drop(registry);
        registry = provider.open().await;
    }
    let (rev, row) = provider.stored(&registry).await;
    assert_eq!(rev, json!(if applied || stale { 8 } else { 7 }));
    assert_eq!(
        row["title"],
        json!(if stale {
            "Another saved issue"
        } else {
            "Original"
        })
    );
    assert_eq!(
        row["description"],
        json!(if applied { "Phone body" } else { "Old body" })
    );
    let terminal = Status::Terminal {
        version: 1,
        outcome: outcome.clone(),
    };

    // Reopen the ledger and the paired endpoint before delivery. The old
    // package may still recover its private receipt while a new layout is active.
    drain_frames(&mut seam);
    if !seam.pending_client_ups.is_empty() {
        assert_eq!(
            recover_receipt(&mut seam, &registry, &origin, id, true).await,
            terminal
        );
    }
    if restart == Restart::AfterCommit || restart == Restart::AfterAck {
        seam.host_restart();
        seam.phone_restart();
        registry = provider.open().await;
    }
    let replacement = provider.origin(REPLACEMENT);
    drain_frames(&mut seam);
    assert_eq!(
        recover_receipt(&mut seam, &registry, &origin, id, false).await,
        terminal
    );
    assert_eq!(
        has_saved_version(&seam.phone_ws.synced.crdt, &submitted),
        applied
    );
    consume_receipt(&mut seam, &registry, &origin, id, &terminal).await;
    select(
        &mut seam,
        &provider,
        &replacement,
        &pin,
        MountId::allocate().unwrap(),
    );
    let visible =
        receive_read(&mut seam, &provider, &registry, &replacement).await;
    assert_eq!(
        visible.rows()[0].fields["title"],
        FieldValue::String(row["title"].as_str().unwrap().to_owned())
    );
    assert!(matches!(
        seam.phone_machine.client_operation_state(id),
        Some(State::Conflict(_))
            | Some(State::AppliedAwaitingRefresh(_))
            | Some(State::Rejected(_))
    ));
    let expected_fields = ["Desktop title".to_owned(), "Phone body".to_owned()];
    let current =
        FormVersion::capture(&seam.phone_ws.synced.crdt, &session).unwrap();
    assert!(!has_saved_version(&seam.phone_ws.synced.crdt, &current));
    assert!(!has_saved_version(&seam.host_synced.crdt, &current));
    assert_eq!(
        fields(&seam.phone_ws.synced.crdt, &session),
        expected_fields
    );
    assert_eq!(fields(&seam.host_synced.crdt, &session), expected_fields);
    inline.apply(
        &HostUpdate::ClassADelta(Box::new(seam.host_synced.crdt.clone())),
        18,
    );
    assert_eq!(fields(&inline.synced.crdt, &session), expected_fields);
    let (opened, event) = inline
        .open_client_edit_session(
            draft_scope,
            visible.rows()[0].reference.revision.clone(),
            &initial,
            19,
        )
        .unwrap();
    assert!(event.is_none());
    assert!(match opened {
        Open::Choose(sessions) => sessions == [session],
        Open::Joined(joined) => joined == session && !applied && !stale,
        Open::Created { .. } => false,
    });
    assert_eq!(
        registry
            .records_operation_status(&replacement, PROJECT, id)
            .await
            .unwrap(),
        Status::NeedsReview,
        "the replacement package cannot read the original owner's receipt",
    );

    if restart == Restart::AfterMarker {
        seam.host_restart();
        seam.phone_restart();
        registry = provider.open().await;
        drain_frames(&mut seam);
        assert_eq!(
            has_saved_version(&seam.phone_ws.synced.crdt, &submitted),
            applied
        );
        assert_eq!(
            has_saved_version(&seam.host_synced.crdt, &submitted),
            applied
        );
    }
    assert_eq!(
        registry
            .records_operation_status(&origin, PROJECT, id)
            .await
            .unwrap(),
        terminal
    );
    assert_eq!(provider.stored(&registry).await, (rev, row));
    if restart == Restart::AfterCommit && applied && write_cut.is_none() {
        reject_foreign_host_reply(&seam, &origin, id, &submitted, terminal);
    }
}

#[hegel::test(test_cases = 16)]
fn client_issue_sync_journey_generated_crash_and_permission_schedules(
    tc: TestCase,
) {
    let restart = [
        Restart::BeforeAdmission,
        Restart::AfterAdmission,
        Restart::AfterAck,
        Restart::AfterCommit,
        Restart::AfterMarker,
    ][tc.draw(gs::integers::<usize>().max_value(4))];
    let case = [
        Case::Applied,
        Case::Stale,
        Case::Revoked,
        Case::ChangedSchema,
    ][tc.draw(gs::integers::<usize>().max_value(3))];
    let cut = if case == Case::Applied {
        tc.draw(gs::optional(
            gs::integers::<i64>().min_value(0).max_value(3),
        ))
    } else {
        None
    };
    heiko_testing::block_on_io(exercise(restart, case, cut));
}

#[test]
fn client_issue_sync_journey_reopens_both_ends_with_an_applied_and_a_stale_save()
 {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        for restart in [
            Restart::BeforeAdmission,
            Restart::AfterAdmission,
            Restart::AfterAck,
            Restart::AfterCommit,
            Restart::AfterMarker,
        ] {
            for case in [Case::Applied, Case::Stale] {
                exercise(restart, case, None).await;
            }
        }
        for case in [Case::Revoked, Case::ChangedSchema] {
            exercise(Restart::AfterAck, case, None).await;
        }
        for cut in 0..=3 {
            exercise(Restart::AfterAck, Case::Applied, Some(cut)).await;
        }
    });
}
