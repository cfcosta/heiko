//! Toolkit-free phone remote state machine ([`machine`]) and Tokio channel
//! driver ([`driver`]).

mod client_chunk;
mod client_lookup;
mod client_read;
pub mod driver;
pub mod machine;

pub use client_chunk::Error as ReleaseChunkError;
pub use client_read::{
    Input as ClientReadInput,
    Notice as ClientReadNotice,
    Selection as ClientReadSelection,
};

pub use self::{
    driver::{
        CREDENTIALS_FILE,
        Platform,
        RemoteChannels,
        RemoteEventsTx,
        RemoteHandle,
        drive,
        load,
        store,
        store_async,
    },
    machine::{
        DriverCommand,
        From,
        MachineEvent,
        MachineStep,
        OutboxDurability,
        PairedSession,
        PairingState,
        RemoteMachine,
        RemoteOut,
        SaveId,
        SessionFailure,
        SessionState,
        TRIES,
        computer_of,
        decode_down,
        failure_message,
        newest_pending,
        persists_replica,
        reconnect_failure_message,
        retry_backoff,
        to_computer,
        updates,
    },
};

#[cfg(test)]
mod tests {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };

    use heiko_remote::{
        Credentials,
        DotContext,
        Fingerprint,
        ReplicaId,
        outbox::Outbox,
    };

    use super::{driver::OutboxWriter, *};
    use crate::{WorkspaceEvent, pairing::PairRequest, phones::PhoneUp};

    /// What a session the phone replaced says, as when it paired with
    /// another computer, is dropped: that it was revoked would forget the
    /// new pairing. So is what a pairing attempt it cancelled or replaced
    /// was about to say.
    #[test]
    fn news_from_a_session_or_pairing_gone_is_dropped() {
        let creds_a = Credentials {
            version: 1,
            host_id: ReplicaId::from_bytes([1; 16]),
            host: "desk-a".into(),
            address: "127.0.0.1:7443".parse().unwrap(),
            fingerprint: Fingerprint([1; 32]),
            device: "d".repeat(22),
            token: "t".repeat(43),
        };
        let creds_b = Credentials {
            host_id: ReplicaId::from_bytes([2; 16]),
            host: "desk-b".into(),
            ..creds_a.clone()
        };
        let (mut machine, _) = RemoteMachine::boot(
            "phone".into(),
            Some(creds_a),
            Outbox::with_replica(ReplicaId::from_bytes([9; 16])),
            None,
        );
        let old_session = From::Session(machine.session_gen());

        // Start a typed pairing attempt (`probe`), then replace it with a QR
        // scan, then cancel the scan.
        machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
            PairRequest::Typed {
                address: "127.0.0.1:7443".parse().unwrap(),
                secret: heiko_remote::PairingSecret::typed("K7QM-2XPA")
                    .unwrap(),
            },
        )));
        let probe = From::Pairing(machine.pairing_gen());
        machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
            PairRequest::Scan,
        )));
        let scan = From::Pairing(machine.pairing_gen());
        assert!(
            machine
                .handle(MachineEvent::ProbeFinished {
                    from: probe,
                    result: Ok(Fingerprint([7; 32])),
                })
                .is_empty(),
            "the replaced attempt"
        );
        machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
            PairRequest::Cancel,
        )));
        assert!(
            machine
                .handle(MachineEvent::ScanFinished {
                    from: scan,
                    result: Ok(None),
                })
                .is_empty(),
            "the cancelled attempt"
        );

        // Now complete pairing with `desk-b` (replacing `old_session`), and
        // confirm a late `Revoked` from `old_session` produces zero effects
        // and leaves `desk-b` paired.
        machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
            PairRequest::Typed {
                address: creds_b.address.clone(),
                secret: heiko_remote::PairingSecret::typed("K7QM-2XPA")
                    .unwrap(),
            },
        )));
        let p2 = From::Pairing(machine.pairing_gen());
        machine.handle(MachineEvent::ProbeFinished {
            from: p2,
            result: Ok(creds_b.fingerprint),
        });
        machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
            PairRequest::Trust(creds_b.fingerprint),
        )));
        let p3 = From::Pairing(machine.pairing_gen());
        machine.handle(MachineEvent::PairFinished {
            from: p3,
            result: Ok(PairedSession {
                credentials: creds_b.clone(),
                conn_id: 42,
                executed: DotContext::new(),
                store_error: None,
            }),
        });
        let stale = machine.handle(MachineEvent::SessionConnectFailed {
            from: old_session,
            failure: SessionFailure::Revoked,
        });
        assert!(stale.is_empty(), "the replaced session");
        assert_eq!(machine.credentials(), Some(&creds_b));
    }

    /// What a reader sees while the phone writes its credentials over and
    /// over is what a kill at that moment leaves: always whole.
    #[test]
    fn credentials_are_never_seen_half_written() {
        let dir = tempfile::tempdir().unwrap();
        let credentials = Credentials {
            version: 1,
            host_id: ReplicaId::from_bytes([3; 16]),
            host: "desk".into(),
            address: "127.0.0.1:7443".parse().unwrap(),
            fingerprint: Fingerprint([7; 32]),
            device: "d".repeat(22),
            token: "t".repeat(43),
        };
        store(dir.path(), Some(&credentials)).unwrap();
        let writing = Arc::new(AtomicBool::new(true));
        let writer = {
            let (dir, writing) = (dir.path().to_owned(), writing.clone());
            let credentials = credentials.clone();
            std::thread::spawn(move || {
                while writing.load(Ordering::SeqCst) {
                    store(&dir, Some(&credentials)).unwrap();
                }
            })
        };
        let torn = (0..2_000)
            .filter(|_| load(dir.path()).as_ref() != Some(&credentials))
            .count();
        writing.store(false, Ordering::SeqCst);
        writer.join().unwrap();
        assert_eq!(torn, 0, "a reader saw credentials half-written");
    }

    type SaveReports = std::sync::mpsc::Receiver<(SaveId, Result<(), String>)>;

    fn report_channel() -> (driver::SaveReport, SaveReports) {
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        let report: driver::SaveReport = Arc::new(move |save, result| {
            let _ = tx.lock().unwrap().send((save, result));
        });
        (report, rx)
    }

    /// Real-filesystem contract of the writer half of
    /// [`DriverCommand::SaveOutbox`]: it reports a save only once the
    /// snapshot is on disk, reports a failed write as `Err` with nothing
    /// written, and reports a queued burst as its newest save.
    #[test]
    fn outbox_writer_reports_saves_only_once_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let (gate_tx, gate_rx) =
            std::sync::mpsc::channel::<std::io::Result<()>>();
        let gate_rx = Arc::new(std::sync::Mutex::new(gate_rx));
        let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
        let save_dir = dir.path().to_owned();
        let (report, reports) = report_channel();
        let mut writer = OutboxWriter::start_with_store(
            &runtime,
            move |latest| {
                let gate_rx = Arc::clone(&gate_rx);
                let started_tx = started_tx.clone();
                let save_dir = save_dir.clone();
                async move {
                    let _ = started_tx.send(());
                    let verdict = tokio::task::spawn_blocking(move || {
                        gate_rx.lock().unwrap().recv().unwrap()
                    })
                    .await
                    .unwrap();
                    verdict?;
                    latest.store_async(&save_dir).await
                }
            },
            report,
        );

        let mut outbox = Outbox::with_replica(ReplicaId::from_bytes([11; 16]));
        outbox.push(heiko_remote::Payload::encode_wire(&"one").unwrap());
        writer.save(SaveId(1), outbox.clone());
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(
            reports.recv_timeout(Duration::from_millis(50)).is_err(),
            "no report while the write is still running"
        );
        assert!(Outbox::load_existing(dir.path()).is_none());

        // Queue two saves behind the running one, then let all writes run.
        outbox.push(heiko_remote::Payload::encode_wire(&"two").unwrap());
        writer.save(SaveId(2), outbox.clone());
        outbox.push(heiko_remote::Payload::encode_wire(&"three").unwrap());
        writer.save(SaveId(3), outbox.clone());
        gate_tx
            .send(Err(std::io::Error::other("disk full")))
            .unwrap();
        let (save, result) =
            reports.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(save, SaveId(1));
        assert!(result.is_err(), "a failed write reports Err");
        assert!(Outbox::load_existing(dir.path()).is_none());

        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        gate_tx.send(Ok(())).unwrap();
        let (save, result) =
            reports.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(save, SaveId(3), "a coalesced burst reports its newest");
        assert_eq!(result, Ok(()));
        assert_eq!(Outbox::load_existing(dir.path()), Some(outbox));
        writer.flush();
    }

    fn paired_credentials() -> Credentials {
        Credentials {
            version: 1,
            host_id: ReplicaId::from_bytes([1; 16]),
            host: "desk".into(),
            address: "127.0.0.1:7443".parse().unwrap(),
            fingerprint: Fingerprint([2; 32]),
            device: "d".repeat(22),
            token: "t".repeat(43),
        }
    }

    /// A machine booted with credentials and connected on `conn_id`.
    fn connected_machine(conn_id: u64) -> RemoteMachine {
        let (mut machine, _) = RemoteMachine::boot(
            "phone".into(),
            Some(paired_credentials()),
            Outbox::with_replica(ReplicaId::from_bytes([9; 16])),
            None,
        );
        let from = From::Session(machine.session_gen());
        machine.handle(MachineEvent::SessionConnected {
            from,
            conn_id,
            executed: DotContext::new(),
        });
        machine
    }

    fn edit(machine: &mut RemoteMachine, n: u64) -> MachineStep {
        machine.handle(MachineEvent::SendUp(PhoneUp::Name(format!("edit-{n}"))))
    }

    fn saves(step: &MachineStep) -> Vec<(SaveId, Outbox)> {
        step.commands
            .iter()
            .filter_map(|c| match c {
                DriverCommand::SaveOutbox { save, snapshot } => {
                    Some((*save, snapshot.clone()))
                }
                _ => None,
            })
            .collect()
    }

    fn sent(step: &MachineStep) -> Vec<(u64, u64)> {
        step.commands
            .iter()
            .filter_map(|c| match c {
                DriverCommand::SendUps { conn_id, ups } => Some(
                    ups.iter()
                        .filter_map(heiko_remote::Up::id)
                        .map(|id| (*conn_id, id))
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            })
            .flatten()
            .collect()
    }

    mod client_send_tests {
        use std::collections::BTreeMap;

        use heiko_remote::{Up, outbox::ClientScope, wire::ClientServices};
        use heiko_ui_client::{
            PackageId,
            RecordId,
            RecordRef,
            Revision,
            activation::Proposal,
            contract::ServiceContract,
            imports::ServiceImport,
            operation::{Frozen, OperationId, SubmittedFields},
            read::QueryScope,
            remote::ClientRequest,
            resolve::{PublishedService, Resolution, resolve},
        };

        use super::*;

        fn frozen(target: &str, queue: bool) -> Frozen {
            frozen_from(target, queue, "fixture")
        }

        fn frozen_from(target: &str, queue: bool, provider: &str) -> Frozen {
            let offline = if queue { "queue" } else { "online_only" };
            let literal = r#"{"tasks":{"version":1,"scope":"project","row":{"done":"boolean"},"queries":{"list":{"returns":"rows","limit":20}},"commands":{"finish":{"target":"row","returns":"row","offline":"@policy"}}}}"#;
            let contract = ServiceContract::parse_json(
                &literal.replace("@policy", offline),
            )
            .unwrap();
            let schema = contract.0["tasks"].clone();
            let service = PublishedService {
                provider: PackageId::new(provider),
                name: format!("{provider}.tasks"),
                schema,
            };
            let needs = ServiceImport {
                service: service.name.clone(),
                version: service.schema.version,
                queries: ["list".into()].into(),
                commands: ["finish".into()].into(),
                optional: false,
            };
            let imports = resolve(
                &PackageId::new("layout"),
                &[],
                &[service],
                &BTreeMap::new(),
                [("tasks".into(), needs)],
                &BTreeMap::new(),
            )
            .unwrap();
            let Resolution::Available(service) = &imports["tasks"] else {
                panic!("expected the task service");
            };
            let proposal = Proposal {
                scope: QueryScope {
                    host: "desk".into(),
                    principal: "phone".into(),
                    project: "garden".into(),
                    provider: service.provider.clone(),
                    service: service.name.clone(),
                    version: service.version,
                    query: "list".into(),
                    arguments: BTreeMap::new(),
                },
                pin: service.public.clone(),
                command: "finish".into(),
                record: RecordRef {
                    id: RecordId::new(target),
                    revision: Revision::new("9007199254740993"),
                },
                arguments: BTreeMap::new(),
            };
            Frozen::submit(
                OperationId::new(),
                &proposal,
                &SubmittedFields::new(),
            )
            .unwrap()
        }

        fn submit(
            machine: &mut RemoteMachine,
            operation: &Frozen,
        ) -> MachineStep {
            machine.handle(MachineEvent::ClientSubmit {
                scope: ClientScope::from(
                    machine.credentials().expect("paired fixture"),
                ),
                package: PackageId::new("layout"),
                operation: operation.clone(),
            })
        }

        fn session(machine: &mut RemoteMachine, conn_id: u64) -> MachineStep {
            machine.handle(MachineEvent::SessionConnected {
                from: From::Session(machine.session_gen()),
                conn_id,
                executed: DotContext::new(),
            })
        }

        fn capability(
            machine: &mut RemoteMachine,
            conn_id: u64,
            services: Option<ClientServices>,
        ) -> MachineStep {
            machine
                .handle(MachineEvent::SessionCapabilities { conn_id, services })
        }

        fn disconnect(machine: &mut RemoteMachine) {
            let from = From::Session(machine.session_gen());
            machine.handle(MachineEvent::SessionDisconnected { from });
            machine.handle(MachineEvent::SessionRetryReady { from });
        }

        fn wire(step: &MachineStep) -> Vec<&Up> {
            step.commands
                .iter()
                .filter_map(|command| match command {
                    DriverCommand::SendUps { ups, .. } => Some(ups),
                    _ => None,
                })
                .flatten()
                .collect()
        }

        fn client_bytes(frame: &Up) -> (u64, Vec<u8>) {
            let Up::Client {
                id: Some(delivery),
                body,
            } = frame
            else {
                panic!("expected negotiated delivery");
            };
            let ClientRequest::Command { package, frozen } =
                body.decode::<ClientRequest>().unwrap()
            else {
                panic!("expected a client service command");
            };
            assert_eq!(package, PackageId::new("layout"));
            assert_eq!(
                Frozen::decode(&frozen)
                    .unwrap()
                    .request()
                    .target
                    .revision
                    .as_str(),
                "9007199254740993"
            );
            (*delivery, frozen)
        }

        #[test]
        fn client_phone_send_waits_for_the_latest_atomic_save_and_fresh_capability()
         {
            let credentials = paired_credentials();
            let (mut machine, _) = RemoteMachine::boot(
                "phone".into(),
                Some(credentials.clone()),
                Outbox::with_replica(ReplicaId::from_bytes([9; 16])),
                None,
            );
            let first = frozen("first-row", true);
            let second = frozen("selected-later", true);
            let online = frozen("online-only", false);
            let unknown = submit(&mut machine, &first);
            assert!(saves(&unknown).is_empty() && wire(&unknown).is_empty());
            assert!(unknown.outs.iter().any(|out| matches!(out, RemoteOut::Alert { message, .. } if message.contains("Connect once"))));
            session(&mut machine, 7);
            assert!(saves(&submit(&mut machine, &first)).is_empty());
            capability(&mut machine, 7, Some(ClientServices::V1));
            disconnect(&mut machine);
            let refused = submit(&mut machine, &online);
            assert!(saves(&refused).is_empty());
            assert!(refused.outs.iter().any(|out| matches!(out, RemoteOut::Alert { message, .. } if message.contains("Connect to"))));

            let one = submit(&mut machine, &first);
            let two = submit(&mut machine, &second);
            assert!(wire(&one).is_empty() && wire(&two).is_empty());
            let [(one_id, _)] = saves(&one)[..] else {
                panic!("one save for the first operation");
            };
            let [(two_id, ref snapshot)] = saves(&two)[..] else {
                panic!("one coalescable save");
            };
            let failed = machine.handle(MachineEvent::OutboxSaved {
                save: two_id,
                result: Err("write failed".into()),
            });
            assert!(wire(&failed).is_empty());
            let stale = machine.handle(MachineEvent::OutboxSaved {
                save: one_id,
                result: Ok(()),
            });
            assert!(wire(&stale).is_empty());
            assert_eq!(machine.durability().durable_last(), 0);
            let retry = machine.handle(MachineEvent::OutboxRetryReady {
                generation: machine.save_retry_generation(),
            });
            let [(retry_id, ref retry_snapshot)] = saves(&retry)[..] else {
                panic!("retry saves both commands");
            };
            assert_eq!(snapshot, retry_snapshot);
            let active = session(&mut machine, 8);
            assert!(wire(&active).is_empty());
            let legacy = capability(&mut machine, 8, None);
            assert!(wire(&legacy).is_empty());

            let root = tempfile::tempdir().unwrap();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let (report, observed) = report_channel();
            let mut writer =
                OutboxWriter::start(&runtime, root.path().to_owned(), report);
            writer.save(retry_id, retry_snapshot.clone());
            let (save, result) =
                observed.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(result.is_ok());
            assert!(
                wire(
                    &machine.handle(MachineEvent::OutboxSaved { save, result })
                )
                .is_empty()
            );
            writer.flush();

            let stored = Outbox::load_existing(root.path()).unwrap();
            let scope = ClientScope::from(&credentials);
            assert_eq!(stored.client_operations(&scope).count(), 2);
            let (mut restarted, _) = RemoteMachine::boot(
                "phone".into(),
                Some(credentials),
                stored,
                None,
            );
            assert!(wire(&session(&mut restarted, 9)).is_empty());
            assert!(
                wire(&capability(&mut restarted, 8, Some(ClientServices::V1)))
                    .is_empty()
            );
            let sent = capability(&mut restarted, 9, Some(ClientServices::V1));
            let captured: Vec<_> =
                wire(&sent).into_iter().map(client_bytes).collect();
            assert_eq!(
                captured,
                [(1, first.bytes().to_vec()), (2, second.bytes().to_vec())]
            );
            assert_eq!(
                wire(&capability(&mut restarted, 9, Some(ClientServices::V1)))
                    .len(),
                0
            );
            let retries = submit(&mut restarted, &first);
            assert!(wire(&retries).is_empty());
            assert_eq!(restarted.outbox().client_operations(&scope).count(), 2);
        }

        #[test]
        fn client_release_chunks_only_leave_on_the_current_negotiated_connection()
         {
            use heiko_ui_client::{
                ApiVersion,
                release::{FORMAT, Notice, Release, chunks::ChunkRequest},
            };

            let credentials = paired_credentials();
            let scope = ClientScope::from(&credentials);
            let (mut machine, _) = RemoteMachine::boot(
                "phone".into(),
                Some(credentials),
                Outbox::with_replica(ReplicaId([9; 16])),
                None,
            );
            let package = PackageId::new("layout");
            let digest = "f".repeat(64);
            let generation = 1.try_into().unwrap();
            let notice = Notice {
                format: FORMAT,
                host: scope.host.to_string(),
                generation,
                package: package.clone(),
                publisher: "publisher".into(),
                release: Release::Published {
                    api: ApiVersion::V1,
                    digest: digest.clone(),
                    bytes: 100,
                    grants: Vec::new(),
                    services: Default::default(),
                },
            };
            let range = ChunkRequest {
                generation,
                package,
                digest,
                offset: 16,
                length: 40,
            };
            let request = |id, scope, request| MachineEvent::ReleaseChunk {
                id,
                scope,
                notice: notice.clone(),
                request,
            };
            let rejected = |step: MachineStep, id, error| {
                assert!(step.commands.iter().all(|command| !matches!(
                    command,
                    DriverCommand::SendEphemeral { .. }
                )));
                assert!(step.commands.contains(
                    &DriverCommand::AnswerReleaseChunk {
                        id,
                        result: Err(error),
                    }
                ));
            };
            session(&mut machine, 7);
            capability(&mut machine, 7, None);
            rejected(
                machine.handle(request(1, scope.clone(), range.clone())),
                1,
                ReleaseChunkError::Disconnected,
            );
            capability(&mut machine, 7, Some(ClientServices::V1));
            rejected(
                machine.handle(request(
                    2,
                    ClientScope {
                        pairing: "another".into(),
                        ..scope.clone()
                    },
                    range.clone(),
                )),
                2,
                ReleaseChunkError::Disconnected,
            );
            rejected(
                machine.handle(request(
                    3,
                    scope.clone(),
                    ChunkRequest {
                        offset: 61,
                        ..range.clone()
                    },
                )),
                3,
                ReleaseChunkError::Invalid,
            );
            let accepted = machine.handle(request(4, scope, range.clone()));
            let [
                DriverCommand::SendEphemeral {
                    conn_id,
                    up: Up::Client { id: None, body },
                },
            ] = accepted.commands.as_slice()
            else {
                panic!("expected one private range: {accepted:?}")
            };
            assert_eq!(*conn_id, 7);
            let ClientRequest::ReleaseChunk {
                correlation,
                request: received,
            } = body.decode().unwrap()
            else {
                panic!("range request")
            };
            assert_eq!(correlation >> 62, 1);
            assert_eq!(received, range);
            assert!(machine.outbox().is_empty());
            let forgotten = machine.handle(MachineEvent::Forget);
            assert!(forgotten.commands.contains(
                &DriverCommand::AnswerReleaseChunk {
                    id: 4,
                    result: Err(ReleaseChunkError::Disconnected),
                }
            ));
        }

        mod subscriptions {
            use heiko_remote::{Down, Payload};
            use heiko_ui_client::{
                ContributionId,
                binding::{MountId, Owner, Registry},
                read::{Cursor, QueryKey, RawPage, RawRecord, ReadState},
                remote::{ClientQuery, ClientReadReply, ClientReadStatus},
            };
            use serde_json::json;

            use super::*;

            fn mount(registry: &mut Registry<()>, window: u64) -> MountId {
                registry
                    .mount(Owner {
                        window,
                        surface: "checklist".into(),
                        package: PackageId::new("layout"),
                        contribution: ContributionId::new("page"),
                        project: None,
                    })
                    .unwrap()
            }

            fn selection(
                scope: &ClientScope,
                operation: &Frozen,
                project: &str,
            ) -> ClientReadSelection {
                let pin = operation.request().pin.clone();
                ClientReadSelection {
                    package: PackageId::new("layout"),
                    key: QueryKey {
                        scope: QueryScope {
                            host: scope.host.to_string(),
                            principal: scope.pairing.clone(),
                            provider: pin.provider.clone(),
                            service: pin.name.clone(),
                            project: project.into(),
                            version: pin.version,
                            query: "list".into(),
                            arguments: BTreeMap::new(),
                        },
                        cursor: None,
                    },
                    pin,
                }
            }

            fn select(
                machine: &mut RemoteMachine,
                scope: &ClientScope,
                mount: MountId,
                queries: Vec<ClientReadSelection>,
            ) -> MachineStep {
                machine.handle(MachineEvent::ClientRead {
                    scope: scope.clone(),
                    input: ClientReadInput::Select { mount, queries },
                })
            }

            fn queries(step: &MachineStep) -> Vec<(u64, u64, ClientQuery)> {
                step.commands
                    .iter()
                    .filter_map(|command| {
                        let DriverCommand::SendEphemeral {
                            conn_id,
                            up: Up::Client { id: None, body },
                        } = command
                        else {
                            return None;
                        };
                        let ClientRequest::Read {
                            correlation, query, ..
                        } = body.decode().unwrap()
                        else {
                            return None;
                        };
                        Some((*conn_id, correlation, query))
                    })
                    .collect()
            }

            fn read(
                machine: &mut RemoteMachine,
                conn_id: u64,
                correlation: u64,
                answer: ClientReadStatus,
            ) -> MachineStep {
                machine.handle(MachineEvent::ClientReply {
                    conn_id,
                    correlation,
                    body: Payload::encode_wire(&ClientReadReply { answer })
                        .unwrap(),
                })
            }

            fn ready(
                snapshot: &str,
                revision: &str,
                next: Option<Cursor>,
            ) -> ClientReadStatus {
                ClientReadStatus::Ready {
                    page: RawPage {
                        snapshot: Revision::new(snapshot),
                        rows: vec![RawRecord {
                            id: RecordId::new("task"),
                            revision: Revision::new(revision),
                            fields: BTreeMap::from([(
                                "done".into(),
                                json!(true),
                            )]),
                        }],
                        next,
                    },
                }
            }

            fn notices(step: &MachineStep) -> Vec<&ClientReadNotice> {
                step.outs
                    .iter()
                    .filter_map(|out| match out {
                        RemoteOut::ClientRead { notice, .. } => Some(notice),
                        _ => None,
                    })
                    .collect()
            }

            fn timer(step: &MachineStep) -> MachineEvent {
                step.commands
                    .iter()
                    .find_map(|command| match command {
                        DriverCommand::WaitClientRead {
                            conn_id,
                            token,
                            delay,
                        } => {
                            assert_eq!(*delay, Duration::from_secs(10));
                            Some(MachineEvent::ClientReadExpired {
                                conn_id: *conn_id,
                                token: *token,
                            })
                        }
                        _ => None,
                    })
                    .expect("read timeout")
            }

            #[test]
            fn client_phone_subscription_rejects_stale_pages_and_replaced_scopes()
             {
                let credentials = paired_credentials();
                let scope = ClientScope::from(&credentials);
                let replica = ReplicaId::from_bytes([9; 16]);
                let (mut machine, _) = RemoteMachine::boot(
                    "phone".into(),
                    Some(credentials.clone()),
                    Outbox::with_replica(replica),
                    None,
                );
                let mut registry = Registry::default();
                let first_mount = mount(&mut registry, 1);
                let second_mount = mount(&mut registry, 2);
                let operation = frozen("task", true);
                let garden = selection(&scope, &operation, "garden");
                for mount in [first_mount, second_mount] {
                    let chosen = select(
                        &mut machine,
                        &scope,
                        mount,
                        vec![garden.clone()],
                    );
                    assert!(queries(&chosen).is_empty());
                    assert_eq!(
                        notices(&chosen).last().unwrap().state.as_deref(),
                        Some(&ReadState::Unavailable)
                    );
                }
                session(&mut machine, 7);
                assert!(queries(&capability(&mut machine, 7, None)).is_empty());
                let active =
                    capability(&mut machine, 7, Some(ClientServices::V1));
                let frames = queries(&active);
                assert_eq!(frames.len(), 1, "coalesced first page");
                let (connection, token, _) = &frames[0];
                assert_eq!(*connection, 7);
                let cursor = Cursor {
                    scope: garden.key.scope.clone(),
                    snapshot: Revision::new("snapshot-1"),
                    token: "next".into(),
                };
                let mut second_page = garden.clone();
                second_page.key.cursor = Some(cursor.clone());
                let first = read(
                    &mut machine,
                    7,
                    *token,
                    ready("snapshot-1", "before", Some(cursor)),
                );
                assert_eq!(notices(&first).len(), 2);
                assert!(notices(&first).iter().all(|notice| matches!(
                    notice.state.as_deref(),
                    Some(ReadState::Ready(_))
                )));
                let paged = select(
                    &mut machine,
                    &scope,
                    first_mount,
                    vec![garden.clone(), second_page.clone()],
                );
                let pages = queries(&paged);
                assert_eq!(pages.len(), 1);
                assert!(pages[0].2.cursor.is_some());
                let old_token = pages[0].1;
                let old_timer = timer(&paged);
                let from = From::Session(machine.session_gen());
                let dropped =
                    machine.handle(MachineEvent::SessionDisconnected { from });
                assert_eq!(
                    notices(&dropped)
                        .iter()
                        .filter(|notice| matches!(
                            notice.state.as_deref(),
                            Some(ReadState::Stale(_))
                        ))
                        .count(),
                    2
                );
                assert!(notices(&dropped).iter().any(
                    |notice| notice.selection == second_page
                        && notice.state.as_deref()
                            == Some(&ReadState::Unavailable)
                ));
                assert!(
                    read(
                        &mut machine,
                        7,
                        old_token,
                        ready("snapshot-1", "before", None)
                    )
                    .is_empty()
                );
                machine.handle(MachineEvent::SessionRetryReady { from });
                session(&mut machine, 8);
                assert!(queries(&capability(&mut machine, 8, None)).is_empty());
                let new_connection =
                    capability(&mut machine, 8, Some(ClientServices::V1));
                let fresh = queries(&new_connection);
                assert!(
                    matches!(fresh.as_slice(), [(8, _, query)] if query.cursor.is_none())
                );
                assert!(machine.handle(old_timer).is_empty());
                let updated = read(
                    &mut machine,
                    8,
                    fresh[0].1,
                    ready("snapshot-2", "after", None),
                );
                assert_eq!(
                    notices(&updated)
                        .iter()
                        .filter(|notice| matches!(
                            notice.state.as_deref(),
                            Some(ReadState::Ready(_))
                        ))
                        .count(),
                    2
                );
                assert!(queries(&updated).is_empty());

                let outstanding = machine.handle(MachineEvent::ClientRead {
                    scope: scope.clone(),
                    input: ClientReadInput::Refresh {
                        selection: Box::new(garden.clone()),
                    },
                });
                let old = queries(&outstanding)[0].1;
                let office = selection(&scope, &operation, "office");
                let selected = select(
                    &mut machine,
                    &scope,
                    first_mount,
                    vec![office.clone()],
                );
                assert!(
                    notices(&selected)
                        .iter()
                        .any(|notice| notice.selection == garden
                            && notice.state.is_none())
                );
                let removed =
                    select(&mut machine, &scope, second_mount, Vec::new());
                assert!(
                    notices(&removed)
                        .iter()
                        .any(|notice| notice.selection == garden
                            && notice.state.is_none())
                );
                assert!(
                    read(
                        &mut machine,
                        8,
                        old,
                        ready("snapshot-2", "old-garden", None)
                    )
                    .is_empty()
                );
                let office_old = queries(&selected)[0].1;
                let alternate = selection(
                    &scope,
                    &frozen_from("task", true, "replacement"),
                    "office",
                );
                let replaced = select(
                    &mut machine,
                    &scope,
                    first_mount,
                    vec![alternate.clone()],
                );
                assert!(
                    notices(&replaced)
                        .iter()
                        .any(|notice| notice.selection == office
                            && notice.state.is_none())
                );
                assert!(
                    read(
                        &mut machine,
                        8,
                        office_old,
                        ready("snapshot-2", "old-provider", None)
                    )
                    .is_empty()
                );

                let expired = machine.handle(timer(&replaced));
                assert_eq!(
                    notices(&expired).last().unwrap().state.as_deref(),
                    Some(&ReadState::Unavailable)
                );
                let fresh = machine.handle(MachineEvent::ClientRead {
                    scope: scope.clone(),
                    input: ClientReadInput::Refresh {
                        selection: Box::new(alternate.clone()),
                    },
                });
                let token = queries(&fresh)[0].1;
                let denied =
                    read(&mut machine, 8, token, ClientReadStatus::Denied);
                assert_eq!(
                    notices(&denied).last().unwrap().state.as_deref(),
                    Some(&ReadState::Denied)
                );
                assert!(
                    read(
                        &mut machine,
                        8,
                        token,
                        ready("snapshot-3", "late", None)
                    )
                    .is_empty()
                );

                let still_waiting = select(
                    &mut machine,
                    &scope,
                    first_mount,
                    vec![garden.clone()],
                );
                let token = queries(&still_waiting)[0].1;
                machine.handle(MachineEvent::Forget);
                assert!(
                    read(
                        &mut machine,
                        8,
                        token,
                        ready("old-snapshot", "late-pairing", None)
                    )
                    .is_empty()
                );
                let replacement = Credentials {
                    device: "new-pair".into(),
                    ..credentials
                };
                let new_scope = ClientScope::from(&replacement);
                let (mut reopened, _) = RemoteMachine::boot(
                    "phone".into(),
                    Some(replacement),
                    machine.outbox().clone(),
                    None,
                );
                session(&mut reopened, 9);
                capability(&mut reopened, 9, Some(ClientServices::V1));
                assert!(
                    select(&mut reopened, &scope, first_mount, vec![garden])
                        .is_empty()
                );
                let current = selection(&new_scope, &operation, "garden");
                let loaded = select(
                    &mut reopened,
                    &new_scope,
                    first_mount,
                    vec![current.clone()],
                );
                assert_eq!(
                    notices(&loaded).last().unwrap().state.as_deref(),
                    Some(&ReadState::Loading)
                );
                let fresh = queries(&loaded);
                let empty = read(
                    &mut reopened,
                    9,
                    fresh[0].1,
                    ClientReadStatus::Ready {
                        page: RawPage {
                            snapshot: Revision::new("fresh"),
                            rows: vec![],
                            next: None,
                        },
                    },
                );
                assert!(
                    notices(&empty)
                        .last()
                        .unwrap()
                        .state
                        .as_deref()
                        .unwrap()
                        .is_empty()
                );
            }

            #[test]
            fn client_phone_subscription_invalidates_first_page_before_showing_an_applied_result()
             {
                use crate::client_operations::State;

                let credentials = paired_credentials();
                let scope = ClientScope::from(&credentials);
                let (mut machine, _) = RemoteMachine::boot(
                    "phone".into(),
                    Some(credentials),
                    Outbox::with_replica(ReplicaId::from_bytes([9; 16])),
                    None,
                );
                let mut registry = Registry::default();
                let first_mount = mount(&mut registry, 1);
                session(&mut machine, 7);
                capability(&mut machine, 7, Some(ClientServices::V1));
                let operation = frozen("task", true);
                let id = operation.request().id;
                let garden = selection(&scope, &operation, "garden");
                let older =
                    select(&mut machine, &scope, first_mount, vec![garden]);
                let before = queries(&older)[0].1;
                let submitted = submit(&mut machine, &operation);
                let (save, _) = saves(&submitted).pop().unwrap();
                let sent = machine.handle(MachineEvent::OutboxSaved {
                    save,
                    result: Ok(()),
                });
                let (delivery, _) = client_bytes(wire(&sent)[0]);
                let ack = machine.handle(MachineEvent::SessionDown {
                    from: From::Session(machine.session_gen()),
                    cursor: None,
                    down: Down::Ack { up: delivery },
                });
                let lookup = read_requests(&ack)[0].1;
                let (_, terminal) = result(&operation, &scope);
                let applied = reply(&mut machine, 7, lookup, id, terminal);
                let after = queries(&applied)[0].1;
                assert_ne!(before, after);
                assert!(matches!(
                    machine.client_operation_state(id),
                    Some(State::AppliedAwaitingRefresh(_))
                ));
                assert!(
                    read(
                        &mut machine,
                        7,
                        before,
                        ready("old", "9007199254740993", None)
                    )
                    .is_empty()
                );
                let current =
                    read(&mut machine, 7, after, ready("new", "after", None));
                assert!(notices(&current).iter().any(|notice| matches!(
                    notice.state.as_deref(),
                    Some(ReadState::Ready(_))
                )));
                assert!(matches!(
                    machine.client_operation_state(id),
                    Some(State::Complete(_))
                ));
            }
        }

        fn read_requests(step: &MachineStep) -> Vec<(u64, u64, OperationId)> {
            step.commands
                .iter()
                .filter_map(|command| {
                    let DriverCommand::SendEphemeral {
                        conn_id,
                        up: Up::Client { id: None, body },
                    } = command
                    else {
                        return None;
                    };
                    let ClientRequest::Lookup {
                        correlation,
                        operation,
                        ..
                    } = body.decode().unwrap()
                    else {
                        panic!("only a private status lookup may poll here");
                    };
                    Some((*conn_id, correlation, operation))
                })
                .collect()
        }

        fn lookup_timer(step: &MachineStep) -> Option<(u64, u64, Duration)> {
            step.commands.iter().find_map(|command| match command {
                DriverCommand::WaitClientLookup {
                    conn_id,
                    token,
                    delay,
                } => Some((*conn_id, *token, *delay)),
                _ => None,
            })
        }

        fn reply(
            machine: &mut RemoteMachine,
            conn_id: u64,
            correlation: u64,
            operation: OperationId,
            status: heiko_ui_client::operation::Status,
        ) -> MachineStep {
            use heiko_ui_client::remote::{ClientStatus, ClientStatusReply};
            machine.handle(MachineEvent::ClientReply {
                conn_id,
                correlation,
                body: heiko_remote::Payload::encode_wire(&ClientStatusReply {
                    operation,
                    project: "garden".into(),
                    answer: ClientStatus::Report { status },
                })
                .unwrap(),
            })
        }

        fn result(
            operation: &Frozen,
            scope: &ClientScope,
        ) -> (
            crate::client_operations::Observation,
            heiko_ui_client::operation::Status,
        ) {
            use heiko_ui_client::operation::{Outcome, Resource, Status};

            use crate::client_operations::{Observation, Target};
            let request = operation.request();
            let revision = Revision::new("after");
            let observation = Observation {
                origin: heiko_ui_plugin::client_services::Origin {
                    host: scope.host.to_string(),
                    principal: scope.pairing.clone(),
                    package: PackageId::new("layout"),
                },
                target: Target {
                    provider: request.pin.provider.clone(),
                    service: request.pin.name.clone(),
                    project: request.project.clone(),
                    record: request.target.id.clone(),
                },
                revision: Some(revision.clone()),
                verified_after: None,
            };
            let status = Status::Terminal {
                version: 1,
                outcome: Outcome::Applied {
                    resource: Resource {
                        provider: observation.target.provider.clone(),
                        service: observation.target.service.clone(),
                        project: observation.target.project.clone(),
                        record: RecordRef {
                            id: observation.target.record.clone(),
                            revision,
                        },
                    },
                },
            };
            (observation, status)
        }

        fn persisted_accepted(
            live: &mut RemoteMachine,
            operations: &[Frozen],
        ) -> Outbox {
            let mut last = None;
            for operation in operations {
                let step = submit(live, operation);
                assert!(wire(&step).is_empty());
                last = saves(&step).into_iter().last();
            }
            let (save, _) = last.expect("client command queued");
            let sent = live.handle(MachineEvent::OutboxSaved {
                save,
                result: Ok(()),
            });
            assert_eq!(wire(&sent).len(), operations.len());
            let step = live.handle(MachineEvent::SessionDown {
                from: From::Session(live.session_gen()),
                cursor: None,
                down: heiko_remote::Down::Ack {
                    up: operations.len() as u64,
                },
            });
            assert_eq!(read_requests(&step).len(), operations.len());
            let (_, ack) = saves(&step).pop().unwrap();
            assert!(ack.is_empty(), "ACK drains the delivery frames");
            ack
        }

        #[test]
        fn client_saved_frontier_emits_only_on_the_matched_host_reply_after_reopen()
         {
            use heiko_crdt::dot::HlcClock;

            use crate::{
                class_a::ClassAState,
                client_edit_sessions::Open,
                client_fields::Scope,
                client_saved_frontier::FormVersion,
            };

            let credentials = paired_credentials();
            let scope = ClientScope::from(&credentials);
            let mut live = connected_machine(7);
            capability(&mut live, 7, Some(ClientServices::V1));
            let template = frozen("issue-A", true);
            let mut command = template.request().clone();
            let mut drafts = ClassAState::new();
            let mut clock = HlcClock::new(ReplicaId::from_bytes([3; 16]));
            let stamp = clock.tick(10);
            let Open::Created { session: edit, .. } = drafts
                .open_shared_edit_session(
                    Scope {
                        host: scope.host.to_string(),
                        workflow: "fixture.tasks/finish".into(),
                        project: "garden".into(),
                        entity: command.target.id.clone(),
                        schema: "fixture.tasks/v1".into(),
                        edit_session: None,
                    },
                    command.target.revision.clone(),
                    &BTreeMap::from([("title".into(), "Draft".into())]),
                    clock.replica(),
                    stamp,
                )
                .unwrap()
            else {
                panic!("new session")
            };
            let form = FormVersion::capture(&drafts, &edit).unwrap();
            command.submitted = form.submitted().clone();
            let command =
                Frozen::decode(&serde_json::to_vec(&command).unwrap()).unwrap();
            let accepted =
                persisted_accepted(&mut live, std::slice::from_ref(&command));
            let directory = tempfile::tempdir().unwrap();
            accepted.store(directory.path()).unwrap();
            let (mut reopened, boot) = RemoteMachine::boot(
                "phone".into(),
                Some(credentials),
                Outbox::load_existing(directory.path()).unwrap(),
                None,
            );
            assert!(
                boot.outs.iter().all(|out| !matches!(
                    out,
                    RemoteOut::ClientFormSaved { .. }
                ))
            );
            assert!(read_requests(&session(&mut reopened, 8)).is_empty());
            let opened = capability(&mut reopened, 8, Some(ClientServices::V1));
            let requests = read_requests(&opened);
            let [(_, correlation, operation)] = requests.as_slice() else {
                panic!("one pending lookup")
            };
            let (_, status) = result(&command, &scope);
            assert!(
                reply(
                    &mut reopened,
                    7,
                    *correlation,
                    *operation,
                    status.clone()
                )
                .is_empty()
            );
            let confirmed =
                reply(&mut reopened, 8, *correlation, *operation, status);
            let saves: Vec<_> = confirmed.outs.into_iter().filter(|out| matches!(out, RemoteOut::ClientFormSaved { scope: actual, .. } if actual == &scope)).collect();
            let [saved] = saves.as_slice() else {
                panic!("one confirmed form")
            };
            use crate::workspace::{
                ReplicaOutcome,
                headless::HeadlessWorkspace,
            };
            let mut workspace = HeadlessWorkspace::new(clock.replica());
            workspace.synced.crdt = drafts;
            assert!(matches!(
                workspace.apply_remote(saved.clone(), 11).outcome,
                ReplicaOutcome::Stale
            ));
            assert!(!workspace.synced.crdt.is_client_form_saved(&edit));
            workspace
                .apply_remote(RemoteOut::ClientScopeChanged(Some(scope)), 12);
            let published = workspace.apply_remote(saved.clone(), 13);
            assert!(matches!(published.outcome, ReplicaOutcome::Applied));
            assert!(published.persist_replica);
            assert_eq!(published.events.len(), 1);
            assert!(workspace.synced.crdt.is_client_form_saved(&edit));
            let replay = workspace.apply_remote(saved.clone(), 14);
            assert!(matches!(replay.outcome, ReplicaOutcome::Unchanged));
            assert!(replay.events.is_empty());
        }

        #[test]
        fn client_phone_recovery_reconciles_both_result_orders_after_losing_the_reply()
         {
            use heiko_ui_client::operation::Status;

            use crate::client_operations::State;

            let first = frozen("one", true);
            let second = frozen("two", true);
            let id_a = first.request().id;
            let id_b = second.request().id;
            let credentials = paired_credentials();
            let scope = ClientScope::from(&credentials);
            let mut live = connected_machine(7);
            capability(&mut live, 7, Some(ClientServices::V1));
            let accepted =
                persisted_accepted(&mut live, &[first.clone(), second.clone()]);
            let directory = tempfile::tempdir().unwrap();
            accepted.store(directory.path()).unwrap();
            let (mut machine, _) = RemoteMachine::boot(
                "phone".into(),
                Some(credentials.clone()),
                Outbox::load_existing(directory.path()).unwrap(),
                None,
            );
            assert_eq!(
                machine.client_operation_state(id_a),
                Some(&State::Waiting)
            );
            assert!(read_requests(&session(&mut machine, 8)).is_empty());
            let opened = capability(&mut machine, 8, Some(ClientServices::V1));
            let mut by_id = read_requests(&opened)
                .into_iter()
                .map(|(_, correlation, id)| (id, correlation))
                .collect::<BTreeMap<_, _>>();
            assert_eq!(by_id.len(), 2);
            let corr_a = by_id.remove(&id_a).unwrap();
            let corr_b = by_id.remove(&id_b).unwrap();
            let (obs_a, final_a) = result(&first, &scope);
            let (obs_b, final_b) = result(&second, &scope);
            assert!(
                reply(&mut machine, 7, corr_a, id_a, final_a.clone())
                    .is_empty()
            );
            assert!(
                reply(&mut machine, 8, corr_a, id_b, final_b.clone())
                    .is_empty()
            );
            assert!(
                machine
                    .handle(MachineEvent::ClientObserved(obs_a))
                    .outs
                    .is_empty()
            );
            let a = reply(&mut machine, 8, corr_a, id_a, final_a.clone());
            assert!(matches!(
                machine.client_operation_state(id_a),
                Some(State::Complete(_))
            ));
            assert_eq!(a.outs.len(), 1);
            assert!(reply(&mut machine, 8, corr_a, id_a, final_a).is_empty());
            assert!(
                reply(&mut machine, 8, corr_b, id_b, Status::Pending)
                    .is_empty()
            );
            assert_eq!(
                machine.client_operation_state(id_b),
                Some(&State::Waiting)
            );
            let (conn_id, token, initial_delay) =
                lookup_timer(&opened).unwrap();
            let retry = machine
                .handle(MachineEvent::ClientLookupReady { conn_id, token });
            let [(8, corr_b, target)] = read_requests(&retry)[..] else {
                panic!("only the unanswered operation is retried");
            };
            assert_eq!(target, id_b);
            assert!(lookup_timer(&retry).unwrap().2 > initial_delay);
            let b = reply(&mut machine, 8, corr_b, id_b, final_b);
            assert_eq!(b.outs.len(), 1);
            assert!(matches!(
                machine.client_operation_state(id_b),
                Some(State::AppliedAwaitingRefresh(_))
            ));
            let refreshed =
                machine.handle(MachineEvent::ClientObserved(obs_b.clone()));
            assert_eq!(refreshed.outs.len(), 1);
            assert!(matches!(
                machine.client_operation_state(id_b),
                Some(State::Complete(_))
            ));
            assert!(
                machine
                    .handle(MachineEvent::ClientObserved(obs_b))
                    .is_empty()
            );
            assert!(wire(&retry).is_empty() && wire(&b).is_empty());
            let (_, terminal) = saves(&b).pop().unwrap();
            assert_eq!(
                terminal
                    .client_operations(&scope)
                    .filter(|op| op.outcome.is_some())
                    .count(),
                2
            );
            let another = Credentials {
                host_id: ReplicaId::from_bytes([77; 16]),
                ..credentials
            };
            let (mut replaced, _) = RemoteMachine::boot(
                "phone".into(),
                Some(another),
                terminal,
                None,
            );
            session(&mut replaced, 9);
            assert!(
                read_requests(&capability(
                    &mut replaced,
                    9,
                    Some(ClientServices::V1)
                ))
                .is_empty()
            );
            assert_eq!(replaced.client_operation_state(id_a), None);
        }

        #[test]
        fn client_phone_recovery_bounds_polling_and_leaves_unknown_operations_for_review()
         {
            use heiko_ui_client::operation::Status;

            use crate::client_operations::State;

            let command = frozen("one", true);
            let id = command.request().id;
            let mut live = connected_machine(7);
            capability(&mut live, 7, Some(ClientServices::V1));
            let accepted = persisted_accepted(&mut live, &[command]);
            let (mut machine, _) = RemoteMachine::boot(
                "phone".into(),
                Some(paired_credentials()),
                accepted,
                None,
            );
            session(&mut machine, 8);
            let mut step =
                capability(&mut machine, 8, Some(ClientServices::V1));
            let mut delay = Duration::ZERO;
            for _ in 0..5 {
                assert_eq!(read_requests(&step).len(), 1);
                let (conn_id, token, next) = lookup_timer(&step).unwrap();
                assert!(next > delay);
                delay = next;
                assert!(wire(&step).is_empty());
                assert!(
                    machine
                        .handle(MachineEvent::ClientLookupReady {
                            conn_id: 7,
                            token
                        })
                        .is_empty()
                );
                step = machine
                    .handle(MachineEvent::ClientLookupReady { conn_id, token });
            }
            assert!(
                step.is_empty(),
                "polling stops after the bounded retry round"
            );
            assert_eq!(
                machine.client_operation_state(id),
                Some(&State::Waiting)
            );
            disconnect(&mut machine);
            session(&mut machine, 9);
            let live = capability(&mut machine, 9, Some(ClientServices::V1));
            let [(9, correlation, operation)] = read_requests(&live)[..] else {
                panic!("fresh connection can retry");
            };
            assert_eq!(operation, id);
            let unknown =
                reply(&mut machine, 9, correlation, id, Status::NeedsReview);
            assert_eq!(unknown.outs.len(), 1);
            assert_eq!(
                machine.client_operation_state(id),
                Some(&State::NeedsReview)
            );
            let (conn_id, token, _) = lookup_timer(&live).unwrap();
            let elapsed = machine
                .handle(MachineEvent::ClientLookupReady { conn_id, token });
            assert!(elapsed.is_empty());
            assert!(wire(&unknown).is_empty());
        }

        fn consumptions(
            step: &MachineStep,
        ) -> Vec<(u64, u64, OperationId, heiko_ui_client::operation::Status)>
        {
            step.commands
                .iter()
                .filter_map(|command| {
                    let DriverCommand::SendEphemeral {
                        conn_id,
                        up: Up::Client { id: None, body },
                    } = command
                    else {
                        return None;
                    };
                    match body.decode::<ClientRequest>().ok()? {
                        ClientRequest::Consume {
                            correlation,
                            operation,
                            status,
                            ..
                        } => Some((*conn_id, correlation, operation, status)),
                        _ => None,
                    }
                })
                .collect()
        }

        fn consumed(
            system: &mut RemoteMachine,
            conn_id: u64,
            correlation: u64,
            operation: OperationId,
        ) -> MachineStep {
            let response = heiko_ui_client::remote::ClientConsumedReply {
                operation,
                project: "garden".into(),
                consumed: true,
            };
            system.handle(MachineEvent::ClientReply {
                conn_id,
                correlation,
                body: heiko_remote::Payload::encode_wire(&response).unwrap(),
            })
        }

        fn exact_release_peer(
            step: &MachineStep,
            connection: u64,
            scope: &ClientScope,
        ) -> bool {
            matches!(step.outs.as_slice(), [RemoteOut::ClientReleaseConnection(Some((actual, active)))]
                if *actual == connection && active == scope)
        }

        fn recovered_receipt(
            step: &MachineStep,
            connection: u64,
            scope: &ClientScope,
            pending: Option<(OperationId, &heiko_ui_client::operation::Status)>,
        ) -> Result<Option<(u64, u64)>, &'static str> {
            if !exact_release_peer(step, connection, scope) {
                return Err(
                    "expected only the exact release peer notification",
                );
            }
            let Some((expected_operation, expected_status)) = pending else {
                return if step.commands.is_empty() {
                    Ok(None)
                } else {
                    Err("confirmed receipt must not send commands")
                };
            };
            let [
                DriverCommand::SendEphemeral {
                    conn_id,
                    up: Up::Client { id: None, body },
                },
                DriverCommand::WaitClientLookup {
                    conn_id: timer_connection,
                    token,
                    ..
                },
            ] = step.commands.as_slice()
            else {
                return Err(
                    "expected exactly one ephemeral consumption and retry timer",
                );
            };
            let Ok(ClientRequest::Consume {
                correlation,
                package,
                operation,
                status,
                project,
            }) = body.decode()
            else {
                return Err("expected a consumption request");
            };
            if *conn_id != connection
                || *timer_connection != connection
                || package.as_str() != "layout"
                || operation != expected_operation
                || &status != expected_status
                || project != "garden"
            {
                return Err("unexpected consumption identity or session");
            }
            Ok(Some((correlation, *token)))
        }

        #[test]
        fn client_result_consumed_requires_the_terminal_snapshot_and_retries_after_restart()
         {
            use crate::client_operations::State;

            let root = tempfile::tempdir().unwrap();
            let credentials = paired_credentials();
            let scope = ClientScope::from(&credentials);
            let command = frozen("invoice", true);
            let id = command.request().id;
            let (_, outcome) = result(&command, &scope);
            let mut live = connected_machine(7);
            capability(&mut live, 7, Some(ClientServices::V1));
            let accepted = persisted_accepted(&mut live, &[command]);
            accepted.store(root.path()).unwrap();
            let boot = || {
                let (machine, step) = RemoteMachine::boot(
                    "phone".into(),
                    Some(credentials.clone()),
                    Outbox::load_existing(root.path()).unwrap(),
                    None,
                );
                assert!(step.outs.iter().all(|out| !matches!(
                    out,
                    RemoteOut::ClientFormSaved { .. }
                )));
                machine
            };
            let mut machine = boot();
            let [(older_save, _)] = saves(&session(&mut machine, 8))[..] else {
                panic!("welcome stores the earlier outbox snapshot");
            };
            let connected =
                capability(&mut machine, 8, Some(ClientServices::V1));
            let [(8, lookup, operation)] = read_requests(&connected)[..] else {
                panic!("lookup after boot");
            };
            assert_eq!(operation, id);
            let answered = reply(&mut machine, 8, lookup, id, outcome.clone());
            let [(terminal_save, _)] = saves(&answered)[..] else {
                panic!("terminal result requires a save");
            };
            assert!(consumptions(&answered).is_empty());
            let unrelated = machine.handle(MachineEvent::OutboxSaved {
                save: older_save,
                result: Ok(()),
            });
            assert!(consumptions(&unrelated).is_empty());
            let failed = machine.handle(MachineEvent::OutboxSaved {
                save: terminal_save,
                result: Err("disk full".into()),
            });
            assert!(consumptions(&failed).is_empty());
            drop(machine);
            let mut machine = boot();
            assert_eq!(
                machine.client_operation_state(id),
                Some(&State::Waiting)
            );
            session(&mut machine, 9);
            let repeated =
                capability(&mut machine, 9, Some(ClientServices::V1));
            let [(9, lookup, _)] = read_requests(&repeated)[..] else {
                panic!("the lost answer is requested again");
            };
            let answered = reply(&mut machine, 9, lookup, id, outcome.clone());
            let [(saved, ref durable_terminal)] = saves(&answered)[..] else {
                panic!("one protected terminal save");
            };
            assert!(consumptions(&answered).is_empty());
            durable_terminal.store(root.path()).unwrap();
            let written = machine.handle(MachineEvent::OutboxSaved {
                save: saved,
                result: Ok(()),
            });
            assert_eq!(consumptions(&written).len(), 1);
            drop(machine);

            let mut machine = boot();
            assert!(matches!(
                machine.client_operation_state(id),
                Some(State::AppliedAwaitingRefresh(_))
            ));
            assert!(consumptions(&session(&mut machine, 10)).is_empty());
            let mut connected =
                capability(&mut machine, 10, Some(ClientServices::V1));
            let [(10, missed, operation, ref received)] =
                consumptions(&connected)[..]
            else {
                panic!("boot confirms the durable receipt");
            };
            assert_eq!((operation, received), (id, &outcome));
            let receipt = Some((id, &outcome));
            let (exact_correlation, token) = recovered_receipt(&connected, 10, &scope, receipt)
                .expect("recovery only notifies the current peer and consumes the durable receipt")
                .unwrap();
            assert_eq!(exact_correlation, missed);
            assert!(recovered_receipt(&connected, 9, &scope, receipt).is_err());
            let different_pairing = ClientScope {
                pairing: "another-phone".into(),
                ..scope.clone()
            };
            assert!(
                recovered_receipt(&connected, 10, &different_pairing, receipt)
                    .is_err()
            );
            connected
                .outs
                .push(RemoteOut::ClientReleaseConnection(None));
            assert!(
                recovered_receipt(&connected, 10, &scope, receipt).is_err()
            );
            connected.outs.pop().unwrap();
            assert!(
                capability(&mut machine, 10, Some(ClientServices::V1))
                    .is_empty()
            );
            let conn_id = 10;
            let retry = machine
                .handle(MachineEvent::ClientLookupReady { conn_id, token });
            let [(10, sent, operation, ref received)] =
                consumptions(&retry)[..]
            else {
                panic!("lost consumption retried");
            };
            assert_eq!((operation, received), (id, &outcome));
            assert_ne!(sent, missed);
            assert!(retry.outs.is_empty());
            assert!(consumed(&mut machine, 10, missed, id).is_empty());
            assert!(consumed(&mut machine, 9, sent, id).is_empty());
            let confirmed = consumed(&mut machine, 10, sent, id);
            let [(_, ref durable_confirmation)] = saves(&confirmed)[..] else {
                panic!("confirmation becomes durable");
            };
            assert!(confirmed.outs.is_empty());
            assert!(consumed(&mut machine, 10, sent, id).is_empty());
            assert!(
                consumptions(&confirmed).is_empty() && wire(&retry).is_empty()
            );
            assert!(
                !Outbox::load_existing(root.path())
                    .unwrap()
                    .client_operations(&scope)
                    .next()
                    .unwrap()
                    .consumption_confirmed()
            );
            drop(machine);

            let mut machine = boot();
            session(&mut machine, 11);
            let after_loss =
                capability(&mut machine, 11, Some(ClientServices::V1));
            assert_eq!(
                consumptions(&after_loss).len(),
                1,
                "a lost confirmation save is retried"
            );
            assert!(
                recovered_receipt(&after_loss, 11, &scope, receipt)
                    .unwrap()
                    .is_some()
            );
            assert!(recovered_receipt(&after_loss, 11, &scope, None).is_err());
            durable_confirmation.store(root.path()).unwrap();
            let stored = Outbox::load_existing(root.path()).unwrap();
            let [pending] =
                stored.client_operations(&scope).collect::<Vec<_>>()[..]
            else {
                panic!("one protected operation");
            };
            assert_eq!(pending.outcome.as_ref(), Some(&outcome));
            assert!(pending.consumption_confirmed());
            let mut machine = boot();
            session(&mut machine, 12);
            let after_confirmation =
                capability(&mut machine, 12, Some(ClientServices::V1));
            assert_eq!(
                recovered_receipt(&after_confirmation, 12, &scope, None),
                Ok(None)
            );
            assert!(
                consumptions(&after_confirmation).is_empty()
                    && read_requests(&after_confirmation).is_empty()
            );
            assert!(wire(&after_confirmation).is_empty());
            assert!(
                capability(&mut machine, 12, Some(ClientServices::V1))
                    .is_empty()
            );

            let from = From::Session(machine.session_gen());
            let lost =
                machine.handle(MachineEvent::SessionDisconnected { from });
            let peers: Vec<_> = lost
                .outs
                .iter()
                .filter_map(|out| match out {
                    RemoteOut::ClientReleaseConnection(peer) => Some(peer),
                    _ => None,
                })
                .collect();
            assert_eq!(peers, [&None]);
            assert!(
                lost.outs.iter().all(|out| !matches!(
                    out,
                    RemoteOut::ClientOperation { .. }
                ))
            );
            assert!(consumptions(&lost).is_empty() && wire(&lost).is_empty());

            let replaced = Credentials {
                device: different_pairing.pairing.clone(),
                ..credentials
            };
            let (mut repaired, rebind) = RemoteMachine::boot(
                "phone".into(),
                Some(replaced),
                durable_terminal.clone(),
                None,
            );
            let [(save, ref rebound)] = saves(&rebind)[..] else {
                panic!("the re-pair must retire the stored old scope");
            };
            assert!(rebound.client_operations(&scope).next().is_none());
            rebound.store(root.path()).unwrap();
            repaired.handle(MachineEvent::OutboxSaved {
                save,
                result: Ok(()),
            });
            let connected = session(&mut repaired, 13);
            for (save, snapshot) in saves(&connected) {
                snapshot.store(root.path()).unwrap();
                repaired.handle(MachineEvent::OutboxSaved {
                    save,
                    result: Ok(()),
                });
            }
            let after_pair =
                capability(&mut repaired, 13, Some(ClientServices::V1));
            assert!(exact_release_peer(&after_pair, 13, &different_pairing));
            let [DriverCommand::SaveOutbox { save, snapshot }] =
                after_pair.commands.as_slice()
            else {
                panic!(
                    "the fresh pairing only persists negotiation: {after_pair:?}"
                );
            };
            assert_eq!(
                snapshot.client_scope().as_ref(),
                Some(&different_pairing)
            );
            assert!(snapshot.is_empty());
            assert!(
                snapshot
                    .client_operations(&different_pairing)
                    .next()
                    .is_none()
            );
            snapshot.store(root.path()).unwrap();
            let stored = repaired.handle(MachineEvent::OutboxSaved {
                save: *save,
                result: Ok(()),
            });
            assert!(stored.is_empty());
            assert!(
                capability(&mut repaired, 13, Some(ClientServices::V1))
                    .is_empty()
            );
            assert!(repaired.client_operation_state(id).is_none());
        }

        #[test]
        fn client_result_consumed_does_not_acknowledge_pending_or_unknown_outcomes()
         {
            use heiko_ui_client::operation::Status;

            let command = frozen("invoice", true);
            let id = command.request().id;
            let mut live = connected_machine(7);
            capability(&mut live, 7, Some(ClientServices::V1));
            let accepted = persisted_accepted(&mut live, &[command]);
            let (mut machine, _) = RemoteMachine::boot(
                "phone".into(),
                Some(paired_credentials()),
                accepted,
                None,
            );
            session(&mut machine, 8);
            let active = capability(&mut machine, 8, Some(ClientServices::V1));
            let [(_, first, _)] = read_requests(&active)[..] else {
                panic!("read pending receipt");
            };
            assert!(
                reply(&mut machine, 8, first, id, Status::Pending).is_empty()
            );
            let (conn_id, token, _) = lookup_timer(&active).unwrap();
            let retry = machine
                .handle(MachineEvent::ClientLookupReady { conn_id, token });
            let [(_, second, _)] = read_requests(&retry)[..] else {
                panic!("retry pending receipt");
            };
            let review =
                reply(&mut machine, 8, second, id, Status::NeedsReview);
            let [(save, _)] = saves(&review)[..] else {
                panic!("needs review is recorded");
            };
            let stored = machine.handle(MachineEvent::OutboxSaved {
                save,
                result: Ok(()),
            });
            assert!(
                consumptions(&review).is_empty()
                    && consumptions(&stored).is_empty()
            );
        }
    }

    /// Regression for #67 at the #84 seam: the first outbox write fails, the
    /// second succeeds, and both edits leave on the live connection in
    /// order, without a reconnect; nothing leaves before its save.
    #[test]
    fn first_outbox_write_fails_second_succeeds_both_edits_sent_in_order() {
        let mut machine = connected_machine(7);
        let first = edit(&mut machine, 1);
        let [(save1, _)] = saves(&first)[..] else {
            panic!("one save per edit: {first:?}");
        };
        assert!(sent(&first).is_empty(), "nothing leaves before its save");

        let failed = machine.handle(MachineEvent::OutboxSaved {
            save: save1,
            result: Err("disk full".into()),
        });
        assert!(sent(&failed).is_empty(), "a failed save sends nothing");
        assert!(
            failed
                .outs
                .iter()
                .any(|o| matches!(o, RemoteOut::Alert { .. }))
        );
        assert!(
            failed
                .commands
                .iter()
                .any(|c| matches!(c, DriverCommand::WaitSaveRetry { .. }))
        );

        let second = edit(&mut machine, 2);
        let [(save2, ref snapshot)] = saves(&second)[..] else {
            panic!("one save per edit: {second:?}");
        };
        assert_eq!(snapshot.len(), 2, "the snapshot keeps the failed edit");
        let saved = machine.handle(MachineEvent::OutboxSaved {
            save: save2,
            result: Ok(()),
        });
        assert_eq!(sent(&saved), vec![(7, 1), (7, 2)]);

        // A later cumulative ACK prunes both; nothing is sent twice.
        let acked = machine.handle(MachineEvent::SessionDown {
            from: From::Session(machine.session_gen()),
            cursor: None,
            down: heiko_remote::Down::Ack { up: 2 },
        });
        assert!(sent(&acked).is_empty());
        assert!(machine.outbox().is_empty());
    }

    /// A save completion that arrives late, after the connection it was
    /// meant for is gone, sends on the connection live now; one covered by a
    /// newer save, or delivered twice, changes nothing.
    #[test]
    fn delayed_duplicate_and_covered_save_completions_are_inert() {
        let mut machine = connected_machine(3);
        let s1 = saves(&edit(&mut machine, 1))[0].0;
        let s2 = saves(&edit(&mut machine, 2))[0].0;
        // The driver coalesced both and reports the newest.
        let both = machine.handle(MachineEvent::OutboxSaved {
            save: s2,
            result: Ok(()),
        });
        assert_eq!(sent(&both), vec![(3, 1), (3, 2)]);
        for stale in [s1, s2] {
            let again = machine.handle(MachineEvent::OutboxSaved {
                save: stale,
                result: Err("late".into()),
            });
            assert!(again.is_empty(), "stale completion {stale:?}: {again:?}");
        }

        // Reconnect: the pending edits go out again on the new connection,
        // before the acknowledge-pruned snapshot is stored.
        let s3 = saves(&edit(&mut machine, 3))[0].0;
        let from = From::Session(machine.session_gen());
        machine.handle(MachineEvent::SessionDisconnected { from });
        machine.handle(MachineEvent::SessionRetryReady { from });
        let resumed = machine.handle(MachineEvent::SessionConnected {
            from,
            conn_id: 4,
            executed: DotContext::new(),
        });
        assert_eq!(sent(&resumed), vec![(4, 1), (4, 2)]);
        let late = machine.handle(MachineEvent::OutboxSaved {
            save: s3,
            result: Ok(()),
        });
        assert_eq!(sent(&late), vec![(4, 3)]);
    }

    /// A failed save is written again when its retry timer fires, and only
    /// then are its edits sent.
    #[test]
    fn failed_save_retries_on_timer_and_then_sends() {
        let mut machine = connected_machine(1);
        let s1 = saves(&edit(&mut machine, 1))[0].0;
        machine.handle(MachineEvent::OutboxSaved {
            save: s1,
            result: Err("disk full".into()),
        });
        assert_eq!(machine.durability().failures(), 1);
        let retry = machine.handle(MachineEvent::OutboxRetryReady {
            generation: machine.save_retry_generation(),
        });
        let [(s2, _)] = saves(&retry)[..] else {
            panic!("retry writes again: {retry:?}");
        };
        assert!(sent(&retry).is_empty());
        let ok = machine.handle(MachineEvent::OutboxSaved {
            save: s2,
            result: Ok(()),
        });
        assert_eq!(sent(&ok), vec![(1, 1)]);
        assert_eq!(machine.durability().failures(), 0);
        assert!(
            machine
                .handle(MachineEvent::OutboxRetryReady {
                    generation: machine.save_retry_generation()
                })
                .is_empty(),
            "a retry with nothing failed writes nothing"
        );
    }

    #[derive(Debug, Clone, Copy)]
    enum DurableOp {
        Edit,
        Complete { newest: bool, ok: bool },
        Ack,
        Reconnect,
        RetryTimer,
        Restart,
    }

    hegel::pretty_print_as_debug!(DurableOp);

    /// Model of the #84 seam over the production [`RemoteMachine`]: edits,
    /// delayed / coalesced / failed save completions, cumulative host ACKs,
    /// reconnects, retry timers, and a crash that reboots from the last
    /// stored snapshot. Every frame sent is in a stored snapshot; on each
    /// connection the host receives requests without a gap; and every edit
    /// reaches the host once the faults stop.
    #[hegel::test(test_cases = 300)]
    fn outbox_durability_model_never_sends_unstored_or_skips_an_edit(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let ops = tc.draw(
            gs::vecs(gs::sampled_from(vec![
                DurableOp::Edit,
                DurableOp::Edit,
                DurableOp::Complete {
                    newest: false,
                    ok: true,
                },
                DurableOp::Complete {
                    newest: true,
                    ok: true,
                },
                DurableOp::Complete {
                    newest: false,
                    ok: false,
                },
                DurableOp::Ack,
                DurableOp::Reconnect,
                DurableOp::RetryTimer,
                DurableOp::Restart,
            ]))
            .max_size(40),
        );

        struct World {
            machine: RemoteMachine,
            conn: u64,
            queued: std::collections::VecDeque<(SaveId, Outbox)>,
            /// `outbox.cbor` as last committed.
            disk: Outbox,
            /// The newest request any committed snapshot held.
            stored_high: u64,
            /// What the host received, per connection.
            host: std::collections::BTreeMap<u64, Vec<u64>>,
            /// Highest id the host took (it ACKs cumulatively).
            taken: u64,
            pushed: Vec<u64>,
        }

        impl World {
            fn absorb(&mut self, step: MachineStep) {
                for command in step.commands {
                    match command {
                        DriverCommand::SaveOutbox { save, snapshot } => {
                            self.queued.push_back((save, snapshot));
                        }
                        DriverCommand::SendUps { conn_id, ups } => {
                            if conn_id != self.conn {
                                continue;
                            }
                            let got = self.host.entry(conn_id).or_default();
                            for up in ups {
                                let id = up.id().unwrap();
                                assert!(
                                    self.stored_high >= id,
                                    "sent #{id} before a stored snapshot held it"
                                );
                                if let Some(&prev) = got.last() {
                                    assert_eq!(
                                        id,
                                        prev + 1,
                                        "gap on {conn_id}"
                                    );
                                } else {
                                    assert!(
                                        id <= self.taken + 1,
                                        "first frame #{id} on {conn_id} skips \
                                         #{}",
                                        self.taken + 1
                                    );
                                }
                                got.push(id);
                            }
                        }
                        _ => {}
                    }
                }
            }

            fn reconnect(&mut self) {
                let from = From::Session(self.machine.session_gen());
                let step = self
                    .machine
                    .handle(MachineEvent::SessionDisconnected { from });
                self.absorb(step);
                let step = self
                    .machine
                    .handle(MachineEvent::SessionRetryReady { from });
                self.absorb(step);
                self.conn += 1;
                let mut executed = DotContext::new();
                let replica = self.machine.outbox().replica();
                for id in 1..=self.taken {
                    executed.insert(heiko_remote::Dot::new(replica, id));
                }
                let step =
                    self.machine.handle(MachineEvent::SessionConnected {
                        from,
                        conn_id: self.conn,
                        executed,
                    });
                self.absorb(step);
            }

            fn complete(&mut self, newest: bool, ok: bool) {
                let Some(mut next) = self.queued.pop_front() else {
                    return;
                };
                if newest {
                    while let Some(more) = self.queued.pop_front() {
                        next = more;
                    }
                }
                let (save, snapshot) = next;
                if ok {
                    self.stored_high =
                        self.stored_high.max(newest_pending(&snapshot));
                    self.disk = snapshot;
                }
                let result = if ok { Ok(()) } else { Err("disk".into()) };
                let step = self
                    .machine
                    .handle(MachineEvent::OutboxSaved { save, result });
                self.absorb(step);
            }

            fn ack(&mut self) {
                let Some(&top) =
                    self.host.get(&self.conn).and_then(|got| got.last())
                else {
                    return;
                };
                self.taken = self.taken.max(top);
                let from = From::Session(self.machine.session_gen());
                let step = self.machine.handle(MachineEvent::SessionDown {
                    from,
                    cursor: None,
                    down: heiko_remote::Down::Ack { up: self.taken },
                });
                self.absorb(step);
            }
        }

        let mut world = World {
            machine: connected_machine(1),
            conn: 1,
            queued: Default::default(),
            disk: Outbox::with_replica(ReplicaId::from_bytes([9; 16])),
            stored_high: 0,
            host: Default::default(),
            taken: 0,
            pushed: Vec::new(),
        };
        let mut n = 0;
        for op in ops {
            match op {
                DurableOp::Edit => {
                    n += 1;
                    let step = edit(&mut world.machine, n);
                    world.pushed.push(newest_pending(world.machine.outbox()));
                    world.absorb(step);
                }
                DurableOp::Complete { newest, ok } => {
                    world.complete(newest, ok);
                }
                DurableOp::Ack => world.ack(),
                DurableOp::Reconnect => world.reconnect(),
                DurableOp::RetryTimer => {
                    let step =
                        world.machine.handle(MachineEvent::OutboxRetryReady {
                            generation: world.machine.save_retry_generation(),
                        });
                    world.absorb(step);
                }
                DurableOp::Restart => {
                    // Crash: memory and queued writes are gone; boot again
                    // from the committed bytes only.
                    world.queued.clear();
                    let stored = world.disk.clone();
                    world.pushed.retain(|id| *id <= world.stored_high);
                    let (machine, step) = RemoteMachine::boot(
                        "phone".into(),
                        Some(paired_credentials()),
                        stored,
                        None,
                    );
                    world.machine = machine;
                    world.absorb(step);
                    world.conn += 1;
                    let from = From::Session(world.machine.session_gen());
                    let mut executed = DotContext::new();
                    let replica = world.machine.outbox().replica();
                    for id in 1..=world.taken {
                        executed.insert(heiko_remote::Dot::new(replica, id));
                    }
                    let step =
                        world.machine.handle(MachineEvent::SessionConnected {
                            from,
                            conn_id: world.conn,
                            executed,
                        });
                    world.absorb(step);
                }
            }
        }

        // Faults stop: every write succeeds, the host ACKs what it got.
        for _ in 0..4 {
            let step = world.machine.handle(MachineEvent::OutboxRetryReady {
                generation: world.machine.save_retry_generation(),
            });
            world.absorb(step);
            while !world.queued.is_empty() {
                world.complete(false, true);
            }
            world.ack();
        }
        let received: std::collections::BTreeSet<u64> =
            world.host.values().flatten().copied().collect();
        for id in &world.pushed {
            assert!(
                received.contains(id),
                "edit #{id} never reached the host: {:?}",
                world.host
            );
        }
        assert!(world.machine.outbox().is_empty());
    }

    /// Regression for #64: delivering valid seq N, an outer-valid but
    /// unreadable numbered payload N+1, then a valid payload N+2 must NOT
    /// advance the replay cursor past N (reconnect must resume from N, never
    /// claiming N+1 or N+2 were applied) and must surface an actionable
    /// incompatibility error.
    #[test]
    fn unreadable_numbered_update_does_not_advance_cursor_past_last_valid() {
        let feed = ReplicaId::from_bytes([7; 16]);
        let creds = Credentials {
            version: 1,
            host_id: ReplicaId::from_bytes([1; 16]),
            host: "desk".into(),
            address: "127.0.0.1:7443".parse().unwrap(),
            fingerprint: Fingerprint([2; 32]),
            device: "d".repeat(22),
            token: "t".repeat(43),
        };
        let (mut machine, _) = RemoteMachine::boot(
            "phone".into(),
            Some(creds.clone()),
            Outbox::with_replica(ReplicaId::from_bytes([9; 16])),
            None,
        );
        let session = From::Session(machine.session_gen());
        machine.handle(MachineEvent::SessionConnected {
            from: session,
            conn_id: 1,
            executed: DotContext::new(),
        });

        // Seq 10: valid numbered update.
        let valid_n = heiko_remote::Payload::encode_wire(
            &crate::update::HostUpdate::Snapshot(Box::default()),
        )
        .unwrap();
        let step_n = machine.handle(MachineEvent::SessionDown {
            from: session,
            cursor: Some(heiko_remote::FeedCursor { feed, seq: 10 }),
            down: heiko_remote::Down::Snapshot {
                seq: 10,
                bodies: vec![valid_n],
            },
        });
        assert!(step_n.outs.iter().any(|o| matches!(
            o,
            RemoteOut::Host(crate::update::HostUpdate::Snapshot(_))
        )));
        assert_eq!(
            machine.last_cursor(),
            Some(heiko_remote::FeedCursor { feed, seq: 10 })
        );

        // Seq 11: outer-valid Down::Message with unreadable inner CBOR payload.
        let bad_payload = heiko_remote::Payload::new(vec![0xff, 0xfe, 0xfd]);
        let step_bad = machine.handle(MachineEvent::SessionDown {
            from: session,
            cursor: Some(heiko_remote::FeedCursor { feed, seq: 11 }),
            down: heiko_remote::Down::Message {
                seq: 11,
                body: bad_payload,
            },
        });
        assert_eq!(
            machine.last_cursor(),
            Some(heiko_remote::FeedCursor { feed, seq: 10 }),
            "cursor must not advance past unreadable seq 11"
        );
        assert!(
            step_bad
                .commands
                .iter()
                .any(|c| matches!(c, DriverCommand::AbortSession)),
            "unreadable numbered update must abort the live connection"
        );
        assert!(
            step_bad
                .outs
                .iter()
                .any(|o| matches!(o, RemoteOut::Alert { .. })),
            "unreadable numbered update must surface an actionable alert"
        );
        assert!(
            matches!(machine.session_state(), SessionState::BackingOff { .. }),
            "machine must transition to BackingOff for defined recovery"
        );

        // Seq 12: valid numbered update arriving right after must be ignored
        // and must NOT advance the cursor to 12.
        let valid_n2 = heiko_remote::Payload::encode_wire(
            &crate::update::HostUpdate::Titled {
                run: heiko_agent::tool::RunId("r1".into()),
                title: "after gap".into(),
            },
        )
        .unwrap();
        let step_n2 = machine.handle(MachineEvent::SessionDown {
            from: session,
            cursor: Some(heiko_remote::FeedCursor { feed, seq: 12 }),
            down: heiko_remote::Down::Message {
                seq: 12,
                body: valid_n2,
            },
        });
        assert!(step_n2.is_empty());
        assert_eq!(
            machine.last_cursor(),
            Some(heiko_remote::FeedCursor { feed, seq: 10 }),
            "cursor must remain at seq 10 after seq 12"
        );

        // Reconnect must request resume from seq 10 (never 11 or 12).
        let retry =
            machine.handle(MachineEvent::SessionRetryReady { from: session });
        assert!(
            retry.commands.iter().any(|c| matches!(
                c,
                DriverCommand::ConnectSession { last_seq, .. }
                    if *last_seq == Some(heiko_remote::FeedCursor { feed, seq: 10 })
            )),
            "reconnect must resume from seq 10, got {:?}",
            retry.commands
        );
    }

    /// Regression for #64: a failed or partially unreadable snapshot must NOT
    /// apply partial bodies or set a resume cursor.
    #[test]
    fn incomplete_or_unreadable_snapshot_never_sets_resume_cursor() {
        let feed = ReplicaId::from_bytes([8; 16]);
        let creds = Credentials {
            version: 1,
            host_id: ReplicaId::from_bytes([1; 16]),
            host: "desk".into(),
            address: "127.0.0.1:7443".parse().unwrap(),
            fingerprint: Fingerprint([2; 32]),
            device: "d".repeat(22),
            token: "t".repeat(43),
        };
        let (mut machine, _) = RemoteMachine::boot(
            "phone".into(),
            Some(creds),
            Outbox::with_replica(ReplicaId::from_bytes([9; 16])),
            None,
        );
        let session = From::Session(machine.session_gen());
        machine.handle(MachineEvent::SessionConnected {
            from: session,
            conn_id: 1,
            executed: DotContext::new(),
        });

        let good_body = heiko_remote::Payload::encode_wire(
            &crate::update::HostUpdate::Snapshot(Box::default()),
        )
        .unwrap();
        let bad_body = heiko_remote::Payload::new(vec![0xff, 0x00, 0xaa]);
        let step = machine.handle(MachineEvent::SessionDown {
            from: session,
            cursor: Some(heiko_remote::FeedCursor { feed, seq: 5 }),
            down: heiko_remote::Down::Snapshot {
                seq: 5,
                bodies: vec![good_body, bad_body],
            },
        });
        assert!(
            !step.outs.iter().any(|o| matches!(o, RemoteOut::Host(_))),
            "partial snapshot bodies must not be applied"
        );
        assert_eq!(
            machine.last_cursor(),
            None,
            "failed snapshot must not set a resume cursor"
        );
    }

    /// Property test for #64: across arbitrary sequences of valid and
    /// unreadable numbered frames on a feed, `last_cursor()` is always equal
    /// to the highest contiguous prefix of valid updates applied and never
    /// advances past the first unreadable frame.
    #[hegel::test(test_cases = 150)]
    fn replay_cursor_never_advances_past_unreadable_numbered_frame(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let feed = ReplicaId::from_bytes([11; 16]);
        let creds = Credentials {
            version: 1,
            host_id: ReplicaId::from_bytes([1; 16]),
            host: "desk".into(),
            address: "127.0.0.1:7443".parse().unwrap(),
            fingerprint: Fingerprint([2; 32]),
            device: "d".repeat(22),
            token: "t".repeat(43),
        };
        let (mut machine, _) = RemoteMachine::boot(
            "phone".into(),
            Some(creds),
            Outbox::with_replica(ReplicaId::from_bytes([9; 16])),
            None,
        );
        let session = From::Session(machine.session_gen());
        machine.handle(MachineEvent::SessionConnected {
            from: session,
            conn_id: 1,
            executed: DotContext::new(),
        });

        let flags: Vec<bool> =
            tc.draw(gs::vecs(gs::booleans()).min_size(1).max_size(15));
        let mut expected_cursor: Option<heiko_remote::FeedCursor> = None;
        let mut hit_unreadable = false;

        for (idx, is_valid) in flags.into_iter().enumerate() {
            let seq = (idx as u64) + 1;
            let cursor = heiko_remote::FeedCursor { feed, seq };
            let body = if is_valid {
                heiko_remote::Payload::encode_wire(
                    &crate::update::HostUpdate::Titled {
                        run: heiko_agent::tool::RunId(
                            format!("r-{seq}").into(),
                        ),
                        title: format!("t-{seq}"),
                    },
                )
                .unwrap()
            } else {
                heiko_remote::Payload::new(vec![0xff, 0xfe, seq as u8])
            };
            machine.handle(MachineEvent::SessionDown {
                from: session,
                cursor: Some(cursor),
                down: heiko_remote::Down::Message { seq, body },
            });
            if !hit_unreadable {
                if is_valid {
                    expected_cursor = Some(cursor);
                } else {
                    hit_unreadable = true;
                }
            }
            assert_eq!(
                machine.last_cursor(),
                expected_cursor,
                "cursor diverged at seq {seq} (is_valid={is_valid}, hit_unreadable={hit_unreadable})"
            );
        }
    }

    /// Regression for #66: live incremental run changes (`HostUpdate::Event`
    /// streaming text + terminal `Done`, and `HostUpdate::Titled`) must emit
    /// `RemoteOut::PersistReplica` so an offline restart retains current
    /// transcript and terminal state.
    #[test]
    fn incremental_run_events_and_titles_request_replica_persistence() {
        let feed = ReplicaId::from_bytes([12; 16]);
        let creds = Credentials {
            version: 1,
            host_id: ReplicaId::from_bytes([1; 16]),
            host: "desk".into(),
            address: "127.0.0.1:7443".parse().unwrap(),
            fingerprint: Fingerprint([2; 32]),
            device: "d".repeat(22),
            token: "t".repeat(43),
        };
        let (mut machine, _) = RemoteMachine::boot(
            "phone".into(),
            Some(creds),
            Outbox::with_replica(ReplicaId::from_bytes([9; 16])),
            None,
        );
        let session = From::Session(machine.session_gen());
        machine.handle(MachineEvent::SessionConnected {
            from: session,
            conn_id: 1,
            executed: DotContext::new(),
        });

        let run_id = heiko_agent::tool::RunId("run-live".into());
        let updates = [
            crate::update::HostUpdate::Event(
                heiko_agent::event::RunEvent::TextDelta {
                    run: run_id.clone(),
                    parent: None,
                    delta: "hello streamed".into(),
                },
            ),
            crate::update::HostUpdate::Titled {
                run: run_id.clone(),
                title: "Streamed Title".into(),
            },
            crate::update::HostUpdate::Event(
                heiko_agent::event::RunEvent::RunEnd {
                    run: run_id,
                    parent: None,
                    stop: heiko_agent::event::StopReason::Stop,
                    cost: 0.0,
                },
            ),
        ];

        for (i, update) in updates.into_iter().enumerate() {
            assert!(
                persists_replica(&update),
                "expected persists_replica=true for {update:?}"
            );
            let seq = (i as u64) + 1;
            let body = heiko_remote::Payload::encode_wire(&update).unwrap();
            let step = machine.handle(MachineEvent::SessionDown {
                from: session,
                cursor: Some(heiko_remote::FeedCursor { feed, seq }),
                down: heiko_remote::Down::Message { seq, body },
            });
            assert!(
                step.outs
                    .iter()
                    .any(|o| matches!(o, RemoteOut::PersistReplica)),
                "expected RemoteOut::PersistReplica for {update:?}"
            );
        }
    }

    /// Property test for #66: any `HostUpdate` that mutates `Synced` when
    /// applied must be classified as `persists_replica(&update) == true`.
    #[hegel::test(test_cases = 100)]
    fn any_host_update_mutating_synced_requests_replica_persistence(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;
        use heiko_agent::{
            event::{RunEvent, StopReason},
            tool::RunId,
        };

        let run_id = RunId("run-1".into());
        let mut synced = crate::workspace::Synced::default();
        synced.runs.push(crate::view::RunView::new(
            run_id.clone(),
            "Initial",
            "agent",
            "model",
        ));
        let mut flows = crate::workspace::RunFlows::default();
        let mut hlc =
            heiko_crdt::dot::HlcClock::new(ReplicaId::from_bytes([5; 16]));

        let updates_count =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(10));
        for i in 0..updates_count {
            let update = match tc.draw(gs::integers::<u8>().max_value(7)) {
                0 => crate::update::HostUpdate::Event(RunEvent::TextDelta {
                    run: run_id.clone(),
                    parent: None,
                    delta: format!("tok-{i}"),
                }),
                1 => crate::update::HostUpdate::Event(RunEvent::RunEnd {
                    run: run_id.clone(),
                    parent: None,
                    stop: StopReason::Stop,
                    cost: 0.01,
                }),
                2 => crate::update::HostUpdate::Titled {
                    run: run_id.clone(),
                    title: format!("Title {i}"),
                },
                3 => crate::update::HostUpdate::Reasoned {
                    run: run_id.clone(),
                    secs: i as u64 + 1,
                    answered: true,
                },
                4 => crate::update::HostUpdate::Steered {
                    run: run_id.clone(),
                    text: format!("steer-{i}"),
                    request: None,
                },
                5 => crate::update::HostUpdate::BranchKept(run_id.clone()),
                6 => crate::update::HostUpdate::Alert {
                    title: "info".into(),
                    message: "ephemeral".into(),
                },
                _ => crate::update::HostUpdate::RootHeartbeat {
                    generation: 1,
                    root: heiko_crdt::merkle::RootDigest::default(),
                },
            };
            let before = synced.clone();
            synced.apply_update(
                &mut flows,
                &mut hlc,
                1_000 + i as u64,
                &update,
            );
            if synced != before {
                assert!(
                    persists_replica(&update),
                    "update mutated Synced but persists_replica returned false: {update:?}"
                );
            }
        }
    }

    #[hegel::test(test_cases = 100)]
    fn outbox_preserves_monotonic_ids_across_acks_clears_and_reloads(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let dir = tempfile::tempdir().unwrap();
        let mut outbox = Outbox::load(dir.path());
        let replica = outbox.replica();
        let mut highest_id = 0u64;
        let mut expected_pending: Vec<heiko_remote::Up> = Vec::new();
        let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(20));

        for step in 0..steps {
            match tc.draw(gs::integers::<u8>().max_value(3)) {
                0 | 1 => {
                    let body =
                        heiko_remote::Payload::encode_wire(&(step as u64))
                            .unwrap();
                    let up = outbox.push(body);
                    let heiko_remote::Up::Up { id, .. } = &up else {
                        panic!("expected Up::Up");
                    };
                    assert!(
                        *id > highest_id,
                        "Up id must strictly increase ({id} <= {highest_id})"
                    );
                    highest_id = *id;
                    expected_pending.push(up);
                }
                2 => {
                    let ack_id = tc
                        .draw(gs::integers::<u64>().max_value(highest_id + 2));
                    outbox.taken(ack_id);
                    expected_pending.retain(|u| match u {
                        heiko_remote::Up::Up { id, .. } => *id > ack_id,
                        _ => false,
                    });
                }
                _ => {
                    outbox.store(dir.path()).unwrap();
                    outbox = Outbox::load_existing(dir.path())
                        .expect("persisted outbox must reload");
                    assert_eq!(outbox.replica(), replica);
                }
            }
            let actual_pending: Vec<heiko_remote::Up> =
                outbox.pending().collect();
            assert_eq!(actual_pending, expected_pending);
        }
    }

    #[hegel::test(test_cases = 60)]
    fn multi_phone_outbox_and_crdt_converge_under_drops_duplicates_and_reordering(
        tc: hegel::TestCase,
    ) {
        use std::collections::BTreeMap;

        use hegel::generators as gs;
        use heiko_crdt::{
            HlcClock,
            JoinSemilattice,
            NibblePrefix,
            dot::{Dot, DotContext, ReplicaId},
            sync::{Domain, reconcile_merkle_reply},
        };
        use heiko_remote::outbox::Outbox;

        use crate::{class_a::ClassAState, class_b::ClassBMerkle};

        let phone_count =
            tc.draw(gs::integers::<usize>().min_value(2).max_value(3));
        let host_id = ReplicaId::random();
        let mut host_crdt = ClassAState::new();
        let mut host_executed = DotContext::new();
        let mut host_class_b = ClassBMerkle::default();
        let mut execution_counts: BTreeMap<(ReplicaId, u64), usize> =
            BTreeMap::new();

        struct PhoneSim {
            outbox: Outbox,
            clock: HlcClock,
            crdt: ClassAState,
            class_b: ClassBMerkle,
            pushed_ids: Vec<u64>,
        }

        let mut phones: Vec<PhoneSim> = (0..phone_count)
            .map(|_| {
                let replica = ReplicaId::random();
                let mut outbox = Outbox::with_replica(replica);
                outbox.bind_host(host_id);
                PhoneSim {
                    outbox,
                    clock: HlcClock::new(replica),
                    crdt: ClassAState::new(),
                    class_b: ClassBMerkle::default(),
                    pushed_ids: Vec::new(),
                }
            })
            .collect();

        let mut up_bag: Vec<(ReplicaId, u64, Vec<u8>)> = Vec::new();
        let mut ack_bag: Vec<(usize, DotContext)> = Vec::new();
        let mut crdt_bag: Vec<(Option<usize>, ClassAState)> = Vec::new();

        let steps = tc.draw(gs::integers::<usize>().min_value(5).max_value(25));
        for step in 0..steps {
            match tc.draw(gs::integers::<u8>().max_value(4)) {
                0 | 1 => {
                    let p = tc.draw(
                        gs::integers::<usize>().max_value(phone_count - 1),
                    );
                    let key = format!("k{}", step % 4);
                    let val = serde_json::json!(format!("p{p}-s{step}"));
                    let replica = phones[p].outbox.replica();
                    let ts = phones[p].clock.tick(1_000 + step as u64);
                    phones[p].crdt.set_ui(
                        "heiko-goal",
                        &key,
                        Some(val),
                        replica,
                        ts,
                    );
                    let body = heiko_remote::Payload::encode_wire(&(
                        p as u64,
                        step as u64,
                    ))
                    .unwrap();
                    let heiko_remote::Up::Up { id, body } =
                        phones[p].outbox.push(body)
                    else {
                        panic!("expected Up::Up");
                    };
                    phones[p].pushed_ids.push(id);
                    let copies = tc.draw(gs::integers::<usize>().max_value(2));
                    for _ in 0..copies {
                        up_bag.push((replica, id, body.as_ref().to_vec()));
                    }
                    if tc.draw(gs::booleans()) {
                        let snap = phones[p].crdt.clone();
                        crdt_bag.push((None, snap));
                    }
                }
                2 if !up_bag.is_empty() => {
                    let idx = tc.draw(
                        gs::integers::<usize>().max_value(up_bag.len() - 1),
                    );
                    let (replica, id, bytes) = up_bag.remove(idx);
                    let dot = Dot {
                        replica,
                        counter: id,
                    };
                    if !host_executed.contains(dot) {
                        host_executed.insert(dot);
                        *execution_counts.entry((replica, id)).or_insert(0) +=
                            1;
                        let run_key = format!("{replica:?}-{id}");
                        host_class_b.runs.insert(run_key.into_bytes(), bytes);
                    }
                    if let Some(p_idx) = phones
                        .iter()
                        .position(|ph| ph.outbox.replica() == replica)
                        && tc.draw(gs::booleans())
                    {
                        ack_bag.push((p_idx, host_executed.clone()));
                    }
                }
                3 if !ack_bag.is_empty() => {
                    let idx = tc.draw(
                        gs::integers::<usize>().max_value(ack_bag.len() - 1),
                    );
                    let (p_idx, executed) = ack_bag.remove(idx);
                    phones[p_idx].outbox.acknowledge(&executed);
                }
                4 if !crdt_bag.is_empty() => {
                    let idx = tc.draw(
                        gs::integers::<usize>().max_value(crdt_bag.len() - 1),
                    );
                    let (target, delta) = crdt_bag.remove(idx);
                    match target {
                        None => {
                            host_crdt.join(delta);
                            let snap = host_crdt.clone();
                            for p_idx in 0..phone_count {
                                if tc.draw(gs::booleans()) {
                                    crdt_bag.push((Some(p_idx), snap.clone()));
                                }
                            }
                        }
                        Some(p_idx) => {
                            phones[p_idx].crdt.join(delta);
                        }
                    }
                }
                _ => {
                    if !up_bag.is_empty() {
                        up_bag.pop();
                    }
                }
            }

            for (&dot_key, &count) in &execution_counts {
                assert_eq!(
                    count, 1,
                    "command {dot_key:?} executed {count} times under duplicates/reordering"
                );
            }
        }

        for phone in &mut phones {
            let replica = phone.outbox.replica();
            for frame in phone.outbox.pending() {
                if let heiko_remote::Up::Up { id, body } = frame {
                    let dot = Dot {
                        replica,
                        counter: id,
                    };
                    if !host_executed.contains(dot) {
                        host_executed.insert(dot);
                        *execution_counts.entry((replica, id)).or_insert(0) +=
                            1;
                        let run_key = format!("{replica:?}-{id}");
                        host_class_b.runs.insert(
                            run_key.into_bytes(),
                            body.as_ref().to_vec(),
                        );
                    }
                }
            }
            phone.outbox.acknowledge(&host_executed);
            assert!(
                phone.outbox.pending().next().is_none(),
                "phone still had pending outbox entries after ack"
            );
            host_crdt.join(phone.crdt.clone());
        }

        for phone in &phones {
            let replica = phone.outbox.replica();
            for &id in &phone.pushed_ids {
                assert_eq!(
                    execution_counts.get(&(replica, id)),
                    Some(&1),
                    "pushed command ({replica:?}, {id}) not executed exactly once"
                );
            }
        }

        for phone in &mut phones {
            phone.crdt.join(host_crdt.clone());
            assert_eq!(phone.crdt, host_crdt);

            for domain in [Domain::Catalog, Domain::Runs, Domain::Views] {
                let mut probes = vec![NibblePrefix::root()];
                let mut rounds = 0usize;
                while !probes.is_empty() {
                    rounds += 1;
                    assert!(
                        rounds <= 32,
                        "Merkle sync oscillated on {domain:?}"
                    );
                    let answers = host_class_b.answer_probe(domain, &probes);
                    let step = reconcile_merkle_reply(
                        phone.class_b.map_mut(domain),
                        &answers,
                    );
                    if !step.fetch_keys.is_empty() {
                        let (entries, deleted) =
                            host_class_b.answer_fetch(domain, &step.fetch_keys);
                        phone.class_b.apply_put(domain, entries, &deleted);
                    }
                    probes = step.next_probes;
                }
            }
            assert_eq!(
                phone.class_b.catalog.root(),
                host_class_b.catalog.root()
            );
            assert_eq!(phone.class_b.runs.root(), host_class_b.runs.root());
            assert_eq!(phone.class_b.views.root(), host_class_b.views.root());
        }
    }
}

