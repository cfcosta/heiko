use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use heiko_ui_client::{
    ContributionId,
    PackageId,
    RecordId,
    RecordRef,
    Revision,
    activation::Proposal,
    binding::{Owner, Registry},
    contract::ServiceContract,
    imports::ServiceImport,
    operation::{
        Frozen,
        OperationId,
        Outcome,
        Resource,
        Status,
        SubmittedFields,
    },
    read::{Page, QueryKey, QueryScope, RawPage, RawRecord, ReadState},
    resolve::{PublicPin, PublishedService, Resolution, resolve},
};
use heiko_ui_plugin::{
    client_services::{ClientServices, Error, Origin, Port, Read, Submission},
    registry::HostFuture,
};
use heiko_ui_state::{
    client_operations::{Observation, Operations, State},
    client_reads::{Request as ReadRequest, Subscriptions, Ticket},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::{mpsc, oneshot};

use super::{Admission, Host, HostEventsTx, LocalClient, tests::test_host};

mod client_agent_adapter;
mod create_confirmation;

fn fixture() -> (Origin, PublicPin) {
    read_pin("tracker", 1)
}

fn read_pin(provider_name: &str, version: u32) -> (Origin, PublicPin) {
    let contract = ServiceContract::parse_json(
        r#"{"tasks":{"version":1,"scope":"project","row":{"done":"boolean"},"queries":{"list":{"returns":"rows","limit":50}},"commands":{"finish":{"target":"row","returns":"row"}}}}"#,
    ).unwrap();
    let mut schema = contract.0["tasks"].clone();
    schema.version = version.try_into().unwrap();
    let provider = PackageId::new(provider_name);
    let name = format!("{provider_name}.tasks");
    let origin = Origin {
        host: "desk".to_owned(),
        principal: "owner".to_owned(),
        package: PackageId::new("layout"),
    };
    let resolutions = resolve(
        &origin.package,
        &[],
        &[PublishedService {
            provider,
            name: name.clone(),
            schema: schema.clone(),
        }],
        &BTreeMap::new(),
        [(
            "tasks".to_owned(),
            ServiceImport {
                service: name,
                version: schema.version,
                queries: ["list".to_owned()].into(),
                commands: ["finish".to_owned()].into(),
                optional: false,
            },
        )],
        &BTreeMap::new(),
    )
    .unwrap();
    let Resolution::Available(service) = &resolutions["tasks"] else {
        panic!("resolved fixture")
    };
    (origin, service.public.clone())
}

fn key(origin: &Origin, pin: &PublicPin) -> QueryKey {
    QueryKey {
        scope: QueryScope {
            host: origin.host.clone(),
            principal: origin.principal.clone(),
            provider: pin.provider.clone(),
            service: pin.name.clone(),
            project: "garden".to_owned(),
            version: pin.version,
            query: "list".to_owned(),
            arguments: BTreeMap::new(),
        },
        cursor: None,
    }
}

fn operation(key: &QueryKey, pin: &PublicPin, id: &str) -> Frozen {
    Frozen::submit(
        OperationId::new(),
        &Proposal {
            scope: key.scope.clone(),
            pin: pin.clone(),
            command: "finish".to_owned(),
            record: RecordRef {
                id: RecordId::new(id),
                revision: Revision::new("r-before"),
            },
            arguments: BTreeMap::new(),
        },
        &SubmittedFields::from([(
            "done".to_owned(),
            Revision::new(format!("submitted-{id}")),
        )]),
    )
    .unwrap()
}

fn applied(frozen: &Frozen) -> Outcome {
    let request = frozen.request();
    Outcome::Applied {
        resource: Resource {
            provider: request.pin.provider.clone(),
            service: request.pin.name.clone(),
            project: request.project.clone(),
            record: RecordRef {
                id: request.target.id.clone(),
                revision: Revision::new("r-applied"),
            },
        },
    }
}

fn client(host: &Arc<Host>, origin: &Origin) -> LocalClient {
    let (tx, _) = mpsc::unbounded_channel();
    HostEventsTx {
        tx,
        host: Arc::downgrade(host),
    }
    .client(origin.clone())
}

fn with_port(service: Port) -> (tempfile::TempDir, Arc<Host>) {
    let (directory, host) = test_host();
    let host = Arc::into_inner(host)
        .expect("unique test host")
        .with_service(service);
    (directory, Arc::new(host))
}

fn page(origin: &Origin, read: Read, row: RawRecord) -> Page {
    let key = QueryKey {
        scope: QueryScope {
            host: origin.host.clone(),
            principal: origin.principal.clone(),
            project: read.project,
            provider: read.pin.provider.clone(),
            service: read.pin.name.clone(),
            version: read.pin.version,
            query: read.method.clone(),
            arguments: read.arguments,
        },
        cursor: None,
    };
    Page::validate(
        key,
        RawPage {
            snapshot: Revision::new(format!("view-{}", row.revision.as_str())),
            rows: vec![row],
            next: None,
        },
        &read.pin.queries[&read.method],
        &read.pin.row,
    )
    .unwrap()
}

struct Pending {
    origin: Origin,
    frozen: Frozen,
    release: oneshot::Sender<Result<Outcome, Error>>,
}

struct Controlled {
    captured: mpsc::UnboundedSender<Pending>,
    row: Mutex<RawRecord>,
    notice: Option<heiko_ui_client::release::Notice>,
}

impl ClientServices for Controlled {
    fn release_notice(
        &self,
        host: String,
    ) -> HostFuture<'_, Result<Option<heiko_ui_client::release::Notice>, Error>>
    {
        Box::pin(async move {
            Ok(self.notice.clone().map(|mut notice| {
                if notice.host.is_empty() {
                    notice.host = host;
                }
                notice
            }))
        })
    }

    fn read<'a>(
        &'a self,
        origin: Origin,
        read: Read,
    ) -> HostFuture<'a, Result<Page, Error>> {
        Box::pin(async move {
            Ok(page(&origin, read, self.row.lock().unwrap().clone()))
        })
    }

    fn submit<'a>(
        &'a self,
        origin: Origin,
        frozen: Frozen,
    ) -> HostFuture<'a, Result<Submission, Error>> {
        Box::pin(async move {
            let (release, after) = oneshot::channel();
            self.captured
                .send(Pending {
                    origin,
                    frozen,
                    release,
                })
                .map_err(|_| Error::Storage)?;
            Ok(Submission::Accepted(Box::pin(async move {
                after.await.map_err(|_| Error::Unavailable)?
            })))
        })
    }

    fn status<'a>(
        &'a self,
        _: Origin,
        _: String,
        _: OperationId,
    ) -> HostFuture<'a, Result<Status, Error>> {
        Box::pin(async { Ok(Status::NeedsReview) })
    }
}

fn ticket(requests: &[ReadRequest]) -> Ticket {
    let [ReadRequest::Fetch(ticket)] = requests else {
        panic!("one coalesced read: {requests:?}")
    };
    ticket.clone()
}

#[test]
fn client_release_descriptor_host_producer_uses_its_replica_identity() {
    use heiko_ui_client::{
        PackageId,
        release::{CATALOG_KEY, FORMAT, Notice, Release},
    };

    for claimed_host in ["", "forged-host"] {
        let (tx, _) = mpsc::unbounded_channel();
        let notice = Notice {
            format: FORMAT,
            host: claimed_host.into(),
            generation: 1u64.try_into().unwrap(),
            package: PackageId::new("layout"),
            publisher: "owner".into(),
            release: Release::Withdrawn,
        };
        let (_dir, host) = with_port(Arc::new(Controlled {
            captured: tx,
            row: Mutex::new(RawRecord {
                id: RecordId::new("unused"),
                revision: Revision::new("unused"),
                fields: BTreeMap::new(),
            }),
            notice: Some(notice.clone()),
        }));
        let catalog = host.runtime.block_on(host.catalog());
        if claimed_host.is_empty() {
            let encoded =
                catalog.plugin_data[CATALOG_KEY].json().as_str().unwrap();
            assert_eq!(
                Notice::decode(encoded).unwrap(),
                Notice {
                    host: host.replica_id().to_string(),
                    ..notice
                }
            );
        } else {
            assert!(!catalog.plugin_data.contains_key(CATALOG_KEY));
        }
    }
}

