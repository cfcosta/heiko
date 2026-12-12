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

fn fixture() -> (Origin, PublicPin) {
    let contract = ServiceContract::parse_json(
        r#"{"tasks":{"version":1,"scope":"project","row":{"done":"boolean"},"queries":{"list":{"returns":"rows","limit":50}},"commands":{"finish":{"target":"row","returns":"row"}}}}"#,
    ).unwrap();
    let schema = contract.0["tasks"].clone();
    let provider = PackageId::new("tracker");
    let name = "tracker.tasks".to_owned();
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
}

impl ClientServices for Controlled {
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
fn client_local_driver_correlates_reverse_answers_and_refreshes_the_window() {
    let (origin, pin) = fixture();
    let key = key(&origin, &pin);
    let one = operation(&key, &pin, "mail");
    let two = operation(&key, &pin, "invoice");
    let (tx, mut captured) = mpsc::unbounded_channel();
    let port = Arc::new(Controlled {
        captured: tx,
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