/// The phone's Outbox (ADR 0081): what waits for the computer, as the
/// interface is told it, against a model of the outbox.
#[cfg(test)]
mod outbox_view_tests {
    use std::collections::BTreeMap;

    use hegel::{TestCase, generators as gs};
    use heiko_agent::tool::RunId;
    use heiko_remote::{
        Credentials,
        DotContext,
        Down,
        Fingerprint,
        ReplicaId,
        outbox::Outbox,
    };

    use super::*;
    use crate::{
        WorkspaceEvent,
        pairing::{PairRequest, PairingUpdate, Waiting},
    };

    fn credentials(host: u8) -> Credentials {
        Credentials {
            version: 1,
            host_id: ReplicaId::from_bytes([host; 16]),
            host: "desk".into(),
            address: "127.0.0.1:7443".parse().unwrap(),
            fingerprint: Fingerprint([2; 32]),
            device: "d".repeat(22),
            token: "t".repeat(43),
        }
    }

    /// Handles `event` as the phone does with a disk that stores every
    /// save: each save the step asks for completes, and what that sends
    /// joins the step.
    fn handle(machine: &mut RemoteMachine, event: MachineEvent) -> MachineStep {
        let mut step = machine.handle(event);
        let mut next = 0;
        while next < step.commands.len() {
            if let DriverCommand::SaveOutbox { save, .. } = step.commands[next]
            {
                let saved = machine.handle(MachineEvent::OutboxSaved {
                    save,
                    result: Ok(()),
                });
                step.outs.extend(saved.outs);
                step.commands.extend(saved.commands);
            }
            next += 1;
        }
        step
    }

