//! The receipt and its domain write cross separate persistence boundaries.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use hegel::{TestCase, generators as gs};
use heiko_luau_plugins_host::{
    packages,
    registry::{
        Registry,
        client_authority::{Grant, Operation, Policy},
    },
    runtime::{self, Loaded},
    store::{Fuse, Stores},
};
use heiko_phones::{Act, Phones};
use heiko_remote::{
    Credentials,
    Down,
    Payload,
    ReplicaId,
    Up,
    client,
    outbox::{ClientScope, Outbox},
};
use heiko_ui::mirror::{
    Mirror,
    MirrorReactor,
    MirrorStep,
    MirrorTarget,
    Mirrored,
    RemoteClientRequest,
    RemoteClientService,
};
use heiko_ui_client::{
    PackageId,
    RecordId,
    RecordRef,
    Revision,
    activation::Proposal,
    imports::ServiceImport,
    operation::{Frozen, OperationId, Outcome, Status, SubmittedFields},
    read::QueryScope,
    remote::{ClientStatus, ClientStatusReply},
    resolve::{PublicPin, PublishedService, Resolution, resolve},
};
use heiko_ui_plugin::{ProjectCtx, client_services::Origin};
use heiko_ui_state::{
    class_a::ClassAState,
    client_operations::{Observation, Rejection, State, Target},
    remote::{DriverCommand, From, MachineEvent, MachineStep, RemoteMachine},
    workspace::Synced,
};
use serde_json::json;

const PROJECT: &str = "garden";
const PROVIDER: &str = "garden-records";
const SERVICE: &str = "garden-records.tasks";
const LAYOUT: &str = "layout";
const WAIT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Default)]
struct Schedule {
    flip: bool,
    same_row: bool,
    duplicate: bool,
    forget_reply: bool,
    retry_phone_save: bool,
    reopen_phone: bool,
    crash: bool,
    write_cut: Option<i64>,
    revoke: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    None,
    SkipEffect,
    RepeatEffect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Effect {
    Applied,
    Conflict,
    Denied,
}

#[derive(Debug)]
struct Oracle {
    row_writer: [Option<usize>; 2],
    admitted: [Option<Effect>; 2],
    outcomes: [Option<Effect>; 2],
}

impl Oracle {
    fn new() -> Self {
        Self {
            row_writer: [None; 2],
            admitted: [None; 2],
            outcomes: [None; 2],
        }
    }

    fn admit(&mut self, phone: usize, denied: bool) {
        assert!(self.admitted[phone].is_none());
        self.admitted[phone] = Some(if denied {
            Effect::Denied
        } else {
            Effect::Applied
        });
    }

    fn execute(&mut self, phone: usize, row: usize, authorized: bool) {
        let admission =
            self.admitted[phone].expect("oracle has durable admission");
        assert!(self.outcomes[phone].is_none());
        self.outcomes[phone] =
            Some(if admission == Effect::Denied || !authorized {
                Effect::Denied
            } else if self.row_writer[row].is_some() {
                Effect::Conflict
            } else {
                self.row_writer[row] = Some(phone);
                Effect::Applied
            });
    }