#[test]
fn client_local_driver_correlates_reverse_answers_and_refreshes_the_window() {
    let (origin, pin) = fixture();
    let key = key(&origin, &pin);
    let one = operation(&key, &pin, "mail");
    let two = operation(&key, &pin, "invoice");
    let (tx, mut captured) = mpsc::unbounded_channel();
    let port = Arc::new(Controlled {
        captured: tx,
        notice: None,
        row: Mutex::new(RawRecord {
            id: RecordId::new("mail"),
            revision: Revision::new("r-before"),
            fields: [("done".to_owned(), json!(false))].into(),
        }),
    });
    let (_dir, host) = with_port(port.clone());
    let port_client = client(&host, &origin);
    host.runtime.block_on(async {
        let mount = Registry::<()>::default().mount(Owner {
            window: 1, surface: "page".to_owned(),
            package: origin.package.clone(),
            contribution: ContributionId::new("checklist"),
            project: Some(key.scope.project.clone()),
        }).unwrap();
        let mut reads = Subscriptions::default();
        let watch = reads.select(mount, [key.clone()]);
        let ready = port_client.read(ticket(&watch.requests), pin.clone()).await.deliver(&mut reads);
        assert!(matches!(&*ready[0].state, ReadState::Ready(page) if page.rows()[0].reference == one.request().target));

        let mut operations = Operations::default();
        for frozen in [&one, &two] {
            assert!(operations.submit(origin.clone(), frozen, Some(mount)));
        }
        let mut a = port_client.submit(one.clone());
        let pending_a = captured.recv().await.unwrap();
        let b = port_client.submit(two.clone());
        let pending_b = captured.recv().await.unwrap();
        assert_eq!((&pending_a.origin, &pending_a.frozen), (&origin, &one));
        assert_eq!((&pending_b.origin, &pending_b.frozen), (&origin, &two));
        assert_eq!(a.admitted.await.unwrap(), Ok(Admission::Accepted));
        assert_eq!(b.admitted.await.unwrap(), Ok(Admission::Accepted));
        operations.acknowledge(&origin, one.request().id);
        operations.acknowledge(&origin, two.request().id);
        assert_eq!(operations.get(two.request().id).unwrap().state(), &State::Waiting);
        pending_b.release.send(Ok(Outcome::Denied)).unwrap();
        let b = b.answer.await.unwrap();
        assert_eq!(b.id, two.request().id);
        assert_eq!(b.origin, origin);
        assert_eq!(b.project, "garden");
        assert_eq!(b.result, Ok(Outcome::Denied));
        let rejection = operations.answer(&b.origin, b.id, b.result.unwrap()).unwrap();
        assert_eq!(rejection.id, two.request().id);
        assert!(matches!(rejection.state, State::Rejected(_)));
        assert!(matches!(a.answer.try_recv(), Err(oneshot::error::TryRecvError::Empty)));
        let answer = applied(&one);
        let Outcome::Applied { resource } = &answer else { unreachable!() };
        {
            let mut row = port.row.lock().unwrap();
            row.revision = resource.record.revision.clone();
            row.fields.insert("done".to_owned(), json!(true));
        }
        pending_a.release.send(Ok(answer.clone())).unwrap();
        let a = a.answer.await.unwrap();
        assert_eq!(a.id, one.request().id);
        assert_eq!(a.origin, origin);
        assert_eq!(a.project, "garden");
        assert_eq!(a.result, Ok(answer.clone()));
        assert!(operations.answer(&a.origin, a.id, a.result.unwrap()).is_none());
        let refresh = reads.refresh(&key);
        let ready = port_client.read(ticket(&refresh.requests), pin).await.deliver(&mut reads);
        let ReadState::Ready(page) = &*ready[0].state else {
            panic!("refreshed page")
        };
        assert_eq!(page.rows()[0].reference, resource.record);
        let complete = operations.observe(&Observation {
            origin: origin.clone(),
            target: operations.get(a.id).unwrap().submission.target.clone(),
            revision: Some(page.rows()[0].reference.revision.clone()),
            verified_after: None,
        });
        assert_eq!(complete.len(), 1);
        assert_eq!(complete[0].id, one.request().id);
        assert_eq!(complete[0].state, State::Complete(resource.clone()));
    });
}

#[derive(Default, Serialize, Deserialize)]
struct Stored {
    replies: BTreeMap<OperationId, ([u8; 32], Outcome)>,
    writes: usize,
}

/// An independent persistent port fixture. The driver's envelope and
/// transport must preserve its frozen identity on every call.
struct DiskPort(PathBuf);

impl DiskPort {
    fn load(&self) -> Stored {
        std::fs::read(&self.0).map_or_else(
            |error| {
                assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
                Stored::default()
            },
            |bytes| serde_json::from_slice(&bytes).unwrap(),
        )
    }

    fn save(&self, state: &Stored) -> Result<(), Error> {
        let staging = self.0.with_extension("pending");
        std::fs::write(&staging, serde_json::to_vec(state).unwrap())
            .map_err(|_| Error::Storage)?;
        std::fs::rename(&staging, &self.0).map_err(|_| Error::Storage)
    }
}

impl ClientServices for DiskPort {
    fn read<'a>(
        &'a self,
        _: Origin,
        _: Read,
    ) -> HostFuture<'a, Result<Page, Error>> {
        Box::pin(async { Err(Error::Unavailable) })
    }

    fn submit<'a>(
        &'a self,
        _: Origin,
        frozen: Frozen,
    ) -> HostFuture<'a, Result<Submission, Error>> {
        let file = self.0.clone();
        Box::pin(async move {
            let store = Self(file);
            let id = frozen.request().id;
            let mut state = store.load();
            let hash = frozen.hash();
            if let Some((old, answer)) = state.replies.get(&id) {
                if *old != hash {
                    return Err(Error::ChangedPayload);
                }
                if *answer != Outcome::Accepted {
                    let answer = answer.clone();
                    return Ok(Submission::Accepted(Box::pin(async {
                        Ok(answer)
                    })));
                }
            }
            state.replies.insert(id, (hash, Outcome::Accepted));
            store.save(&state)?;
            Ok(Submission::Accepted(Box::pin(async move {
                let mut state = store.load();
                let answer = applied(&frozen);
                state.writes += 1;
                state.replies.insert(id, (hash, answer.clone()));
                store.save(&state)?;
                Ok(answer)
            })))
        })
    }

    fn status<'a>(
        &'a self,
        _: Origin,
        _: String,
        id: OperationId,
    ) -> HostFuture<'a, Result<Status, Error>> {
        Box::pin(async move {
            Ok(match self.load().replies.remove(&id) {
                Some((_, Outcome::Accepted)) => Status::Pending,
                Some((_, outcome)) => Status::Terminal {
                    version: 1,
                    outcome,
                },
                None => Status::NeedsReview,
            })
        })
    }
}

#[test]
fn client_local_driver_recovers_a_lost_answer_and_resends_the_exact_operation()
{
    let (origin, pin) = fixture();
    let key = key(&origin, &pin);
    let frozen = operation(&key, &pin, "mail");
    let id = frozen.request().id;
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("results.json");
    let (_dir, host) = with_port(Arc::new(DiskPort(file.clone())));
    let local = client(&host, &origin);
    host.runtime.block_on(async {
        let submitted = local.submit(frozen.clone());
        drop(submitted.answer);
        assert_eq!(submitted.admitted.await.unwrap(), Ok(Admission::Accepted));
        let recovered = local.status("garden".to_owned(), id).await;
        assert_eq!(recovered.id, id);
        assert_eq!(recovered.origin, origin);
        assert_eq!(recovered.project, "garden");
        assert_eq!(
            recovered.result,
            Ok(Status::Terminal {
                version: 1,
                outcome: applied(&frozen)
            })
        );
    });
    drop(host);

    let (_dir, reopened) = with_port(Arc::new(DiskPort(file.clone())));
    let local = client(&reopened, &origin);
    reopened.runtime.block_on(async {
        let retried = local.submit(frozen.clone());
        assert_eq!(retried.admitted.await.unwrap(), Ok(Admission::Accepted));
        let answer = retried.answer.await.unwrap();
        assert_eq!(answer.id, id);
        assert_eq!(answer.result, Ok(applied(&frozen)));
        assert_eq!(DiskPort(file).load().writes, 1);
    });

    let (_dir, empty) = test_host();
    let local = client(&empty, &origin);
    empty.runtime.block_on(async {
        let unavailable = local.submit(frozen);
        assert_eq!(
            unavailable.admitted.await.unwrap(),
            Err(Error::Unavailable)
        );
        let answer = unavailable.answer.await.unwrap();
        assert_eq!(answer.id, id);
        assert_eq!(answer.result, Err(Error::Unavailable));
        assert_eq!(
            local.status("garden".to_owned(), id).await.result,
            Err(Error::Unavailable)
        );
    });
}