    fn boot(outbox: Outbox) -> RemoteMachine {
        RemoteMachine::boot("phone".into(), Some(credentials(1)), outbox, None)
            .0
    }

    fn stop(run: &str) -> MachineEvent {
        MachineEvent::Workspace(WorkspaceEvent::Cancel {
            run: RunId(run.into()),
        })
    }

    fn connect(machine: &mut RemoteMachine, conn_id: u64) -> MachineStep {
        let from = From::Session(machine.session_gen());
        handle(
            machine,
            MachineEvent::SessionConnected {
                from,
                conn_id,
                executed: DotContext::new(),
            },
        )
    }

    fn disconnect(machine: &mut RemoteMachine) -> MachineStep {
        let from = From::Session(machine.session_gen());
        handle(machine, MachineEvent::SessionDisconnected { from })
    }

    fn ack(machine: &mut RemoteMachine, up: u64) -> MachineStep {
        let from = From::Session(machine.session_gen());
        handle(
            machine,
            MachineEvent::SessionDown {
                from,
                cursor: None,
                down: Down::Ack { up },
            },
        )
    }

    /// The last list of waiting requests `step` tells the interface.
    fn told(step: &MachineStep) -> Option<Vec<Waiting>> {
        step.outs.iter().rev().find_map(|out| match out {
            RemoteOut::Pairing(PairingUpdate::Unsent(list)) => {
                Some(list.clone())
            }
            _ => None,
        })
    }