    fn compare(
        &self,
        writes: usize,
        rows: &[serde_json::Value; 2],
        observed: &[Option<State>; 2],
        hidden: Option<usize>,
    ) -> Result<(), String> {
        let expected_writes = self.row_writer.iter().flatten().count();
        if writes != expected_writes {
            return Err(format!(
                "expected {expected_writes} domain writes, observed {writes}"
            ));
        }
        for (row, writer) in rows.iter().zip(self.row_writer) {
            if row["done"] != writer.is_some()
                || (row["revision"] == "base") == writer.is_some()
            {
                return Err(format!("incorrect committed row state: {row}"));
            }
        }
        for (phone, result) in self.outcomes.iter().enumerate() {
            let accepted = if Some(phone) == hidden {
                observed[phone] == Some(State::NeedsReview)
            } else {
                match (result, &observed[phone]) {
                    (
                        Some(Effect::Applied),
                        Some(State::Complete(resource)),
                    ) => {
                        let row = rows.iter().find(|row| {
                            row["id"] == resource.record.id.as_str()
                        });
                        resource.provider.as_str() == PROVIDER
                            && resource.service == SERVICE
                            && resource.project == PROJECT
                            && row.is_some_and(|row| {
                                row["revision"]
                                    == resource.record.revision.as_str()
                            })
                    }
                    (
                        Some(Effect::Conflict),
                        Some(State::Conflict(Some(resource))),
                    ) => rows.iter().any(|row| {
                        row["id"] == resource.record.id.as_str()
                            && row["revision"]
                                == resource.record.revision.as_str()
                    }),
                    (
                        Some(Effect::Denied),
                        Some(State::Rejected(Rejection::Denied)),
                    ) => true,
                    _ => false,
                }
            };
            if !accepted {
                return Err(format!(
                    "phone {phone} expected {result:?}, observed {:?}",
                    observed[phone]
                ));
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct PublicState(Synced);
impl MirrorTarget for PublicState {
    fn synced(&self) -> &Synced {
        &self.0
    }
    fn apply_class_a(&mut self, _: Box<ClassAState>) {
        panic!("private operations do not change public sync");
    }
}

struct Bridge {
    phones: Phones,
    mirror: Mirrored,
    reactor: MirrorReactor,
    public: PublicState,
}

impl Bridge {
    async fn start(dir: PathBuf) -> Self {
        let (app, mirror) = Mirror::new();
        let phones = Phones::open(dir, app, Arc::new(|| {})).await;
        phones
            .act(Act::Listen {
                ip: "127.0.0.1".into(),
                port: 0,
            })
            .await;
        phones.act(Act::Allow { allow: true }).await;
        tokio::time::timeout(WAIT, async {
            while phones.listening().is_none() {
                assert!(phones.error().is_none(), "{:?}", phones.error());
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("Phones bridge started");
        Self {
            phones,
            mirror,
            reactor: MirrorReactor::new(),
            public: PublicState::default(),
        }
    }

    async fn next(&mut self) -> MirrorStep {
        let (_, step) = tokio::time::timeout(
            WAIT,
            self.reactor
                .dispatch_next(&mut self.mirror, &mut self.public),
        )
        .await
        .expect("live bridge request")
        .expect("mirror channel");
        assert!(step.feeds.is_empty() && step.events.is_empty());
        step
    }

    async fn snapshot(&mut self, socket: &mut client::Connection) {
        loop {
            if let Some((send, bodies)) = self.next().await.snapshot {
                send(bodies);
                assert!(matches!(down(socket).await, Down::Snapshot { .. }));
                return;
            }
        }
    }

    async fn pair(
        &mut self,
        index: usize,
    ) -> (client::Connection, Credentials, ReplicaId) {
        self.phones.act(Act::ShowCode).await;
        let code = self.phones.code().expect("bridged pairing code");
        let replica = ReplicaId::from_bytes([10 + index as u8; 16]);
        let (mut socket, credentials) = client::pair(
            &code.address,
            code.fingerprint,
            &code.secret,
            "checklist",
            replica,
        )
        .await
        .expect("real pairing");
        self.snapshot(&mut socket).await;
        (socket, credentials, replica)
    }

    async fn receive(&mut self) -> RemoteClientRequest {
        loop {
            let before = self.reactor.snapshot(&self.public.0);
            if let Some(request) = self.next().await.client_service {
                assert_eq!(self.reactor.snapshot(&self.public.0), before);
                return request;
            }
        }
    }
}

async fn down(socket: &mut client::Connection) -> Down {
    tokio::time::timeout(WAIT, socket.recv())
        .await
        .expect("private transport reply")
        .expect("receive")
        .expect("connection open")
}

struct Phone {
    socket: Option<client::Connection>,
    credentials: Credentials,
    replica: ReplicaId,
    machine: RemoteMachine,
    root: PathBuf,
    connection: u64,
    lookups: Vec<Up>,
    lookup_timer: Option<MachineEvent>,
    acknowledged: Option<u64>,
}

impl Phone {
    fn start(
        socket: client::Connection,
        credentials: Credentials,
        replica: ReplicaId,
        root: PathBuf,
    ) -> Self {
        let (machine, initial) = RemoteMachine::boot(
            "checklist".into(),
            Some(credentials.clone()),
            Outbox::with_replica(replica),
            None,
        );
        let mut phone = Self {
            socket: Some(socket),
            credentials,
            replica,
            machine,
            root,
            connection: 1,
            lookups: Vec::new(),
            lookup_timer: None,
            acknowledged: None,
        };
        assert!(phone.drain(initial, false).is_empty());
        phone.engage();
        phone
    }

    fn origin(&self) -> Origin {
        Origin {
            host: self.credentials.host_id.to_string(),
            principal: self.credentials.device.clone(),
            package: PackageId::new(LAYOUT),
        }
    }

    fn engage(&mut self) {
        let socket = self.socket.as_ref().expect("connected phone");
        let services = socket.client_services();
        let up = self.machine.handle(MachineEvent::SessionConnected {
            from: From::Session(self.machine.session_gen()),
            conn_id: self.connection,
            executed: socket.executed().clone(),
        });
        assert!(self.drain(up, false).is_empty());
        let hello = self.machine.handle(MachineEvent::SessionCapabilities {
            conn_id: self.connection,
            services,
        });
        assert!(self.drain(hello, false).is_empty());
    }

    fn send(&self, up: Up) {
        self.socket
            .as_ref()
            .expect("connected phone")
            .sender()
            .send(up)
            .unwrap();
    }

    async fn receive(&mut self) -> Down {
        down(self.socket.as_mut().expect("connected phone")).await
    }

    fn drain(&mut self, mut step: MachineStep, mut fail_save: bool) -> Vec<Up> {
        let mut durable = Vec::new();
        loop {
            let mut save = None;
            let mut retry = None;
            for command in step.commands {
                match command {
                    DriverCommand::SaveOutbox { save: id, snapshot } => {
                        save = Some((id, snapshot));
                    }
                    DriverCommand::WaitSaveRetry { generation, .. } => {
                        retry = Some(generation);
                    }
                    DriverCommand::SendUps { ups, .. } => {
                        durable.extend(ups.into_iter().filter(|up| {
                            matches!(up, Up::Client { id: Some(_), .. })
                        }))
                    }
                    DriverCommand::SendEphemeral { up, .. } => {
                        self.lookups.push(up)
                    }
                    DriverCommand::WaitClientLookup {
                        conn_id, token, ..
                    } => {
                        self.lookup_timer =
                            Some(MachineEvent::ClientLookupReady {
                                conn_id,
                                token,
                            });
                    }
                    _ => {}
                }
            }
            if let Some((save, snapshot)) = save {
                let result = if fail_save {
                    fail_save = false;
                    assert!(
                        durable.is_empty(),
                        "command escaped before the outbox save"
                    );
                    Err("scripted phone storage failure".into())
                } else {
                    snapshot
                        .store(&self.root)
                        .map_err(|error| error.to_string())
                };
                step = self
                    .machine
                    .handle(MachineEvent::OutboxSaved { save, result });
            } else if let Some(generation) = retry {
                assert!(durable.is_empty(), "command escaped the failed save");
                step = self
                    .machine
                    .handle(MachineEvent::OutboxRetryReady { generation });
            } else {
                return durable;
            }
        }
    }

    fn submit(&mut self, operation: Frozen, fail_save: bool) -> Up {
        let step = self.machine.handle(MachineEvent::ClientSubmit {
            scope: ClientScope::from(&self.credentials),
            package: PackageId::new(LAYOUT),
            operation,
        });
        let mut ready = self.drain(step, fail_save);
        assert_eq!(
            ready.len(),
            1,
            "a persisted submission has an exact uplink"
        );
        ready.pop().unwrap()
    }

    async fn acknowledge(&mut self, id: u64, operation: OperationId) {
        let ack = self.receive().await;
        assert_eq!(ack, Down::Ack { up: id });
        self.acknowledged = Some(id);
        let step = self.machine.handle(MachineEvent::SessionDown {
            from: From::Session(self.machine.session_gen()),
            cursor: None,
            down: ack,
        });
        assert!(self.drain(step, false).is_empty());
        assert_eq!(
            self.machine.client_operation_state(operation),
            Some(&State::Waiting)
        );
    }

    async fn reopen(&mut self, bridge: &mut Bridge) {
        drop(self.socket.take());
        let disconnected =
            self.machine.handle(MachineEvent::SessionDisconnected {
                from: From::Session(self.machine.session_gen()),
            });
        assert!(self.drain(disconnected, false).is_empty());
        let mut new = client::resume(&self.credentials, self.replica, None)
            .await
            .expect("paired reconnect");
        bridge.snapshot(&mut new).await;
        self.socket = Some(new);
        self.connection += 1;
        self.lookups.clear();
        self.lookup_timer = None;
        let snapshot =
            Outbox::load_existing(&self.root).expect("durable phone state");
        let (machine, initial) = RemoteMachine::boot(
            "checklist".into(),
            Some(self.credentials.clone()),
            snapshot,
            None,
        );
        self.machine = machine;
        assert!(self.drain(initial, false).is_empty());
        self.engage();
    }

    async fn status(
        &mut self,
        bridge: &mut Bridge,
        registry: &Registry,
        id: OperationId,
        lose: bool,
    ) -> Status {
        let lookup = self.lookups.remove(0);
        self.send(lookup);
        let request = bridge.receive().await;
        assert_eq!(request.origin, self.origin());
        assert!(request.delivery.is_none());
        let RemoteClientService::Lookup {
            correlation,
            project,
            operation,
        } = request.request
        else {
            panic!("expected an ephemeral receipt lookup");
        };
        assert_eq!(operation, id);
        assert_eq!(project, PROJECT);
        let status = registry
            .records_operation_status(&request.origin, &project, operation)
            .await
            .unwrap();
        let body = Payload::encode_wire(&ClientStatusReply {
            operation,
            project,
            answer: ClientStatus::Report {
                status: status.clone(),
            },
        })
        .unwrap();
        (request.reply)(correlation, body.into_vec()).await.unwrap();
        let (actual, body) = loop {
            match self.receive().await {
                Down::ClientReply { correlation, body } => {
                    break (correlation, body);
                }
                Down::Ack { up } if self.acknowledged == Some(up) => {}
                other => panic!("private receipt expected, received {other:?}"),
            }
        };
        assert_eq!(actual, correlation);
        if lose {
            let timer = self
                .lookup_timer
                .take()
                .expect("lookup retries without its answer");
            let step = self.machine.handle(timer);
            assert!(self.drain(step, false).is_empty());
            assert_eq!(
                self.machine.client_operation_state(id),
                Some(&State::Waiting)
            );
        } else {
            let step = self.machine.handle(MachineEvent::ClientReply {
                conn_id: self.connection,
                correlation,
                body,
            });
            assert!(self.drain(step, false).is_empty());
        }
        status
    }
}

struct Provider {
    loaded: Loaded,
    pin: PublicPin,
    root: PathBuf,
    writes: Arc<AtomicUsize>,
    origins: [Origin; 2],
}

impl Provider {
    async fn load(root: PathBuf, origins: [Origin; 2]) -> Self {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../heiko-demo/tests/fixtures/client-checklist/provider");
        let loaded = runtime::load(PROVIDER, packages::read(&path).unwrap())
            .await
            .expect("two-row checklist provider");
        let schema = loaded.services["tasks"].schema.clone();
        let published = PublishedService {
            provider: PackageId::new(PROVIDER),
            name: SERVICE.into(),
            schema: schema.clone(),
        };
        let resolution = resolve(
            &PackageId::new(LAYOUT),
            &[],
            &[published],
            &BTreeMap::new(),
            [(
                "tasks".into(),
                ServiceImport {
                    service: SERVICE.into(),
                    version: schema.version,
                    queries: ["list".into()].into(),
                    commands: ["finish".into()].into(),
                    optional: false,
                },
            )],
            &BTreeMap::new(),
        )
        .unwrap();
        let Resolution::Available(import) = &resolution["tasks"] else {
            panic!("native checklist pin")
        };
        Self {
            loaded,
            pin: import.public.clone(),
            root,
            writes: Arc::new(AtomicUsize::new(0)),
            origins,
        }
    }

    fn policy(&self, denied: Option<usize>) -> Policy {
        Policy {
            host: self.origins[0].host.clone(),
            projects: self
                .origins
                .iter()
                .map(|origin| {
                    (origin.principal.clone(), [PROJECT.into()].into())
                })
                .collect(),
            approved_clients: self
                .origins
                .iter()
                .map(|origin| {
                    (origin.principal.clone(), origin.package.clone())
                })
                .collect(),
            selected_providers: [(SERVICE.into(), PackageId::new(PROVIDER))]
                .into(),
            grants: self
                .origins
                .iter()
                .enumerate()
                .filter(|(index, _)| Some(*index) != denied)
                .map(|(_, origin)| Grant {
                    principal: origin.principal.clone(),
                    caller: origin.package.clone(),
                    project: PROJECT.into(),
                    provider: PackageId::new(PROVIDER),
                    service: SERVICE.into(),
                    operation: Operation::Command("finish".into()),
                })
                .collect::<BTreeSet<_>>(),
        }
    }

    async fn open(&self, fuse: Arc<Fuse>) -> Registry {
        let writes = self.writes.clone();
        let stores = Stores::at(self.root.join("db"))
            .with_fuse(fuse)
            .with_changed(Arc::new(move || {
                writes.fetch_add(1, Ordering::SeqCst);
            }));
        let registry = Registry::at(
            self.root.join("plugins"),
            self.root.join("allowed.json"),
            || {},
        )
        .with_stores(Arc::new(stores))
        .with_built_in(vec![self.loaded.clone()]);
        registry.load_built_in().await;
        registry.lists_projects(&[ProjectCtx {
            id: PROJECT.into(),
            name: "Garden".into(),
            repos: Vec::new(),
        }]);
        registry.set_client_service_policy(self.policy(None));
        registry
    }

    async fn seed(&self, registry: &Registry) {
        let store = registry.stores().of(PROVIDER, PROJECT).await.unwrap();
        let mut rows = store.session().await;
        for id in ["one", "two"] {
            rows.put(
                &format!("test-record/{id}"),
                json!({"id":id,"title":id,"revision":"base","done":false}),
            );
        }
        rows.commit().await.unwrap();
        self.writes.store(0, Ordering::SeqCst);
    }

    async fn rows(&self, registry: &Registry) -> [serde_json::Value; 2] {
        let store = registry.stores().of(PROVIDER, PROJECT).await.unwrap();
        let rows = store.session().await;
        [
            rows.get("test-record/one").await.unwrap().unwrap(),
            rows.get("test-record/two").await.unwrap().unwrap(),
        ]
    }

    fn frozen(&self, phone: usize, row: usize, revision: &str) -> Frozen {
        let origin = &self.origins[phone];
        Frozen::submit(
            OperationId::new(),
            &Proposal {
                scope: QueryScope {
                    host: origin.host.clone(),
                    principal: origin.principal.clone(),
                    provider: PackageId::new(PROVIDER),
                    service: SERVICE.into(),
                    project: PROJECT.into(),
                    version: self.pin.version,
                    query: "list".into(),
                    arguments: BTreeMap::new(),
                },
                pin: self.pin.clone(),
                command: "finish".into(),
                record: RecordRef {
                    id: RecordId::new(["one", "two"][row]),
                    revision: Revision::new(revision),
                },
                arguments: BTreeMap::new(),
            },
            &SubmittedFields::new(),
        )
        .unwrap()
    }
}

fn effect(outcome: &Outcome) -> Effect {
    match outcome {
        Outcome::Applied { .. } => Effect::Applied,
        Outcome::Conflict { .. } => Effect::Conflict,
        Outcome::Denied => Effect::Denied,
        other => panic!("unexpected outcome {other:?}"),
    }
}

async fn run(schedule: Schedule, fault: Fault) -> Result<[Effect; 2], String> {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let mut bridge = Bridge::start(root.join("bridge")).await;
    let (one, one_credentials, one_replica) = bridge.pair(0).await;
    let (two, two_credentials, two_replica) = bridge.pair(1).await;
    let mut devices = [
        Phone::start(one, one_credentials, one_replica, root.join("one")),
        Phone::start(two, two_credentials, two_replica, root.join("two")),
    ];
    let provider = Provider::load(
        root.join("provider"),
        devices.each_ref().map(Phone::origin),
    )
    .await;
    let mut registry = provider.open(Fuse::never()).await;
    provider.seed(&registry).await;
    let mut oracle = Oracle::new();
    let row = [0, usize::from(!schedule.same_row)];
    let operations = [
        provider.frozen(0, row[0], "base"),
        provider.frozen(1, row[1], "base"),
    ];
    let order = if schedule.flip { [1, 0] } else { [0, 1] };
    let [first, second] = order;

    // Queue both requests first. The test controls the transport order
    // independently of UI submission and disk completion.
    let mut ups = Vec::new();
    for (phone, operation) in operations.iter().enumerate() {
        ups.push(devices[phone].submit(
            operation.clone(),
            schedule.retry_phone_save && phone == first,
        ));
    }
    for index in order {
        let phone = &mut devices[index];
        let operation = operations[index].request().id;
        let uplink = ups[index].clone();
        phone.send(uplink.clone());
        if schedule.duplicate {
            phone.send(uplink.clone());
        }
        let request = bridge.receive().await;
        assert_eq!(request.origin, provider.origins[index]);
        let delivery = request.delivery.as_ref().expect("durable command");
        assert_eq!(delivery.replica, phone.replica.to_string());
        assert_eq!(Some(delivery.counter), uplink.id());
        let RemoteClientService::Command(frozen) = request.request else {
            panic!("bridge decoded a command")
        };
        assert_eq!(frozen, operations[index]);
        let denied_before = index == second && schedule.revoke == 2;
        registry.set_client_service_policy(
            provider.policy(denied_before.then_some(index)),
        );
        let disposition = registry
            .reserve_records_operation(&request.origin, &frozen)
            .await
            .unwrap();
        oracle.admit(index, denied_before);
        assert_eq!(
            disposition,
            if denied_before {
                Outcome::Denied
            } else {
                Outcome::Accepted
            }
        );
        // ACK crosses the actual bridge after reserving the durable operation.
        request.commit.confirm();
        phone.acknowledge(delivery.counter, operation).await;

        if index == first && schedule.reopen_phone {
            phone.reopen(&mut bridge).await;
            assert_eq!(
                phone.machine.client_operation_state(operation),
                Some(&State::Waiting)
            );
        }
        if index == first && (schedule.crash || schedule.write_cut.is_some()) {
            drop(registry);
            if let Some(cut) = schedule.write_cut {
                let interrupted = provider.open(Fuse::after(cut)).await;
                let outcome = interrupted
                    .execute_records_operation(
                        &provider.origins[index],
                        operation,
                    )
                    .await;
                assert_eq!(outcome.is_ok(), cut >= 3, "write cut {cut}");
                assert_eq!(
                    provider.writes.load(Ordering::SeqCst),
                    usize::from(cut >= 3)
                );
                if cut < 3 {
                    assert_eq!(
                        provider.rows(&interrupted).await[row[index]]["revision"],
                        "base"
                    );
                }
                drop(interrupted);
            }
            registry = provider.open(Fuse::never()).await;
        }

        let denied_after = index == second && schedule.revoke == 1;
        registry.set_client_service_policy(
            provider.policy(denied_after.then_some(index)),
        );
        oracle.execute(index, row[index], !(denied_before || denied_after));
        if fault != Fault::SkipEffect || index != first {
            if index == first && schedule.crash {
                registry.recover_records_operations().await.unwrap();
            }
            let outcome = registry
                .execute_records_operation(&provider.origins[index], operation)
                .await
                .unwrap()
                .expect("durable reservation");
            if fault == Fault::None {
                assert_eq!(Some(effect(&outcome)), oracle.outcomes[index]);
            }
        }
        if fault == Fault::RepeatEffect && index == first {
            let rows = provider.rows(&registry).await;
            let revision = rows[row[index]]["revision"].as_str().unwrap();
            let repeated = provider.frozen(index, row[index], revision);
            assert_eq!(
                registry
                    .reserve_records_operation(
                        &provider.origins[index],
                        &repeated
                    )
                    .await
                    .unwrap(),
                Outcome::Accepted
            );
            assert!(matches!(
                registry
                    .execute_records_operation(
                        &provider.origins[index],
                        repeated.request().id
                    )
                    .await
                    .unwrap(),
                Some(Outcome::Applied { .. })
            ));
        }
    }

    let hidden = (schedule.revoke == 3).then_some(second);
    registry.set_client_service_policy(provider.policy(hidden));
    let mut observed = [None, None];
    for index in order.into_iter().rev() {
        let phone = &mut devices[index];
        let id = operations[index].request().id;
        if schedule.forget_reply && index == first {
            let status = phone.status(&mut bridge, &registry, id, true).await;
            assert!(matches!(status, Status::Terminal { .. }));
        }
        let received = phone.status(&mut bridge, &registry, id, false).await;
        if Some(index) == hidden {
            assert_eq!(received, Status::NeedsReview);
        } else if fault == Fault::None {
            let Status::Terminal { outcome, .. } = &received else {
                panic!("terminal receipt after fair recovery")
            };
            assert_eq!(Some(effect(outcome)), oracle.outcomes[index]);
        }
        if let Status::Terminal {
            outcome: Outcome::Applied { resource },
            ..
        } = received
        {
            assert!(matches!(
                phone.machine.client_operation_state(id),
                Some(State::AppliedAwaitingRefresh(_))
            ));
            let row = provider.rows(&registry).await[row[index]].clone();
            let observed_read = Observation {
                origin: provider.origins[index].clone(),
                target: Target {
                    provider: PackageId::new(PROVIDER),
                    service: SERVICE.into(),
                    project: PROJECT.into(),
                    record: resource.record.id,
                },
                revision: Some(Revision::new(
                    row["revision"].as_str().unwrap(),
                )),
                verified_after: None,
            };
            let step = phone
                .machine
                .handle(MachineEvent::ClientObserved(observed_read));
            assert!(phone.drain(step, false).is_empty());
        }
        observed[index] = phone.machine.client_operation_state(id).cloned();
        assert!(
            phone
                .machine
                .client_operation_state(operations[1 - index].request().id)
                .is_none()
        );
    }

    assert!(
        oracle.admitted.contains(&Some(Effect::Applied)),
        "vacuous trace"
    );
    let rows = provider.rows(&registry).await;
    let writes = provider.writes.load(Ordering::SeqCst);
    oracle.compare(writes, &rows, &observed, hidden)?;
    Ok(oracle.outcomes.map(Option::unwrap))
}

#[hegel::test(test_cases = 32)]
fn client_sync_effect_model_generated_trace(tc: TestCase) {
    let enabled = || gs::booleans();
    let schedule = Schedule {
        flip: tc.draw(enabled()),
        same_row: tc.draw(enabled()),
        duplicate: tc.draw(enabled()),
        forget_reply: tc.draw(enabled()),
        retry_phone_save: tc.draw(enabled()),
        reopen_phone: tc.draw(enabled()),
        crash: tc.draw(enabled()),
        write_cut: tc.draw(gs::optional(
            gs::integers::<i64>().min_value(0).max_value(3),
        )),
        revoke: tc.draw(gs::integers::<u8>().max_value(3)),
    };
    heiko_testing::block_on_io(run(schedule, Fault::None))
        .unwrap_or_else(|error| panic!("trace {schedule:?}: {error}"));
}

#[test]
fn client_sync_effect_model_ack_then_crash_and_negative_controls() {
    heiko_testing::block_on_io(async {
        for (schedule, expected) in [
            (
                Schedule {
                    crash: true,
                    duplicate: true,
                    reopen_phone: true,
                    ..Schedule::default()
                },
                [Effect::Applied, Effect::Applied],
            ),
            (
                Schedule {
                    same_row: true,
                    forget_reply: true,
                    write_cut: Some(0),
                    ..Schedule::default()
                },
                [Effect::Applied, Effect::Conflict],
            ),
            (
                Schedule {
                    revoke: 1,
                    retry_phone_save: true,
                    ..Schedule::default()
                },
                [Effect::Applied, Effect::Denied],
            ),
            (
                Schedule {
                    revoke: 2,
                    ..Schedule::default()
                },
                [Effect::Applied, Effect::Denied],
            ),
            (
                Schedule {
                    revoke: 3,
                    ..Schedule::default()
                },
                [Effect::Applied, Effect::Applied],
            ),
        ] {
            assert_eq!(
                run(schedule, Fault::None).await.unwrap(),
                expected,
                "{schedule:?}"
            );
        }
        for (fault, mismatch) in [
            (Fault::SkipEffect, "observed 1"),
            (Fault::RepeatEffect, "observed 3"),
        ] {
            let error = run(Schedule::default(), fault).await.expect_err(
                "real domain write counts must reject this mutation",
            );
            assert!(error.contains(mismatch), "{error}");
        }
    });
}