#[test]
fn client_authenticated_origin_mirror_checks_delivery_and_ignores_claimed_identity()
 {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use heiko_crdt::canonical;
    use heiko_ui_plugin::app::{
        App,
        ClientDelivery,
        ClientOrigin,
        ClientRequest,
        ClientUp,
        Commit,
    };

    use crate::mirror::{Ask, Mirror, RemoteClientService};

    let (mirror, mut window) = Mirror::new();
    let (fixture_origin, pin) = fixture();
    let frozen = operation(&key(&fixture_origin, &pin), &pin, "invoice");
    let command = ClientRequest::Command {
        package: fixture_origin.package.clone(),
        frozen: frozen.bytes().to_vec(),
    };
    let delivered = ClientDelivery {
        replica: "phone-replica".into(),
        counter: 71,
    };
    let make = |pairing: &str, delivery, body, commit| ClientUp {
        origin: ClientOrigin {
            host: "paired-host".into(),
            pairing: pairing.to_owned(),
            connection: 34,
        },
        delivery,
        body,
        commit,
        reply: Arc::new(|_, _| {
            Box::pin(async { panic!("validation must not send a reply") })
        }),
    };

    mirror.client_up(make(
        "paired-a",
        None,
        canonical::encode(&command).unwrap(),
        Commit::noop(),
    ));
    assert!(
        window.asked.try_recv().is_err(),
        "ephemeral command escaped the boundary"
    );

    let calls = Arc::new(AtomicUsize::new(0));
    let record = calls.clone();
    mirror.client_up(make(
        "paired-a",
        Some(delivered.clone()),
        canonical::encode(&command).unwrap(),
        Commit::new(move |ok| {
            record.store(if ok { 1 } else { 2 }, Ordering::SeqCst)
        }),
    ));
    let Ask::ClientService(command) = window.asked.try_recv().unwrap() else {
        panic!("expected a trusted service command");
    };
    assert_eq!(
        command.origin,
        Origin {
            host: "paired-host".into(),
            principal: "paired-a".into(),
            package: fixture_origin.package.clone(),
        }
    );
    assert_eq!(command.connection, 34);
    assert_eq!(command.delivery, Some(delivered.clone()));
    let RemoteClientService::Command(scoped) = command.request else {
        panic!("expected a frozen command");
    };
    assert_eq!(scoped.bytes(), frozen.bytes());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    drop(command.commit);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "unhandled commands reject transport delivery"
    );

    let request = ClientRequest::Lookup {
        correlation: 7,
        package: fixture_origin.package.clone(),
        project: "garden".into(),
        operation: frozen.request().id,
    };
    let body = canonical::encode(&request).unwrap();
    mirror.client_up(make(
        "paired-b",
        Some(delivered),
        body.clone(),
        Commit::noop(),
    ));
    assert!(
        window.asked.try_recv().is_err(),
        "durable read bypassed the ephemeral path"
    );
    let forged = canonical::encode(&json!({
        "lookup": {
            "correlation": 7,
            "package": "layout",
            "project": "garden",
            "operation": frozen.request().id,
            "principal": "paired-a",
        }
    }))
    .unwrap();
    mirror.client_up(make("paired-b", None, forged, Commit::noop()));
    assert!(
        window.asked.try_recv().is_err(),
        "claimed identity survived decoding"
    );

    for pairing in ["paired-a", "paired-b"] {
        mirror.client_up(make(pairing, None, body.clone(), Commit::noop()));
        let Ask::ClientService(lookup) = window.asked.try_recv().unwrap()
        else {
            panic!("expected a trusted service lookup");
        };
        assert_eq!(lookup.origin.principal, pairing);
        let RemoteClientService::Lookup {
            correlation,
            project,
            operation,
        } = lookup.request
        else {
            panic!("expected a read-only status lookup");
        };
        assert_eq!(correlation, 7);
        assert_eq!(project, "garden");
        assert_eq!(operation, frozen.request().id);
    }
}

struct HeldAdmission {
    origin: Origin,
    operation: Frozen,
    decision: oneshot::Sender<Result<Submission, Error>>,
}

struct AdmissionPort(mpsc::UnboundedSender<HeldAdmission>);

impl ClientServices for AdmissionPort {
    fn read<'a>(
        &'a self,
        _: Origin,
        _: Read,
    ) -> HostFuture<'a, Result<Page, Error>> {
        Box::pin(async { Err(Error::Unavailable) })
    }

    fn submit<'a>(
        &'a self,
        origin: Origin,
        operation: Frozen,
    ) -> HostFuture<'a, Result<Submission, Error>> {
        Box::pin(async move {
            let (decision, pending) = oneshot::channel();
            self.0
                .send(HeldAdmission {
                    origin,
                    operation,
                    decision,
                })
                .map_err(|_| Error::Storage)?;
            pending.await.map_err(|_| Error::Storage)?
        })
    }

    fn status<'a>(
        &'a self,
        _: Origin,
        _: String,
        _: OperationId,
    ) -> HostFuture<'a, Result<Status, Error>> {
        Box::pin(async { Err(Error::Unavailable) })
    }
}