    struct Model {
        machine: RemoteMachine,
        /// Waiting request numbers, oldest first, with their sends.
        waiting: Vec<(u64, u32)>,
        last: u64,
        conn: u64,
    }

    impl Model {
        fn check(&self, step: &MachineStep) {
            let view: Vec<(u64, u32)> = self
                .machine
                .waiting()
                .iter()
                .map(|w| (w.id, w.sends))
                .collect();
            assert_eq!(view, self.waiting);
            if let Some(list) = told(step) {
                assert_eq!(list, self.machine.waiting(), "told what waits now");
            }
            for waiting in self.machine.waiting() {
                assert_eq!(waiting.what, "Stop the run");
                assert!(waiting.run.is_some());
            }
        }

        fn connected(&self) -> bool {
            self.machine.active_connection().is_some()
        }
    }

    #[hegel::state_machine]
    impl Model {
        #[rule(weight = 4)]
        fn act(&mut self, tc: TestCase) {
            let run = tc.draw(gs::integers::<u8>().max_value(3));
            let step = handle(&mut self.machine, stop(&format!("run-{run}")));
            self.last += 1;
            let sent = u32::from(self.connected());
            self.waiting.push((self.last, sent));
            assert!(told(&step).is_some(), "a new request is told");
            self.check(&step);
        }

        #[rule(weight = 2)]
        fn connect(&mut self, _tc: TestCase) {
            if !matches!(
                self.machine.session_state(),
                SessionState::Connecting { .. }
            ) {
                return;
            }
            self.conn += 1;
            let step = connect(&mut self.machine, self.conn);
            for (_, sends) in &mut self.waiting {
                *sends += 1;
            }
            self.check(&step);
        }

        #[rule(weight = 2)]
        fn disconnect(&mut self, _tc: TestCase) {
            if !self.connected() {
                return;
            }
            let step = disconnect(&mut self.machine);
            self.check(&step);
        }

        #[rule(weight = 2)]
        fn retry(&mut self, tc: TestCase) {
            let from = From::Session(self.machine.session_gen());
            let step = if tc.draw(gs::booleans()) {
                handle(
                    &mut self.machine,
                    MachineEvent::SessionRetryReady { from },
                )
            } else {
                handle(
                    &mut self.machine,
                    MachineEvent::Workspace(WorkspaceEvent::Pair(
                        PairRequest::Retry,
                    )),
                )
            };
            self.check(&step);
        }

        #[rule(weight = 3)]
        fn take(&mut self, tc: TestCase) {
            if !self.connected() || self.waiting.is_empty() {
                return;
            }
            let at = tc.draw(
                gs::integers::<usize>().max_value(self.waiting.len() - 1),
            );
            let up = self.waiting[at].0;
            let step = ack(&mut self.machine, up);
            self.waiting.retain(|(id, _)| *id > up);
            self.check(&step);
        }