#[test]
fn client_remote_acceptance_waits_for_persistence_and_rejects_failed_admission()
{
    use std::sync::atomic::{AtomicUsize, Ordering};

    use heiko_ui_plugin::app::{ClientDelivery, Commit};

    use crate::mirror::{RemoteClientRequest, RemoteClientService};

    let (origin, pin) = fixture();
    let frozen = operation(&key(&origin, &pin), &pin, "mail");
    let (wants, mut held) = mpsc::unbounded_channel();
    let (_root, host) = with_port(Arc::new(AdmissionPort(wants)));
    let (tx, _rx) = mpsc::unbounded_channel();
    let driver = HostEventsTx {
        tx,
        host: Arc::downgrade(&host),
    };
    let submit = |number, operation| {
        let (saved, observed) = oneshot::channel();
        driver.client_request(RemoteClientRequest {
            origin: origin.clone(),
            connection: 22,
            delivery: Some(ClientDelivery {
                replica: "phone".into(),
                counter: number,
            }),
            request: RemoteClientService::Command(operation),
            commit: Commit::new(move |accepted| {
                let _ = saved.send(accepted);
            }),
            reply: Arc::new(|_, _| {
                Box::pin(async { panic!("admission is not a result feed") })
            }),
        });
        observed
    };
    host.runtime.block_on(async {
        let mut failed = submit(1, frozen.clone());
        let before = held.recv().await.unwrap();
        assert_eq!((&before.origin, &before.operation), (&origin, &frozen));
        assert!(matches!(
            failed.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        assert!(before.decision.send(Err(Error::Storage)).is_ok());
        assert!(!failed.await.unwrap());

        let mut accepted = submit(1, frozen.clone());
        let before = held.recv().await.unwrap();
        assert_eq!(before.operation.bytes(), frozen.bytes());
        assert!(matches!(
            accepted.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        let writes = Arc::new(AtomicUsize::new(0));
        let count = writes.clone();
        let result = applied(&frozen);
        let (complete, effect) = oneshot::channel::<()>();
        let (applied, observe) = oneshot::channel::<()>();
        let completion = Submission::Accepted(Box::pin(async move {
            effect.await.map_err(|_| Error::Storage)?;
            count.fetch_add(1, Ordering::SeqCst);
            let _ = applied.send(());
            Ok(result)
        }));
        assert!(before.decision.send(Ok(completion)).is_ok());
        assert!(accepted.await.unwrap());
        assert_eq!(
            writes.load(Ordering::SeqCst),
            0,
            "delivery acceptance is not a write"
        );
        complete.send(()).unwrap();
        observe.await.unwrap();
        assert_eq!(writes.load(Ordering::SeqCst), 1);

        let substitution = std::str::from_utf8(frozen.bytes())
            .unwrap()
            .replace("\"r-before\"", "\"other-base\"");
        let altered = Frozen::decode(substitution.as_bytes()).unwrap();
        assert_ne!(altered.hash(), frozen.hash());
        let conflict = submit(2, altered);
        assert!(
            held.recv()
                .await
                .unwrap()
                .decision
                .send(Err(Error::ChangedPayload))
                .is_ok()
        );
        assert!(!conflict.await.unwrap());

        let denial = submit(2, operation(&key(&origin, &pin), &pin, "invoice"));
        assert!(
            held.recv()
                .await
                .unwrap()
                .decision
                .send(Ok(Submission::Refused(Outcome::Denied)))
                .is_ok()
        );
        assert!(denial.await.unwrap(), "a durable refusal drains delivery");
        assert_eq!(writes.load(Ordering::SeqCst), 1);
    });
}

mod issue_service;

mod remote_lookup {
    use std::{path::Path, time::Duration};

    use heiko_crdt::dot::ReplicaId;
    use heiko_luau_plugins_host::{
        registry::{Registry as PluginRegistry, client_authority::Policy},
        runtime::{Files, PLUGIN, load},
    };
    use heiko_remote::{
        Address,
        ClientReplyTarget,
        Down,
        FeedCursor,
        Payload,
        Server,
        ServerConfig,
        ServerEvent,
        ServerHandle,
        SystemClock,
        client as sockets,
        wire::Up,
    };
    use heiko_ui_client::{
        bundle::bundle_digest,
        release::chunks::{
            ChunkAnswer,
            ChunkReply,
            ChunkRequest,
            MAX_CHUNK_BYTES,
        },
    };
    use heiko_ui_plugin::app::{
        App,
        ClientOrigin,
        ClientReplyError,
        ClientRequest,
        ClientStatus,
        ClientStatusReply,
        ClientUp,
        Commit,
    };

    use super::*;
    use crate::{
        mirror::{Mirror, MirrorReactor, MirrorTarget, Mirrored},
        workspace::Synced,
    };

    #[derive(Serialize, Deserialize)]
    struct Durable {
        host: String,
        owner: String,
        operation: OperationId,
        outcome: Outcome,
        domain_writes: usize,
        receipts: usize,
    }

    struct LookupStore(PathBuf);

    impl ClientServices for LookupStore {
        fn read<'a>(
            &'a self,
            _: Origin,
            _: Read,
        ) -> HostFuture<'a, Result<Page, Error>> {
            Box::pin(async { panic!("status must not query provider records") })
        }

        fn submit<'a>(
            &'a self,
            _: Origin,
            _: Frozen,
        ) -> HostFuture<'a, Result<Submission, Error>> {
            Box::pin(async { panic!("status must not dispatch a command") })
        }

        fn status<'a>(
            &'a self,
            origin: Origin,
            project: String,
            id: OperationId,
        ) -> HostFuture<'a, Result<Status, Error>> {
            Box::pin(async move {
                let store: Durable =
                    serde_json::from_slice(&std::fs::read(&self.0).unwrap())
                        .unwrap();
                Ok(
                    if (
                        origin.host,
                        origin.principal,
                        origin.package.as_str(),
                        project.as_str(),
                        id,
                    ) == (
                        store.host,
                        store.owner,
                        "layout",
                        "garden",
                        store.operation,
                    ) {
                        Status::Terminal {
                            version: 1,
                            outcome: store.outcome,
                        }
                    } else {
                        Status::NeedsReview
                    },
                )
            })
        }

        fn consume<'a>(
            &'a self,
            origin: Origin,
            project: String,
            id: OperationId,
            status: Status,
        ) -> HostFuture<'a, Result<bool, Error>> {
            Box::pin(async move {
                Ok(matches!(status, Status::Terminal { .. })
                    && self.status(origin, project, id).await? == status)
            })
        }
    }

    #[derive(Default)]
    struct Target(Synced);

    impl MirrorTarget for Target {
        fn synced(&self) -> &Synced {
            &self.0
        }
        fn apply_class_a(
            &mut self,
            _: Box<heiko_ui_state::class_a::ClassAState>,
        ) {
            panic!("status must not change CRDT state");
        }
    }

    struct Loopback {
        server: ServerHandle,
        address: Address,
        events: mpsc::UnboundedReceiver<ServerEvent>,
        reactor: MirrorReactor,
        carrier: Arc<Mirror>,
        window: Mirrored,
        target: Target,
    }

    impl Loopback {
        async fn start(path: &Path) -> Self {
            let (server, events) = Server::start(ServerConfig {
                listen: "127.0.0.1:0".parse().unwrap(),
                dir: path.to_owned(),
                host: "test host".into(),
                clock: Arc::new(SystemClock),
            })
            .await
            .unwrap();
            let address = Address {
                host: "127.0.0.1".into(),
                port: server.local_addr().port(),
            };
            let (carrier, window) = Mirror::new();
            Self {
                server,
                address,
                events,
                carrier,
                window,
                reactor: MirrorReactor::default(),
                target: Target::default(),
            }
        }

        async fn event(&mut self) -> ServerEvent {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let event = self.events.recv().await.unwrap();
                    if matches!(
                        event,
                        ServerEvent::NeedSnapshot { .. }
                            | ServerEvent::Up { .. }
                    ) {
                        return event;
                    }
                }
            })
            .await
            .unwrap()
        }

        async fn snapshot(&mut self, phone: &mut sockets::Connection) -> u64 {
            let ServerEvent::NeedSnapshot { conn, device } = self.event().await
            else {
                panic!("expected the cold snapshot");
            };
            assert_eq!(device.id, phone.device());
            let bodies: Vec<_> = self
                .reactor
                .snapshot(&self.target.0)
                .into_iter()
                .map(Payload::new)
                .collect();
            self.server.snapshot(conn, bodies.clone());
            let Down::Snapshot {
                seq,
                bodies: received,
            } = recv(phone).await
            else {
                panic!("expected only the public snapshot");
            };
            assert_eq!(received, bodies);
            seq
        }

        async fn pair(
            &mut self,
        ) -> (sockets::Connection, sockets::Credentials, ReplicaId, u64)
        {
            let replica = ReplicaId::random();
            let code = self.server.pairing_code(self.address.clone());
            let (mut phone, creds) = sockets::pair(
                &self.address,
                code.fingerprint,
                &code.secret,
                "phone",
                replica,
            )
            .await
            .unwrap();
            let seq = self.snapshot(&mut phone).await;
            (phone, creds, replica, seq)
        }

        async fn capture(
            &mut self,
            phone: &sockets::Connection,
            operation: OperationId,
            correlation: u64,
        ) -> (ClientReplyTarget, ClientOrigin, Vec<u8>) {
            self.capture_request(
                phone,
                ClientRequest::Lookup {
                    correlation,
                    package: PackageId::new("layout"),
                    project: "garden".into(),
                    operation,
                },
            )
            .await
        }

        async fn capture_request(
            &mut self,
            phone: &sockets::Connection,
            request: ClientRequest,
        ) -> (ClientReplyTarget, ClientOrigin, Vec<u8>) {
            let body = Payload::encode_wire(&request).unwrap();
            self.capture_payload(phone, body).await
        }

        async fn capture_payload(
            &mut self,
            phone: &sockets::Connection,
            body: Payload,
        ) -> (ClientReplyTarget, ClientOrigin, Vec<u8>) {
            phone
                .sender()
                .send(Up::Client {
                    id: None,
                    body: body.clone(),
                })
                .unwrap();
            let ServerEvent::Up {
                conn,
                dot: None,
                device,
                body: received,
                client: Some(target),
            } = self.event().await
            else {
                panic!("expected a negotiated status request");
            };
            assert_eq!(device.id, phone.device());
            assert_eq!(received, body);
            (
                target,
                ClientOrigin {
                    host: self.server.host_id().to_string(),
                    pairing: device.id,
                    connection: conn.0,
                },
                received.into_vec(),
            )
        }

        async fn dispatch(
            &mut self,
            driver: &HostEventsTx,
            captured: (ClientReplyTarget, ClientOrigin, Vec<u8>),
        ) -> Result<(), heiko_remote::ClientReplyError> {
            let (target, origin, body) = captured;
            let server = self.server.clone();
            let (answered, mut answer) = mpsc::unbounded_channel();
            self.carrier.client_up(ClientUp {
                origin,
                delivery: None,
                body,
                commit: Commit::noop(),
                reply: Arc::new(move |correlation, body| {
                    let server = server.clone();
                    let target = target.clone();
                    let answered = answered.clone();
                    Box::pin(async move {
                        let sent = server
                            .send_client_reply(
                                target,
                                correlation,
                                Payload::new(body),
                            )
                            .await;
                        let _ = answered.send(sent);
                        sent.map_err(|_| ClientReplyError::Unavailable)
                    })
                }),
            });
            let before = self.reactor.snapshot(&self.target.0);
            let (_, step) = self.reactor.handle_ask(
                self.window.asked.try_recv().unwrap(),
                &mut self.target,
            );
            assert!(step.feeds.is_empty() && step.events.is_empty());
            assert_eq!(self.reactor.snapshot(&self.target.0), before);
            driver.client_request(step.client_service.unwrap());
            tokio::time::timeout(Duration::from_secs(5), answer.recv())
                .await
                .unwrap()
                .unwrap()
        }
    }

    async fn recv(phone: &mut sockets::Connection) -> Down {
        tokio::time::timeout(Duration::from_secs(5), phone.recv())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
    }

    fn driver(host: &Arc<Host>) -> HostEventsTx {
        let (tx, _) = mpsc::unbounded_channel();
        HostEventsTx {
            tx,
            host: Arc::downgrade(host),
        }
    }

    fn socket_host(service: Port) -> (tempfile::TempDir, Arc<Host>) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (directory, host) = super::super::tests::test_host_on(runtime);
        let host = Arc::into_inner(host).unwrap().with_service(service);
        (directory, Arc::new(host))
    }

    struct ReleaseReader(PluginRegistry);

    impl ClientServices for ReleaseReader {
        fn release_chunk(
            &self,
            origin: Origin,
            request: ChunkRequest,
        ) -> HostFuture<'_, ChunkAnswer> {
            Box::pin(self.0.read_client_chunk(origin, request))
        }

        fn read(
            &self,
            _: Origin,
            _: Read,
        ) -> HostFuture<'_, Result<Page, Error>> {
            Box::pin(async { Err(Error::Unavailable) })
        }

        fn submit(
            &self,
            _: Origin,
            _: Frozen,
        ) -> HostFuture<'_, Result<Submission, Error>> {
            Box::pin(async { Err(Error::Unavailable) })
        }

        fn status(
            &self,
            _: Origin,
            _: String,
            _: OperationId,
        ) -> HostFuture<'_, Result<Status, Error>> {
            Box::pin(async { Err(Error::Unavailable) })
        }
    }

    async fn release_fixture(
        package: &str,
        marker: &str,
        repetitions: usize,
    ) -> heiko_luau_plugins_host::runtime::Loaded {
        let files = [
            ("heiko.toml".into(), format!("name = {package:?}\nversion = \"0.1.0\"\ndescription = \"Release fixture\"\n[client]\napi = 1\n").into_bytes()),
            ("src/plugin.luau".into(), b"return require(\"heiko\").plugin {}".to_vec()),
            ("src/client.luau".into(), format!(
                "--[=[{}]=]\nreturn require(\"heiko\").ui.root {{ id = \"window\", render = function(view, nav, body) return body end }}",
                marker.repeat(repetitions),
            ).into_bytes()),
        ];
        load(package, Files::from_paths(&files, PLUGIN).unwrap())
            .await
            .unwrap()
    }

    async fn receive_chunk(
        phone: &mut sockets::Connection,
        expected: u64,
        request: &ChunkRequest,
    ) -> ChunkAnswer {
        let Down::ClientReply { correlation, body } = recv(phone).await else {
            panic!("expected a private release range");
        };
        assert_eq!(correlation, expected);
        assert!(body.len() <= heiko_remote::wire::MAX_CLIENT_REPLY);
        let reply: ChunkReply = body.decode().unwrap();
        assert_eq!(&reply.request, request);
        if let ChunkAnswer::Ready { chunk } = &reply.answer {
            assert!(request.matches_chunk(chunk));
            assert!(chunk.bytes.len() <= MAX_CHUNK_BYTES as usize);
            assert!(
                !chunk
                    .bytes
                    .windows(UNRELATED_CANARY.len())
                    .any(|part| part == UNRELATED_CANARY.as_bytes())
            );
        }
        reply.answer
    }

    const UNRELATED_CANARY: &str =
        "this package belongs to a different advertised release";

    #[test]
    fn client_release_chunks_round_trip_through_the_connected_phone_driver() {
        use heiko_remote::outbox::{ClientScope, Outbox};
        use heiko_ui_state::remote;

        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let built_in = heiko_testing::block_on_io(async {
            vec![release_fixture("layout", "range fixture\n", 256).await]
        });
        let registry = PluginRegistry::at(
            root.join("plugins"),
            root.join("allowed.json"),
            || {},
        )
        .with_built_in(built_in);
        let (_host_dir, host) =
            socket_host(Arc::new(ReleaseReader(registry.clone())));
        let worker = driver(&host);

        heiko_testing::block_on_io(async {
            registry.load_built_in().await;
            let mut wire = Loopback::start(&root.join("wire")).await;
            let (raw, credentials, replica, _) = wire.pair().await;
            drop(raw);

            let scope = ClientScope::from(&credentials);
            let host_id = scope.host.to_string();
            let layout = PackageId::new("layout");
            let publisher = "publisher".to_owned();
            registry.set_client_service_policy(Policy {
                host: host_id.clone(),
                approved_clients: [
                    (publisher.clone(), layout.clone()),
                    (scope.pairing.clone(), layout.clone()),
                ]
                .into(),
                ..Policy::default()
            });
            let published = registry
                .publish_client(Origin {
                    host: host_id.clone(),
                    principal: publisher,
                    package: layout.clone(),
                })
                .await
                .unwrap();
            let notice = registry
                .client_release_notice(&host_id)
                .await
                .unwrap()
                .unwrap();
            wire.target
                .0
                .catalog
                .set_client_release(&host_id, Some(notice.clone()));
            let expected = std::fs::read(
                root.join("client-releases/archives")
                    .join(format!("{}.bundle", published.digest)),
            )
            .unwrap();

            let phone_dir = root.join("phone");
            remote::store(&phone_dir, Some(&credentials)).unwrap();
            let mut outbox = Outbox::with_replica(replica);
            outbox.bind_host(scope.host);
            outbox.bind_client_scope(&scope);
            outbox.store(&phone_dir).unwrap();
            let mut phone = remote::drive(remote::Platform {
                dir: phone_dir,
                name: "Release transfer".into(),
                scan: Arc::new(|| {
                    panic!("saved pairing must skip QR scanning")
                }),
            })
            .unwrap();
            let ServerEvent::NeedSnapshot { conn, device } = wire.event().await
            else {
                panic!("request for the paired phone's initial snapshot")
            };
            assert_eq!(device.id, scope.pairing);
            let snapshot = wire
                .reactor
                .snapshot(&wire.target.0)
                .into_iter()
                .map(Payload::new)
                .collect();
            wire.server.snapshot(conn, snapshot);
            tokio::time::timeout(Duration::from_secs(5), async {
                while let Some(out) = phone.updates_rx.recv().await {
                    if matches!(
                        out,
                        remote::RemoteOut::Host(
                            heiko_ui_state::update::HostUpdate::Snapshot(_)
                        )
                    ) {
                        return;
                    }
                }
                panic!(
                    "driver stopped before receiving its authenticated snapshot"
                );
            })
            .await
            .unwrap();

            let range = ChunkRequest {
                generation: published.generation,
                package: layout,
                digest: published.digest,
                offset: 17,
                length: 42,
            };
            let mut foreign = scope.clone();
            foreign.pairing = "another-pairing".into();
            assert_eq!(
                phone
                    .events_tx
                    .release_chunk(foreign, notice.clone(), range.clone())
                    .await,
                Err(remote::ReleaseChunkError::Disconnected)
            );

            let fetch = {
                let tx = phone.events_tx.clone();
                let notice = notice.clone();
                let range = range.clone();
                let scope = scope.clone();
                tokio::spawn(async move {
                    tx.release_chunk(scope, notice, range).await
                })
            };
            let ServerEvent::Up {
                conn: source,
                dot: None,
                device,
                body,
                client: Some(target),
            } = wire.event().await
            else {
                panic!("one ephemeral authenticated client frame")
            };
            assert_eq!(source, conn);
            assert_eq!(device.id, scope.pairing);
            let ClientRequest::ReleaseChunk {
                correlation,
                request,
            } = body.decode().unwrap()
            else {
                panic!("the phone must encode one release range")
            };
            assert_eq!(correlation >> 62, 1);
            assert_eq!(request, range);
            wire.dispatch(
                &worker,
                (
                    target,
                    ClientOrigin {
                        host: host_id,
                        pairing: device.id,
                        connection: source.0,
                    },
                    body.into_vec(),
                ),
            )
            .await
            .unwrap();
            let reply = fetch.await.unwrap().unwrap();
            assert_eq!(reply.request, range);
            let ChunkAnswer::Ready { chunk } = reply.answer else {
                panic!("verified range")
            };
            assert_eq!(chunk.offset, range.offset);
            assert_eq!(chunk.total, expected.len() as u64);
            assert_eq!(
                chunk.bytes,
                expected[range.checked_range(chunk.total).unwrap()]
            );
            assert!(Outbox::load(&root.join("phone")).is_empty());
            phone.handle.stop();
        });
    }

    #[test]
    fn client_release_chunks_follow_the_authenticated_socket_and_immutable_archive()
     {
        let root = tempfile::tempdir().unwrap();
        let built_in = heiko_testing::block_on_io(async {
            vec![
                release_fixture(
                    "layout",
                    "present in the published bytes\n",
                    5000,
                )
                .await,
                release_fixture("private", UNRELATED_CANARY, 5).await,
            ]
        });
        let registry = PluginRegistry::at(
            root.path().join("plugins"),
            root.path().join("allowed.json"),
            || {},
        )
        .with_built_in(built_in);
        let (_host_dir, host) =
            socket_host(Arc::new(ReleaseReader(registry.clone())));
        let worker = driver(&host);

        heiko_testing::block_on_io(async {
            registry.load_built_in().await;
            let transport = root.path().join("wire");
            let mut wire = Loopback::start(&transport).await;
            let (mut a, a_creds, _, cursor) = wire.pair().await;
            let (mut b, b_creds, _, _) = wire.pair().await;
            let host_id = wire.server.host_id().to_string();
            let layout = PackageId::new("layout");
            let private = PackageId::new("private");
            let owner = "publisher".to_owned();
            let policy = |b_allowed: bool| Policy {
                host: host_id.clone(),
                approved_clients: [
                    Some((owner.clone(), layout.clone())),
                    Some((owner.clone(), private.clone())),
                    Some((a_creds.device.clone(), layout.clone())),
                    b_allowed.then(|| (b_creds.device.clone(), layout.clone())),
                ]
                .into_iter()
                .flatten()
                .collect(),
                ..Policy::default()
            };
            let origin = |package| Origin {
                host: host_id.clone(),
                principal: owner.clone(),
                package,
            };
            registry.set_client_service_policy(policy(true));
            let hidden = registry
                .publish_client(origin(private.clone()))
                .await
                .unwrap();
            let released = registry
                .publish_client(origin(layout.clone()))
                .await
                .unwrap();
            wire.target.0.catalog.set_client_release(
                &host_id,
                registry.client_release_notice(&host_id).await.unwrap(),
            );
            let archive_path = root
                .path()
                .join("client-releases/archives")
                .join(format!("{}.bundle", released.digest));
            let archive = std::fs::read(&archive_path).unwrap();
            assert!(archive.len() > (MAX_CHUNK_BYTES * 2) as usize);
            let request = |offset: u64, length| ChunkRequest {
                generation: released.generation,
                package: released.package.clone(),
                digest: released.digest.clone(),
                offset,
                length,
            };
            let frame = |correlation, request| ClientRequest::ReleaseChunk {
                correlation,
                request,
            };
            let ranges: Vec<_> = (0..released.bytes)
                .step_by(MAX_CHUNK_BYTES as usize)
                .map(|offset| {
                    request(
                        offset,
                        (released.bytes - offset)
                            .min(u64::from(MAX_CHUNK_BYTES))
                            as u32,
                    )
                })
                .collect();
            let mut copies = [vec![0; archive.len()], vec![0; archive.len()]];
            for (i, range) in
                ranges.iter().rev().chain(ranges.last()).enumerate()
            {
                let ca = 12 + i as u64;
                let cb = 30 + i as u64;
                let held_a =
                    wire.capture_request(&a, frame(ca, range.clone())).await;
                let held_b =
                    wire.capture_request(&b, frame(cb, range.clone())).await;
                wire.dispatch(&worker, held_b).await.unwrap();
                wire.dispatch(&worker, held_a).await.unwrap();
                let ChunkAnswer::Ready { chunk: first } =
                    receive_chunk(&mut a, ca, range).await
                else {
                    panic!("authorized first device");
                };
                let ChunkAnswer::Ready { chunk: second } =
                    receive_chunk(&mut b, cb, range).await
                else {
                    panic!("authorized second device");
                };
                assert_eq!(first.total, released.bytes);
                assert_eq!(first, second);
                let start = range.offset as usize;
                copies[0][start..start + first.bytes.len()]
                    .copy_from_slice(&first.bytes);
                copies[1][start..start + second.bytes.len()]
                    .copy_from_slice(&second.bytes);
                if i == 0 {
                    std::fs::write(&archive_path, UNRELATED_CANARY).unwrap();
                }
            }
            for bytes in copies {
                assert_eq!(bundle_digest(&bytes), released.digest);
                assert_eq!(bytes, archive);
            }
            std::fs::write(&archive_path, &archive).unwrap();

            let unseen = ChunkRequest {
                generation: hidden.generation,
                package: hidden.package,
                digest: hidden.digest,
                offset: 0,
                length: 10,
            };
            for (i, (invalid, expected)) in [
                (unseen, ChunkAnswer::Unavailable),
                (request(u64::MAX, 2), ChunkAnswer::Invalid),
                (request(0, 0), ChunkAnswer::Invalid),
                (request(0, MAX_CHUNK_BYTES + 1), ChunkAnswer::Invalid),
                (request(released.bytes, 1), ChunkAnswer::Invalid),
            ]
            .into_iter()
            .enumerate()
            {
                let correlation = 50 + i as u64;
                let captured = wire
                    .capture_request(&a, frame(correlation, invalid.clone()))
                    .await;
                wire.dispatch(&worker, captured).await.unwrap();
                assert_eq!(
                    receive_chunk(&mut a, correlation, &invalid).await,
                    expected
                );
            }

            registry.set_client_service_policy(policy(false));
            let valid = request(0, 16);
            let captured =
                wire.capture_request(&b, frame(60, valid.clone())).await;
            wire.dispatch(&worker, captured).await.unwrap();
            assert_eq!(
                receive_chunk(&mut b, 60, &valid).await,
                ChunkAnswer::Denied
            );
            let late = wire.capture_request(&b, frame(61, valid.clone())).await;
            assert!(wire.server.revoke(b.device()).await.unwrap());
            let (mut replacement, _, _, _) = wire.pair().await;
            assert!(wire.dispatch(&worker, late).await.is_err());

            let marker = Payload::from(b"public feed marker".to_vec());
            wire.server.broadcast(marker.clone());
            let public = Down::Message {
                seq: cursor + 1,
                body: marker,
            };
            assert_eq!(recv(&mut a).await, public);
            assert_eq!(recv(&mut replacement).await, public);
            for body in wire.reactor.snapshot(&wire.target.0) {
                assert!(
                    !body
                        .windows(UNRELATED_CANARY.len())
                        .any(|part| part == UNRELATED_CANARY.as_bytes())
                );
            }
            let closed = tokio::time::timeout(Duration::from_secs(5), b.recv())
                .await
                .unwrap();
            assert!(matches!(closed, Ok(None) | Err(_)));
        });
    }

    async fn answer(
        phone: &mut sockets::Connection,
        expected: u64,
    ) -> ClientStatusReply {
        let Down::ClientReply { correlation, body } = recv(phone).await else {
            panic!("expected private status reply");
        };
        assert_eq!(correlation, expected);
        body.decode().unwrap()
    }

    #[test]
    fn client_remote_lookup_reopens_without_reinvoking_the_operation() {
        let root = tempfile::tempdir().unwrap();
        let private = root.path().join("receipts.json");
        let (origin, pin) = fixture();
        let frozen =
            operation(&key(&origin, &pin), &pin, "private-resource-canary");
        let id = frozen.request().id;
        let result = applied(&frozen);
        let expected = ClientStatusReply {
            operation: id,
            project: "garden".into(),
            answer: ClientStatus::Report {
                status: Status::Terminal {
                    version: 1,
                    outcome: result.clone(),
                },
            },
        };
        let (_host_dir, host) =
            socket_host(Arc::new(LookupStore(private.clone())));
        let first = driver(&host);
        let (_new_dir, new_host) =
            socket_host(Arc::new(LookupStore(private.clone())));
        let reopened = driver(&new_host);
        heiko_testing::block_on_io(async {
            let mut wire = Loopback::start(root.path()).await;
            let (mut a, mut a_creds, a_replica, cursor) = wire.pair().await;
            let (mut b, _, _, _) = wire.pair().await;
            let stored = Durable {
                host: wire.server.host_id().to_string(),
                owner: a_creds.device.clone(),
                operation: id,
                outcome: result,
                domain_writes: 1,
                receipts: 1,
            };
            let bytes = serde_json::to_vec(&stored).unwrap();
            std::fs::write(&private, &bytes).unwrap();

            let request = wire.capture(&a, id, 1).await;
            wire.dispatch(&first, request).await.unwrap();
            assert_eq!(answer(&mut a, 1).await, expected);
            let unauthorized = wire.capture(&b, id, 1).await;
            wire.dispatch(&first, unauthorized).await.unwrap();
            let other = answer(&mut b, 1).await;
            assert_eq!(
                other.answer,
                ClientStatus::Report {
                    status: Status::NeedsReview
                }
            );
            assert!(
                !serde_json::to_string(&other)
                    .unwrap()
                    .contains("private-resource-canary")
            );

            let marker = Payload::from(b"public feed marker".to_vec());
            wire.server.broadcast(marker.clone());
            let shared = Down::Message {
                seq: cursor + 1,
                body: marker.clone(),
            };
            assert_eq!(recv(&mut a).await, shared);
            assert_eq!(recv(&mut b).await, shared);
            let delayed = wire.capture(&a, id, 2).await;
            let old = a.cursor(cursor);
            drop(a);
            tokio::time::timeout(Duration::from_secs(5), async {
                while wire
                    .server
                    .client_reply_target(
                        heiko_remote::ConnId::new(delayed.1.connection),
                        &delayed.1.pairing,
                    )
                    .await
                    .is_ok()
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            a = sockets::resume(&a_creds, a_replica, Some(old))
                .await
                .unwrap();
            assert!(a.resumed());
            assert_eq!(recv(&mut a).await, shared);
            assert_eq!(
                wire.dispatch(&first, delayed).await,
                Err(heiko_remote::ClientReplyError::Unavailable)
            );
            let request = wire.capture(&a, id, 3).await;
            wire.dispatch(&first, request).await.unwrap();
            assert_eq!(answer(&mut a, 3).await, expected);

            let lost = FeedCursor {
                feed: ReplicaId::random(),
                seq: cursor,
            };
            drop(a);
            a = sockets::resume(&a_creds, a_replica, Some(lost))
                .await
                .unwrap();
            assert!(!a.resumed());
            wire.snapshot(&mut a).await;
            let request = wire.capture(&a, id, 4).await;
            wire.dispatch(&first, request).await.unwrap();
            assert_eq!(answer(&mut a, 4).await, expected);

            wire.server.stop();
            drop(a);
            drop(b);
            drop(wire);
            assert_eq!(std::fs::read(&private).unwrap(), bytes);
            let mut restarted = Loopback::start(root.path()).await;
            a_creds.address = restarted.address.clone();
            let mut connected = sockets::resume(&a_creds, a_replica, Some(old))
                .await
                .unwrap();
            assert!(!connected.resumed());
            restarted.snapshot(&mut connected).await;
            let request = restarted.capture(&connected, id, 5).await;
            restarted.dispatch(&reopened, request).await.unwrap();
            assert_eq!(answer(&mut connected, 5).await, expected);
            let revoked = restarted.capture(&connected, id, 6).await;
            assert!(restarted.server.revoke(&a_creds.device).await.unwrap());
            assert_eq!(
                restarted.dispatch(&reopened, revoked).await,
                Err(heiko_remote::ClientReplyError::Unavailable)
            );
            assert_eq!(
                std::fs::read(&private).unwrap(),
                bytes,
                "lookup changed the domain or ledger"
            );
        });
    }

    #[test]
    fn client_receipt_retention_consumes_only_on_the_authenticated_pairing() {
        use heiko_ui_client::remote::ClientConsumedReply;

        let root = tempfile::tempdir().unwrap();
        let private = root.path().join("receipts.json");
        let (origin, pin) = fixture();
        let frozen = operation(&key(&origin, &pin), &pin, "private");
        let id = frozen.request().id;
        let result = applied(&frozen);
        let (_host_dir, host) =
            socket_host(Arc::new(LookupStore(private.clone())));
        let driver = driver(&host);
        heiko_testing::block_on_io(async {
            let mut wire = Loopback::start(root.path()).await;
            let (mut owner, creds, _, _) = wire.pair().await;
            let (mut stranger, _, _, _) = wire.pair().await;
            let persisted = Durable {
                host: wire.server.host_id().to_string(),
                owner: creds.device,
                operation: id,
                outcome: result.clone(),
                domain_writes: 1,
                receipts: 1,
            };
            std::fs::write(&private, serde_json::to_vec(&persisted).unwrap())
                .unwrap();
            for expected in [false, true, true] {
                let phone = if expected { &mut owner } else { &mut stranger };
                let consume = ClientRequest::Consume {
                    correlation: 8,
                    package: PackageId::new("layout"),
                    project: "garden".into(),
                    operation: id,
                    status: Status::Terminal {
                        version: 1,
                        outcome: result.clone(),
                    },
                };
                let request = wire.capture_request(phone, consume).await;
                wire.dispatch(&driver, request).await.unwrap();
                let Down::ClientReply { correlation, body } = recv(phone).await
                else {
                    panic!("expected a private confirmation");
                };
                assert_eq!(correlation, 8);
                let reply: ClientConsumedReply = body.decode().unwrap();
                assert_eq!(
                    reply,
                    ClientConsumedReply {
                        operation: id,
                        project: "garden".into(),
                        consumed: expected
                    }
                );
            }
        });
    }
    struct ReadPort {
        allowed: Mutex<Option<Origin>>,
        pin: PublicPin,
        calls: Mutex<Vec<(Origin, Read)>>,
    }

    impl ClientServices for ReadPort {
        fn read<'a>(
            &'a self,
            origin: Origin,
            call: Read,
        ) -> HostFuture<'a, Result<Page, Error>> {
            Box::pin(async move {
                self.calls
                    .lock()
                    .unwrap()
                    .push((origin.clone(), call.clone()));
                if self.allowed.lock().unwrap().as_ref() != Some(&origin) {
                    return Err(Error::Denied);
                }
                if call.pin != self.pin {
                    return Err(Error::Unavailable);
                }
                if call
                    .cursor
                    .as_ref()
                    .is_some_and(|cursor| cursor.token == "expired")
                {
                    return Err(Error::RefreshRequired);
                }
                let (field, rows) = match call.project.as_str() {
                    "garden" => {
                        let field = if call.cursor.is_some() {
                            "private-second-row"
                        } else {
                            "private-read-canary"
                        };
                        (field, true)
                    }
                    "empty" => ("unused", false),
                    "overflow" => return Err(Error::Overflow { limit: 50 }),
                    _ => return Err(Error::Unavailable),
                };
                let mut key = key(&origin, &call.pin);
                key.scope.project = call.project;
                key.cursor = call.cursor;
                let snapshot = Revision::new("snapshot-before");
                let next = (key.cursor.is_none() && rows).then(|| {
                    heiko_ui_client::read::Cursor {
                        scope: key.scope.clone(),
                        snapshot: snapshot.clone(),
                        token: "after-first-row".into(),
                    }
                });
                Page::validate(
                    key,
                    RawPage {
                        snapshot,
                        rows: rows
                            .then(|| RawRecord {
                                id: RecordId::new(field),
                                revision: Revision::new("record-revision"),
                                fields: BTreeMap::from([(
                                    "done".into(),
                                    json!(false),
                                )]),
                            })
                            .into_iter()
                            .collect(),
                        next,
                    },
                    &call.pin.queries[&call.method],
                    &call.pin.row,
                )
                .map_err(|_| Error::Invalid)
            })
        }

        fn submit<'a>(
            &'a self,
            _: Origin,
            _: Frozen,
        ) -> HostFuture<'a, Result<Submission, Error>> {
            Box::pin(async { panic!("reads must never invoke a command") })
        }

        fn status<'a>(
            &'a self,
            _: Origin,
            _: String,
            _: OperationId,
        ) -> HostFuture<'a, Result<Status, Error>> {
            Box::pin(async { panic!("reads must never access receipts") })
        }
    }

    #[test]
    fn client_remote_read_is_bounded_and_private_to_the_authenticated_connection()
     {
        use heiko_ui_client::remote::{
            ClientCursor,
            ClientQuery,
            ClientReadReply,
            ClientReadStatus,
        };

        let root = tempfile::tempdir().unwrap();
        let (origin, pin) = fixture();
        let service = Arc::new(ReadPort {
            allowed: Mutex::new(None),
            pin: pin.clone(),
            calls: Mutex::new(Vec::new()),
        });
        let (_host_directory, host) = socket_host(service.clone());
        let driver = driver(&host);
        heiko_testing::block_on_io(async {
            let mut wire = Loopback::start(root.path()).await;
            let (mut owner, creds, replica, seq) = wire.pair().await;
            let (mut stranger, stranger_creds, _, _) = wire.pair().await;
            let origin = Origin {
                host: wire.server.host_id().to_string(),
                principal: creds.device.clone(),
                ..origin
            };
            *service.allowed.lock().unwrap() = Some(origin.clone());
            let query = ClientQuery {
                project: "garden".into(),
                method: "list".into(),
                pin: pin.clone(),
                limit: 50,
                cursor: None,
                arguments: BTreeMap::new(),
            };
            let request =
                |correlation, query: &ClientQuery| ClientRequest::Read {
                    correlation,
                    package: origin.package.clone(),
                    query: query.clone(),
                };
            async fn read_answer(
                phone: &mut sockets::Connection,
                expected: u64,
            ) -> ClientReadStatus {
                let Down::ClientReply { correlation, body } = recv(phone).await
                else {
                    panic!("expected a private read")
                };
                assert_eq!(correlation, expected);
                body.decode::<ClientReadReply>().unwrap().answer
            }

            let authorized =
                wire.capture_request(&owner, request(1, &query)).await;
            wire.dispatch(&driver, authorized).await.unwrap();
            let ClientReadStatus::Ready { page } =
                read_answer(&mut owner, 1).await
            else {
                panic!("missing authorized page")
            };
            assert_eq!(page.rows.len(), 1);
            assert_eq!(page.rows[0].id.as_str(), "private-read-canary");
            let continuation = ClientCursor {
                schema: pin.fingerprint.clone(),
                cursor: page.next.unwrap(),
            };
            let denied =
                wire.capture_request(&stranger, request(1, &query)).await;
            wire.dispatch(&driver, denied).await.unwrap();
            assert_eq!(
                read_answer(&mut stranger, 1).await,
                ClientReadStatus::Denied
            );
            assert_eq!(service.calls.lock().unwrap().len(), 2);
            assert_eq!(
                service.calls.lock().unwrap()[1].0.principal,
                stranger_creds.device
            );

            for (project, expected) in [
                ("unavailable", ClientReadStatus::Unavailable),
                (
                    "empty",
                    ClientReadStatus::Ready {
                        page: RawPage {
                            snapshot: Revision::new("snapshot-before"),
                            rows: vec![],
                            next: None,
                        },
                    },
                ),
                ("overflow", ClientReadStatus::Overflow { limit: 50 }),
            ] {
                let read = ClientQuery {
                    project: project.into(),
                    ..query.clone()
                };
                let captured =
                    wire.capture_request(&owner, request(2, &read)).await;
                wire.dispatch(&driver, captured).await.unwrap();
                assert_eq!(read_answer(&mut owner, 2).await, expected);
            }
            let continued = ClientQuery {
                cursor: Some(continuation),
                ..query.clone()
            };
            let captured =
                wire.capture_request(&owner, request(3, &continued)).await;
            wire.dispatch(&driver, captured).await.unwrap();
            let ClientReadStatus::Ready { page } =
                read_answer(&mut owner, 3).await
            else {
                panic!("missing second page");
            };
            assert_eq!(page.rows[0].id.as_str(), "private-second-row");
            assert!(page.next.is_none());
            let mut expired = continued.clone();
            expired.cursor.as_mut().unwrap().cursor.token = "expired".into();
            let captured =
                wire.capture_request(&owner, request(8, &expired)).await;
            wire.dispatch(&driver, captured).await.unwrap();
            assert_eq!(
                read_answer(&mut owner, 8).await,
                ClientReadStatus::RefreshRequired
            );
            let calls = service.calls.lock().unwrap().len();
            assert_eq!(calls, 7);
            for invalid in [
                ClientQuery {
                    project: "other-project".into(),
                    ..continued.clone()
                },
                ClientQuery {
                    pin: read_pin("another", 1).1,
                    ..continued.clone()
                },
                ClientQuery {
                    pin: read_pin("tracker", 2).1,
                    ..continued.clone()
                },
                ClientQuery {
                    limit: 51,
                    ..query.clone()
                },
                ClientQuery {
                    method: "unknown".into(),
                    ..query.clone()
                },
            ] {
                let captured =
                    wire.capture_request(&owner, request(4, &invalid)).await;
                wire.dispatch(&driver, captured).await.unwrap();
                assert_eq!(
                    read_answer(&mut owner, 4).await,
                    ClientReadStatus::Invalid
                );
            }
            let captured = wire
                .capture_request(&stranger, request(5, &continued))
                .await;
            wire.dispatch(&driver, captured).await.unwrap();
            assert_eq!(
                read_answer(&mut stranger, 5).await,
                ClientReadStatus::Invalid
            );

            let mut spoofed = serde_json::to_value(request(6, &query)).unwrap();
            spoofed["read"]["principal"] = json!(origin.principal);
            let (_, sender, body) = wire
                .capture_payload(
                    &stranger,
                    Payload::encode_wire(&spoofed).unwrap(),
                )
                .await;
            wire.carrier.client_up(ClientUp {
                origin: sender,
                delivery: None,
                body,
                commit: Commit::noop(),
                reply: Arc::new(|_, _| {
                    Box::pin(async { panic!("spoofed payload was routed") })
                }),
            });
            assert!(wire.window.asked.try_recv().is_err());
            assert_eq!(service.calls.lock().unwrap().len(), calls);

            // Keep an authorized result unread at disconnect. It must not
            // appear in the resumed feed or in the other phone's feed.
            let lost = wire.capture_request(&owner, request(7, &query)).await;
            wire.dispatch(&driver, lost).await.unwrap();
            let resume = owner.cursor(seq);
            drop(owner);
            let marker = Payload::new(b"after-private-read".to_vec());
            wire.server.broadcast(marker.clone());
            let public = Down::Message {
                seq: seq + 1,
                body: marker,
            };
            assert_eq!(recv(&mut stranger).await, public);
            owner = sockets::resume(&creds, replica, Some(resume))
                .await
                .unwrap();
            assert!(owner.resumed());
            assert_eq!(recv(&mut owner).await, public);

            let about_to_revoke =
                wire.capture_request(&owner, request(8, &query)).await;
            assert!(wire.server.revoke(&creds.device).await.unwrap());
            assert_eq!(
                wire.dispatch(&driver, about_to_revoke).await,
                Err(heiko_remote::ClientReplyError::Unavailable)
            );
            assert_eq!(service.calls.lock().unwrap().len(), calls + 2);
            assert!(
                tokio::time::timeout(
                    Duration::from_millis(40),
                    stranger.recv()
                )
                .await
                .is_err()
            );
        });
    }
}