        #[rule(weight = 2)]
        fn discard(&mut self, tc: TestCase) {
            let id = tc.draw(gs::integers::<u64>().max_value(self.last + 1));
            let was = self.waiting.iter().any(|(waiting, _)| *waiting == id);
            let step = handle(
                &mut self.machine,
                MachineEvent::Workspace(WorkspaceEvent::Pair(
                    PairRequest::Discard(id),
                )),
            );
            let saved = step
                .commands
                .iter()
                .any(|c| matches!(c, DriverCommand::SaveOutbox { .. }));
            assert_eq!(saved, was, "only a waiting request is saved away");
            self.waiting.retain(|(waiting, _)| *waiting != id);
            assert!(told(&step).is_some());
            self.check(&step);
        }
    }

    #[hegel::test(test_cases = 150)]
    fn the_outbox_view_matches_what_waits_and_how_often_it_was_sent(
        tc: TestCase,
    ) {
        let machine =
            boot(Outbox::with_replica(ReplicaId::from_bytes([9; 16])));
        hegel::stateful::machine(Model {
            machine,
            waiting: Vec::new(),
            last: 0,
            conn: 0,
        })
        .steps(30)
        .run(tc);
    }

    /// A request the computer keeps refusing shows how often it went, and
    /// discarding it lets the ones behind it through.
    #[test]
    fn a_refused_request_is_counted_and_discarding_it_frees_the_rest() {
        let mut machine =
            boot(Outbox::with_replica(ReplicaId::from_bytes([9; 16])));
        handle(&mut machine, stop("a"));
        handle(&mut machine, stop("b"));
        for conn in 1..=3 {
            connect(&mut machine, conn);
            disconnect(&mut machine);
            let from = From::Session(machine.session_gen());
            handle(&mut machine, MachineEvent::SessionRetryReady { from });
        }
        let sends: Vec<(u64, u32)> =
            machine.waiting().iter().map(|w| (w.id, w.sends)).collect();
        assert_eq!(sends, [(1, 3), (2, 3)]);

        let step = handle(
            &mut machine,
            MachineEvent::Workspace(WorkspaceEvent::Pair(
                PairRequest::Discard(1),
            )),
        );
        assert_eq!(told(&step).unwrap().len(), 1);
        let step = connect(&mut machine, 4);
        let sent: Vec<u64> = step
            .commands
            .iter()
            .filter_map(|c| match c {
                DriverCommand::SendUps { ups: frames, .. } => {
                    Some(frames.iter().map(|frame| frame.id().unwrap_or(0)))
                }
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(sent, [2], "the discarded request is never sent again");
        ack(&mut machine, 2);
        assert!(machine.waiting().is_empty());
    }

    /// Requests made for another computer are dropped when the phone
    /// pairs with a new one, and the person is told how many.
    #[test]
    fn requests_for_another_computer_are_dropped_with_an_alert() {
        let mut outbox = Outbox::with_replica(ReplicaId::from_bytes([9; 16]));
        outbox.bind_host(ReplicaId::from_bytes([5; 16]));
        outbox.push(heiko_remote::Payload::encode_wire(&"x").unwrap());
        outbox.push(heiko_remote::Payload::encode_wire(&"y").unwrap());
        let (machine, step) = RemoteMachine::boot(
            "phone".into(),
            Some(credentials(1)),
            outbox,
            None,
        );
        assert!(machine.waiting().is_empty());
        assert!(step.outs.iter().any(|out| matches!(
            out,
            RemoteOut::Alert { title, .. } if title == "2 requests were not sent"
        )));
    }

    /// What a request asks, in words.
    #[test]
    fn waiting_requests_say_what_they_ask() {
        let mut machine =
            boot(Outbox::with_replica(ReplicaId::from_bytes([9; 16])));
        handle(
            &mut machine,
            MachineEvent::Workspace(WorkspaceEvent::CloseRun {
                run: RunId("r".into()),
                class_a: None,
            }),
        );
        handle(
            &mut machine,
            MachineEvent::Workspace(WorkspaceEvent::Pair(PairRequest::Name(
                "Pixel".into(),
            ))),
        );
        let what: BTreeMap<u64, String> = machine
            .waiting()
            .into_iter()
            .map(|w| (w.id, w.what))
            .collect();
        assert_eq!(what[&1], "Close the run");
        assert_eq!(what[&2], "Name this phone “Pixel”");
    }
}
