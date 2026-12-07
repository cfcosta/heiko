//! A phone that pairs with another computer leaves behind what it asked
//! of the one before: a request made for one computer never reaches
//! another.
//!
//! Also verifies [`heiko_ui_remote::remote::RemoteMachine`] against an
//! independent reference oracle under `#[hegel::state_machine]`, pinning stale
//! generation filtering, `TRIES` consecutive failure tracking, durable outbox
//! sequencing and `Taken(ack)` pruning, QR vs typed fingerprint trust pairing,
//! revocation/forget cleanup, and Class A / Class B BLAKE3 Merkle triggers.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use gpui::{Entity, TestAppContext, VisualTestContext};
use hegel::{TestCase, generators as gs};
use heiko_agent::tool::RunId;
use heiko_crdt::{
    dot::{Dot, DotContext, ReplicaId},
    merkle::{NibblePrefix, RootDigest},
    sync::Domain,
};
use heiko_remote::{
    Address,
    Credentials,
    Down,
    FeedCursor,
    Fingerprint,
    PairingCode,
    PairingSecret,
    Payload,
    Server,
    ServerConfig,
    ServerEvent,
    ServerHandle,
    Up,
    outbox::Outbox,
};
use heiko_ui_remote::{
    Workspace,
    WorkspaceEvent,
    catalog::Catalog,
    pairing::{PairRequest, PairStep, PairingUpdate, Progress},
    phones::PhoneUp,
    remote::{
        self,
        DriverCommand,
        From,
        MachineEvent,
        PairedSession,
        PairingState,
        Platform,
        RemoteMachine,
        RemoteOut,
        SessionFailure,
        SessionState,
        TRIES,
        computer_of,
        retry_backoff,
    },
    route::Route,
    setup::SetupUpdate,
    update::HostUpdate,
};
use tokio::{runtime::Runtime, sync::mpsc::UnboundedReceiver};

struct Computer {
    server: ServerHandle,
    events: UnboundedReceiver<ServerEvent>,
    _dir: tempfile::TempDir,
}

impl Computer {
    fn start(runtime: &Runtime) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (server, events) = runtime
            .block_on(Server::start(ServerConfig {
                listen: "127.0.0.1:0".parse().unwrap(),
                dir: dir.path().to_owned(),
                host: "desk".into(),
                clock: std::sync::Arc::new(heiko_remote::SystemClock),
            }))
            .unwrap();
        Self {
            server,
            events,
            _dir: dir,
        }
    }

    fn code(&self) -> String {
        self.server
            .pairing_code(Address {
                host: "127.0.0.1".into(),
                port: self.server.local_addr().port(),
            })
            .to_string()
    }

    /// The next event, answering a phone that needs everything with
    /// nothing.
    fn event(&mut self, runtime: &Runtime) -> Option<ServerEvent> {
        let event = runtime.block_on(async {
            tokio::time::timeout(Duration::from_millis(100), self.events.recv())
                .await
                .ok()
                .flatten()
        })?;
        if let ServerEvent::NeedSnapshot { conn, .. } = &event {
            self.server.snapshot(*conn, Vec::new());
        }
        Some(event)
    }
}

fn wait_for(
    cx: &mut VisualTestContext,
    workspace: &Entity<Workspace>,
    route: Route,
) {
    for _ in 0..500 {
        cx.run_until_parked();
        if workspace.read_with(cx, |ws, _| ws.route() == &route) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the phone never showed {route:?}");
}

#[gpui::test]
fn a_request_for_one_computer_never_reaches_the_next(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let mut first = Computer::start(&runtime);
    let mut second = Computer::start(&runtime);
    let phone_dir = tempfile::tempdir().unwrap();
    let code = Arc::new(Mutex::new(first.code()));

    cx.update(heiko_ui_remote::init);
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", Vec::new(), Catalog::default(), window, cx)
    });
    let workspace = window.root(cx).unwrap();
    let mut phone = VisualTestContext::from_window(window.into(), cx);
    let scanned = code.clone();
    let platform = Platform {
        dir: phone_dir.path().to_owned(),
        scan: Arc::new(move || Ok(Some(scanned.lock().unwrap().clone()))),
        name: "Test phone".into(),
    };
    phone.update(|_, cx| remote::connect(platform, &workspace, cx));
    workspace.update(&mut phone, |ws, cx| ws.scan_pairing_code(cx));
    while first.event(&runtime).is_some() {}
    wait_for(&mut phone, &workspace, Route::Pair(PairStep::Paired));

    // The first computer goes; the person asks for something meanwhile,
    // then pairs with the second.
    first.server.stop();
    std::thread::sleep(Duration::from_millis(100));
    phone.run_until_parked();
    let asked = WorkspaceEvent::Cancel {
        run: RunId("for-the-first".into()),
    };
    workspace.update(&mut phone, |_, cx| cx.emit(asked.clone()));
    *code.lock().unwrap() = second.code();
    workspace.update(&mut phone, |ws, cx| ws.scan_pairing_code(cx));
    wait_for(&mut phone, &workspace, Route::Pair(PairStep::Paired));
    for _ in 0..10 {
        phone.run_until_parked();
        while let Some(event) = second.event(&runtime) {
            if let ServerEvent::Up { body, .. } = event {
                let up: heiko_ui_remote::phones::PhoneUp =
                    body.decode().unwrap();
                assert_ne!(
                    up,
                    heiko_ui_remote::phones::PhoneUp::Event(asked.clone()),
                    "the second computer got what was asked of the first: \
                     {up:?}"
                );
            }
        }
    }
    drop(runtime);
}

// ---------------------------------------------------------------------------
// Adversarial Sans-IO `#[hegel::state_machine]` over `RemoteMachine`
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct HostFixture {
    host_id: ReplicaId,
    host_name: String,
    address: Address,
    fingerprint: Fingerprint,
    secret: PairingSecret,
    feed: ReplicaId,
    executed: DotContext,
    device_seq: u64,
}

impl HostFixture {
    fn new(idx: u8) -> Self {
        let secrets = ["K7QM-2XPA", "3B8N-9WRC", "5F4H-7JLT"];
        Self {
            host_id: ReplicaId::from_bytes([10 + idx; 16]),
            host_name: format!("desk-{idx}"),
            address: format!("100.64.0.{}:7443", idx + 1).parse().unwrap(),
            fingerprint: Fingerprint([30 + idx; 32]),
            secret: PairingSecret::typed(secrets[idx as usize]).unwrap(),
            feed: ReplicaId::from_bytes([50 + idx; 16]),
            executed: DotContext::new(),
            device_seq: 0,
        }
    }

    fn pairing_code(&self) -> PairingCode {
        PairingCode {
            address: self.address.clone(),
            host: self.host_name.clone(),
            fingerprint: self.fingerprint,
            secret: self.secret.clone(),
        }
    }

    fn mint_credentials(&mut self) -> Credentials {
        self.device_seq += 1;
        Credentials {
            version: 1,
            host_id: self.host_id,
            host: self.host_name.clone(),
            address: self.address.clone(),
            fingerprint: self.fingerprint,
            device: format!("dev-{}-{:016}", self.host_name, self.device_seq),
            token: format!("tok-{}-{:036}", self.host_name, self.device_seq),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ExpectedPairing {
    Idle,
    Scanning,
    Probing {
        address: Address,
        secret: PairingSecret,
    },
    AwaitingTrust {
        address: Address,
        secret: PairingSecret,
        fingerprint: Fingerprint,
    },
    Trading {
        host_idx: usize,
        address: Address,
        fingerprint: Fingerprint,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ExpectedSession {
    Unpaired,
    Connecting {
        host_idx: usize,
        credentials: Credentials,
        failures: u32,
        cursor: Option<FeedCursor>,
        retry_queued: bool,
    },
    Connected {
        host_idx: usize,
        credentials: Credentials,
        conn_id: u64,
        cursor: Option<FeedCursor>,
    },
    BackingOff {
        host_idx: usize,
        credentials: Credentials,
        failures: u32,
        cursor: Option<FeedCursor>,
    },
}

struct RemoteLifecycleModel {
    sut: RemoteMachine,
    replica: ReplicaId,
    hosts: [HostFixture; 3],
    expected_pairing: ExpectedPairing,
    expected_session: ExpectedSession,
    expected_pairing_gen: u64,
    expected_session_gen: u64,
    retired_pairing_gens: Vec<u64>,
    retired_session_gens: Vec<u64>,
    expected_target_host: Option<ReplicaId>,
    expected_highest_id: u64,
    expected_pending: Vec<(u64, Payload)>,
    next_conn_id: u64,
    next_req_num: u64,
}

impl RemoteLifecycleModel {
    fn new() -> Self {
        let replica = ReplicaId::from_bytes([7; 16]);
        let outbox = Outbox::with_replica(replica);
        Self {
            sut: RemoteMachine::new("Test phone", outbox),
            replica,
            hosts: [
                HostFixture::new(0),
                HostFixture::new(1),
                HostFixture::new(2),
            ],
            expected_pairing: ExpectedPairing::Idle,
            expected_session: ExpectedSession::Unpaired,
            expected_pairing_gen: 0,
            expected_session_gen: 0,
            retired_pairing_gens: Vec::new(),
            retired_session_gens: Vec::new(),
            expected_target_host: None,
            expected_highest_id: 0,
            expected_pending: Vec::new(),
            next_conn_id: 1,
            next_req_num: 1,
        }
    }

    fn bump_pairing_gen(&mut self) -> u64 {
        if self.expected_pairing_gen > 0 {
            self.retired_pairing_gens.push(self.expected_pairing_gen);
        }
        self.expected_pairing_gen += 1;
        self.expected_pairing_gen
    }

    fn bump_session_gen(&mut self) -> u64 {
        if self.expected_session_gen > 0 {
            self.retired_session_gens.push(self.expected_session_gen);
        }
        self.expected_session_gen += 1;
        self.expected_session_gen
    }

    fn host_index_by_address(&self, addr: &Address) -> usize {
        self.hosts
            .iter()
            .position(|h| &h.address == addr)
            .unwrap_or(0)
    }

    fn expected_pending_ids(&self) -> Vec<u64> {
        self.expected_pending.iter().map(|(id, _)| *id).collect()
    }
}

fn pending_ids_from_save(commands: &[DriverCommand]) -> Option<Vec<u64>> {
    commands.iter().find_map(|cmd| match cmd {
        DriverCommand::SaveOutbox {
            then_send: Some((_, frames)),
            ..
        } => Some(
            frames
                .iter()
                .map(|frame| match frame {
                    Up::Up { id, .. } => *id,
                    other => panic!("expected Up::Up, got {other:?}"),
                })
                .collect(),
        ),
        DriverCommand::SaveOutbox {
            then_send: None, ..
        } => Some(Vec::new()),
        _ => None,
    })
}

#[hegel::state_machine]
impl RemoteLifecycleModel {
    /// Queues a durable user request (either `WorkspaceEvent::Cancel` or
    /// `PairRequest::Name`), checking strict sequence monotonicity and immediate
    /// send-after-save iff connected.
    #[rule(weight = 3)]
    fn push_durable_intent(&mut self, tc: TestCase) {
        let num = self.next_req_num;
        self.next_req_num += 1;
        let use_name = tc.draw(gs::booleans());
        let (ws_event, up) = if use_name {
            let name = format!("Phone-{num}");
            (
                WorkspaceEvent::Pair(PairRequest::Name(name.clone())),
                PhoneUp::Name(name),
            )
        } else {
            let ev = WorkspaceEvent::Cancel {
                run: RunId(format!("run-{num}").into()),
            };
            (ev.clone(), PhoneUp::Event(ev))
        };
        let payload = remote::to_computer(&up).unwrap();
        let step = self.sut.handle(MachineEvent::Workspace(ws_event));

        self.expected_highest_id += 1;
        let expected_id = self.expected_highest_id;
        self.expected_pending.push((expected_id, payload));

        let sent = pending_ids_from_save(&step.commands)
            .expect("durable intent must emit SaveOutbox");
        if matches!(self.expected_session, ExpectedSession::Connected { .. }) {
            assert_eq!(sent, vec![expected_id]);
        } else {
            assert!(sent.is_empty());
        }
        assert!(step.outs.contains(&RemoteOut::Pairing(
            PairingUpdate::Unsent(self.expected_pending.len())
        )));
    }

    /// Sends an ephemeral read-only query (`AskViews` or `MerkleProbe`),
    /// verifying `Outbox` sequence numbers and pending items remain untouched.
    #[rule]
    fn send_ephemeral_query(&mut self, tc: TestCase) {
        let before_highest = self.expected_highest_id;
        let before_pending = self.expected_pending.clone();
        let step = if tc.draw(gs::booleans()) {
            self.sut
                .handle(MachineEvent::Workspace(WorkspaceEvent::AskViews(
                    Vec::new(),
                )))
        } else {
            self.sut.handle(MachineEvent::SendUp(PhoneUp::MerkleProbe {
                domain: Domain::Runs,
                prefixes: vec![NibblePrefix::root()],
            }))
        };
        let sent_ephemeral = step
            .commands
            .iter()
            .any(|cmd| matches!(cmd, DriverCommand::SendEphemeral { .. }));
        assert_eq!(
            sent_ephemeral,
            matches!(self.expected_session, ExpectedSession::Connected { .. })
        );
        assert!(
            !step
                .commands
                .iter()
                .any(|cmd| matches!(cmd, DriverCommand::SaveOutbox { .. })),
            "ephemeral queries must never touch Outbox persistence"
        );
        assert_eq!(self.expected_highest_id, before_highest);
        assert_eq!(self.expected_pending, before_pending);
    }

    /// Starts or restarts a QR camera scan (`PairRequest::Scan`), verifying an
    /// active background session is untouched.
    #[rule(weight = 2)]
    fn start_qr_scan(&mut self, _tc: TestCase) {
        let generation = self.bump_pairing_gen();
        let step =
            self.sut
                .handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
                    PairRequest::Scan,
                )));
        self.expected_pairing = ExpectedPairing::Scanning;
        assert_eq!(
            step.commands,
            vec![
                DriverCommand::AbortPairing,
                DriverCommand::Scan {
                    from: From::Pairing(generation),
                },
            ]
        );
    }

    /// Resolves an active QR scan (or starts one first) as cancelled, camera
    /// failure, malformed QR string, or valid computer [`PairingCode`].
    #[rule(weight = 2)]
    fn resolve_qr_scan(&mut self, tc: TestCase) {
        if self.expected_pairing != ExpectedPairing::Scanning {
            let _ = self.bump_pairing_gen();
            self.sut
                .handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
                    PairRequest::Scan,
                )));
            self.expected_pairing = ExpectedPairing::Scanning;
        }
        let from = From::Pairing(self.expected_pairing_gen);
        match tc.draw(gs::integers::<u8>().max_value(3)) {
            0 => {
                // Camera closed without scanning (`ScanCancelled`).
                let step = self.sut.handle(MachineEvent::ScanFinished {
                    from,
                    result: Ok(None),
                });
                self.expected_pairing = ExpectedPairing::Idle;
                assert_eq!(
                    step.outs,
                    vec![
                        RemoteOut::Pairing(PairingUpdate::Progress(
                            Progress::Idle,
                        )),
                        RemoteOut::NavigateBack,
                    ]
                );
            }
            1 => {
                // Camera error.
                let step = self.sut.handle(MachineEvent::ScanFinished {
                    from,
                    result: Err("camera permission denied".into()),
                });
                self.expected_pairing = ExpectedPairing::Idle;
                assert_eq!(
                    step.outs,
                    vec![RemoteOut::Pairing(PairingUpdate::Progress(
                        Progress::Failed("camera permission denied".into()),
                    ))]
                );
            }
            2 => {
                // Non-heiko QR payload.
                let step = self.sut.handle(MachineEvent::ScanFinished {
                    from,
                    result: Ok(Some("https://example.invalid".into())),
                });
                self.expected_pairing = ExpectedPairing::Idle;
                assert!(matches!(
                    step.outs.as_slice(),
                    [RemoteOut::Pairing(PairingUpdate::Progress(
                        Progress::Failed(_)
                    ))]
                ));
            }
            _ => {
                // Valid QR pairing code -> enters Trading directly.
                let host_idx = tc.draw(gs::integers::<usize>().max_value(2));
                let code = self.hosts[host_idx].pairing_code();
                let step = self.sut.handle(MachineEvent::ScanFinished {
                    from,
                    result: Ok(Some(code.to_string())),
                });
                self.expected_pairing = ExpectedPairing::Trading {
                    host_idx,
                    address: code.address.clone(),
                    fingerprint: code.fingerprint,
                };
                assert!(step.outs.contains(&RemoteOut::Pairing(
                    PairingUpdate::Progress(Progress::Connecting {
                        address: code.address.clone(),
                    })
                )));
                assert!(step.outs.contains(&RemoteOut::Pairing(
                    PairingUpdate::Progress(Progress::Pairing {
                        address: code.address,
                        fingerprint: code.fingerprint,
                    })
                )));
            }
        }
    }

    /// Starts typed-address + secret pairing, probing the certificate first
    /// without transmitting the secret yet.
    #[rule(weight = 2)]
    fn start_typed_pairing(&mut self, tc: TestCase) {
        let host_idx = tc.draw(gs::integers::<usize>().max_value(2));
        let address = self.hosts[host_idx].address.clone();
        let secret = self.hosts[host_idx].secret.clone();
        let generation = self.bump_pairing_gen();
        let step =
            self.sut
                .handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
                    PairRequest::Typed {
                        address: address.clone(),
                        secret: secret.clone(),
                    },
                )));
        self.expected_pairing = ExpectedPairing::Probing {
            address: address.clone(),
            secret,
        };
        assert_eq!(
            step.commands,
            vec![
                DriverCommand::AbortPairing,
                DriverCommand::Probe {
                    from: From::Pairing(generation),
                    address,
                },
            ]
        );
    }

    /// Completes a typed-address probe (`Progress::Compare` or failure) and
    /// exercises fingerprint confirmation (`Trust` accept, `Trust` mismatch,
    /// or `Cancel`).
    #[rule(weight = 3)]
    fn probe_and_confirm_typed_fingerprint(&mut self, tc: TestCase) {
        if !matches!(
            self.expected_pairing,
            ExpectedPairing::Probing { .. }
                | ExpectedPairing::AwaitingTrust { .. }
        ) {
            let host_idx = tc.draw(gs::integers::<usize>().max_value(2));
            let address = self.hosts[host_idx].address.clone();
            let secret = self.hosts[host_idx].secret.clone();
            let _ = self.bump_pairing_gen();
            self.sut
                .handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
                    PairRequest::Typed {
                        address: address.clone(),
                        secret: secret.clone(),
                    },
                )));
            self.expected_pairing =
                ExpectedPairing::Probing { address, secret };
        }

        if let ExpectedPairing::Probing { address, secret } =
            self.expected_pairing.clone()
        {
            let from = From::Pairing(self.expected_pairing_gen);
            if tc.draw(gs::weighted_booleans(0.2)) {
                let step = self.sut.handle(MachineEvent::ProbeFinished {
                    from,
                    result: Err("host unreachable".into()),
                });
                self.expected_pairing = ExpectedPairing::Idle;
                assert_eq!(
                    step.outs,
                    vec![RemoteOut::Pairing(PairingUpdate::Progress(
                        Progress::Failed("host unreachable".into()),
                    ))]
                );
                return;
            }
            let host_idx = self.host_index_by_address(&address);
            let fp = self.hosts[host_idx].fingerprint;
            let step = self.sut.handle(MachineEvent::ProbeFinished {
                from,
                result: Ok(fp),
            });
            self.expected_pairing = ExpectedPairing::AwaitingTrust {
                address: address.clone(),
                secret,
                fingerprint: fp,
            };
            assert_eq!(
                step.outs,
                vec![RemoteOut::Pairing(PairingUpdate::Progress(
                    Progress::Compare {
                        address,
                        fingerprint: fp,
                    }
                ))]
            );
        }

        if let ExpectedPairing::AwaitingTrust {
            address,
            fingerprint,
            ..
        } = self.expected_pairing.clone()
        {
            match tc.draw(gs::integers::<u8>().max_value(2)) {
                0 => {
                    // User rejects / cancels after comparing certificate:
                    // secret must be dropped so a follow-up Trust does nothing.
                    let _ = self.bump_pairing_gen();
                    let step = self.sut.handle(MachineEvent::Workspace(
                        WorkspaceEvent::Pair(PairRequest::Cancel),
                    ));
                    self.expected_pairing = ExpectedPairing::Idle;
                    assert_eq!(
                        step.commands,
                        vec![DriverCommand::AbortPairing]
                    );
                    let after_cancel = self.sut.handle(
                        MachineEvent::Workspace(WorkspaceEvent::Pair(
                            PairRequest::Trust(fingerprint),
                        )),
                    );
                    assert!(
                        after_cancel.is_empty(),
                        "Trust after Cancel must produce zero effects"
                    );
                }
                1 => {
                    // Mismatched fingerprint presented to Trust: rejected with
                    // zero effects while staying in AwaitingTrust.
                    let wrong_fp = Fingerprint([0xEE; 32]);
                    let step = self.sut.handle(MachineEvent::Workspace(
                        WorkspaceEvent::Pair(PairRequest::Trust(wrong_fp)),
                    ));
                    assert!(step.is_empty());
                }
                _ => {
                    // User confirms matching fingerprint -> enters Trading.
                    let host_idx = self.host_index_by_address(&address);
                    let generation = self.bump_pairing_gen();
                    let step = self.sut.handle(MachineEvent::Workspace(
                        WorkspaceEvent::Pair(PairRequest::Trust(fingerprint)),
                    ));
                    self.expected_pairing = ExpectedPairing::Trading {
                        host_idx,
                        address: address.clone(),
                        fingerprint,
                    };
                    assert!(step.commands.iter().any(|cmd| matches!(
                        cmd,
                        DriverCommand::Pair { from, .. }
                            if *from == From::Pairing(generation)
                    )));
                }
            }
        }
    }

    /// Cancels any active pairing (`PairRequest::Cancel`), verifying an active
    /// session is unaffected.
    #[rule]
    fn cancel_pairing(&mut self, _tc: TestCase) {
        let was_active = self.expected_pairing != ExpectedPairing::Idle;
        if was_active {
            let _ = self.bump_pairing_gen();
        }
        let step =
            self.sut
                .handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
                    PairRequest::Cancel,
                )));
        self.expected_pairing = ExpectedPairing::Idle;
        if was_active {
            assert_eq!(step.commands, vec![DriverCommand::AbortPairing]);
        } else {
            assert!(step.is_empty());
        }
    }

    /// Completes pairing (including re-pairing with the same computer or
    /// switching computers mid-session), verifying host-binding outbox rules
    /// and session generation rotation.
    #[rule(weight = 3)]
    fn complete_pairing_or_switch_computer(&mut self, tc: TestCase) {
        let (host_idx, from) = match &self.expected_pairing {
            ExpectedPairing::Trading { host_idx, .. } => {
                (*host_idx, From::Pairing(self.expected_pairing_gen))
            }
            _ => {
                let idx = tc.draw(gs::integers::<usize>().max_value(2));
                let code = self.hosts[idx].pairing_code();
                let generation = self.bump_pairing_gen();
                self.sut
                    .handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
                        PairRequest::Scan,
                    )));
                self.sut.handle(MachineEvent::ScanFinished {
                    from: From::Pairing(generation),
                    result: Ok(Some(code.to_string())),
                });
                self.expected_pairing = ExpectedPairing::Trading {
                    host_idx: idx,
                    address: code.address,
                    fingerprint: code.fingerprint,
                };
                (idx, From::Pairing(generation))
            }
        };

        if tc.draw(gs::weighted_booleans(0.15)) {
            let step = self.sut.handle(MachineEvent::PairFinished {
                from,
                result: Err("code expired".into()),
            });
            self.expected_pairing = ExpectedPairing::Idle;
            assert!(step.outs.contains(&RemoteOut::Pairing(
                PairingUpdate::Progress(Progress::Failed(
                    "code expired".into()
                ))
            )));
            return;
        }

        let was_paired_session =
            !matches!(self.expected_session, ExpectedSession::Unpaired);
        let credentials = self.hosts[host_idx].mint_credentials();
        let executed = self.hosts[host_idx].executed.clone();
        let conn_id = self.next_conn_id;
        self.next_conn_id += 1;

        let switched = self
            .expected_target_host
            .is_some_and(|prev| prev != credentials.host_id);
        self.expected_target_host = Some(credentials.host_id);
        if switched {
            self.expected_pending.clear();
        }
        let replica = self.replica;
        self.expected_pending
            .retain(|(id, _)| !executed.contains(Dot::new(replica, *id)));
        self.expected_highest_id =
            self.expected_highest_id.max(executed.max_counter(replica));

        let new_session_gen = self.bump_session_gen();
        let step = self.sut.handle(MachineEvent::PairFinished {
            from,
            result: Ok(PairedSession {
                credentials: credentials.clone(),
                conn_id,
                executed,
                store_error: None,
            }),
        });

        self.expected_pairing = ExpectedPairing::Idle;
        self.expected_session = ExpectedSession::Connected {
            host_idx,
            credentials: credentials.clone(),
            conn_id,
            cursor: None,
        };

        assert_eq!(
            step.outs.contains(&RemoteOut::ResetCrdt),
            switched,
            "ResetCrdt must fire iff switching to a different host_id"
        );
        assert_eq!(
            step.commands.contains(&DriverCommand::DeleteReplica),
            switched,
            "DeleteReplica must fire iff switching to a different host_id"
        );
        if switched {
            let del_pos = step
                .commands
                .iter()
                .position(|c| *c == DriverCommand::DeleteReplica)
                .unwrap();
            let save_pos = step
                .commands
                .iter()
                .position(|c| matches!(c, DriverCommand::SaveOutbox { .. }))
                .unwrap();
            assert!(
                del_pos < save_pos,
                "DeleteReplica must run strictly before SaveOutbox updates target_host"
            );
        }
        assert_eq!(
            step.commands.contains(&DriverCommand::AbortSession),
            was_paired_session,
            "replacing an existing session must abort it"
        );
        assert!(step.commands.contains(
            &DriverCommand::ActivatePairedConnection {
                from: From::Session(new_session_gen),
                conn_id,
            }
        ));
        let resent = pending_ids_from_save(&step.commands)
            .expect("PairFinished must persist Outbox");
        assert_eq!(
            resent,
            self.expected_pending_ids(),
            "pending requests for same host must resend in order; switched host must resend nothing"
        );
    }

    /// Exercises `Connecting` outcomes: `Connected` (resets failures & replays
    /// unacknowledged outbox in order), `Unreachable` (surfaces trouble iff
    /// `failures >= TRIES`), `Rejected` (surfaces immediately), or `Revoked`
    /// (wipes credentials & stops session).
    #[rule(weight = 4)]
    fn advance_session_connection(&mut self, tc: TestCase) {
        if let ExpectedSession::BackingOff {
            host_idx,
            credentials,
            failures,
            cursor,
        } = self.expected_session.clone()
        {
            let via_timer = tc.draw(gs::booleans());
            let step = if via_timer {
                self.sut.handle(MachineEvent::SessionRetryReady {
                    from: From::Session(self.expected_session_gen),
                })
            } else {
                self.sut
                    .handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
                        PairRequest::Retry,
                    )))
            };
            self.expected_session = ExpectedSession::Connecting {
                host_idx,
                credentials: credentials.clone(),
                failures,
                cursor,
                retry_queued: false,
            };
            assert_eq!(
                step.commands,
                vec![DriverCommand::ConnectSession {
                    from: From::Session(self.expected_session_gen),
                    credentials,
                    replica: self.replica,
                    last_seq: cursor,
                }]
            );
        }

        let ExpectedSession::Connecting {
            host_idx,
            credentials,
            failures,
            cursor,
            mut retry_queued,
        } = self.expected_session.clone()
        else {
            return;
        };

        if tc.draw(gs::weighted_booleans(0.25)) {
            let step =
                self.sut
                    .handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
                        PairRequest::Retry,
                    )));
            assert!(step.is_empty());
            retry_queued = true;
            self.expected_session = ExpectedSession::Connecting {
                host_idx,
                credentials: credentials.clone(),
                failures,
                cursor,
                retry_queued,
            };
        }

        let from = From::Session(self.expected_session_gen);
        match tc.draw(gs::integers::<u8>().max_value(4)) {
            0 | 1 => {
                // Transient unreachable failure: check TRIES = 3 threshold!
                let next_failures = failures + 1;
                let expected_delay = if retry_queued {
                    Duration::ZERO
                } else {
                    retry_backoff(next_failures)
                };
                let step =
                    self.sut.handle(MachineEvent::SessionConnectFailed {
                        from,
                        failure: SessionFailure::Unreachable,
                    });
                self.expected_session = ExpectedSession::BackingOff {
                    host_idx,
                    credentials: credentials.clone(),
                    failures: next_failures,
                    cursor,
                };
                let surfaced_unreachable = step.outs.contains(
                    &RemoteOut::Pairing(PairingUpdate::Unreachable {
                        computer: computer_of(&credentials),
                        tries: next_failures,
                    }),
                );
                assert_eq!(
                    surfaced_unreachable,
                    next_failures >= TRIES,
                    "Unreachable must be surfaced iff tries ({next_failures}) >= TRIES ({TRIES})"
                );
                assert_eq!(
                    step.commands,
                    vec![DriverCommand::WaitRetry {
                        from,
                        delay: expected_delay,
                    }]
                );
            }
            2 => {
                // Certificate or protocol version mismatch: surfaced on every
                // attempt while continuing retries.
                let next_failures = failures + 1;
                let expected_delay = if retry_queued {
                    Duration::ZERO
                } else {
                    retry_backoff(next_failures)
                };
                let step =
                    self.sut.handle(MachineEvent::SessionConnectFailed {
                        from,
                        failure: SessionFailure::Rejected {
                            reason: "certificate changed".into(),
                        },
                    });
                self.expected_session = ExpectedSession::BackingOff {
                    host_idx,
                    credentials: credentials.clone(),
                    failures: next_failures,
                    cursor,
                };
                assert!(step.outs.contains(&RemoteOut::Pairing(
                    PairingUpdate::Rejected {
                        computer: computer_of(&credentials),
                        tries: next_failures,
                        reason: "certificate changed".into(),
                    }
                )));
                assert_eq!(
                    step.commands,
                    vec![DriverCommand::WaitRetry {
                        from,
                        delay: expected_delay,
                    }]
                );
            }
            3 => {
                // Token revoked on the computer (`UnknownToken`).
                let _ = self.bump_session_gen();
                let step =
                    self.sut.handle(MachineEvent::SessionConnectFailed {
                        from,
                        failure: SessionFailure::Revoked,
                    });
                self.expected_session = ExpectedSession::Unpaired;
                assert!(step.commands.contains(&DriverCommand::AbortSession));
                assert!(
                    step.commands.contains(&DriverCommand::DeleteCredentials)
                );
                assert!(
                    step.outs.contains(&RemoteOut::Pairing(
                        PairingUpdate::Unsent(0)
                    ))
                );
                assert!(
                    step.outs
                        .contains(&RemoteOut::StartPairing(PairStep::Welcome))
                );
                // Verify a revoked phone does not knock on Retry.
                let retry_after = self.sut.handle(MachineEvent::Workspace(
                    WorkspaceEvent::Pair(PairRequest::Retry),
                ));
                assert!(retry_after.is_empty());
            }
            _ => {
                // Session connects: consecutive failures reset to 0 and
                // unacknowledged outbox items replay in ascending order.
                let conn_id = self.next_conn_id;
                self.next_conn_id += 1;
                let executed = self.hosts[host_idx].executed.clone();
                let replica = self.replica;
                self.expected_pending.retain(|(id, _)| {
                    !executed.contains(Dot::new(replica, *id))
                });
                self.expected_highest_id =
                    self.expected_highest_id.max(executed.max_counter(replica));

                let step = self.sut.handle(MachineEvent::SessionConnected {
                    from,
                    conn_id,
                    executed,
                });
                self.expected_session = ExpectedSession::Connected {
                    host_idx,
                    credentials,
                    conn_id,
                    cursor,
                };
                assert_eq!(self.sut.consecutive_failures(), 0);
                let resent = pending_ids_from_save(&step.commands)
                    .expect("SessionConnected must save outbox");
                assert_eq!(resent, self.expected_pending_ids());
            }
        }
    }

    /// Exercises live session traffic: partial/duplicate/future `Taken(ack)`
    /// pruning, `RootHeartbeat` / `MerkleReply` / `MerklePut` / `Setup`
    /// handling with `FeedCursor` advancement, and `SessionDisconnected`.
    #[rule(weight = 3)]
    fn live_session_traffic_or_disconnect(&mut self, tc: TestCase) {
        let ExpectedSession::Connected {
            host_idx,
            credentials,
            conn_id,
            cursor,
        } = self.expected_session.clone()
        else {
            return;
        };
        let from = From::Session(self.expected_session_gen);

        match tc.draw(gs::integers::<u8>().max_value(3)) {
            0 => {
                // Partial, exact, duplicate, or zero Ack (`Taken(ack_id)`).
                let ack_id = tc.draw(
                    gs::integers::<u64>().max_value(self.expected_highest_id),
                );
                for &(id, _) in &self.expected_pending {
                    if id <= ack_id {
                        self.hosts[host_idx]
                            .executed
                            .insert(Dot::new(self.replica, id));
                    }
                }
                self.expected_pending.retain(|(id, _)| *id > ack_id);

                let step = self.sut.handle(MachineEvent::SessionDown {
                    from,
                    cursor: None,
                    down: Down::Ack { up: ack_id },
                });
                assert!(step.outs.contains(&RemoteOut::Pairing(
                    PairingUpdate::Unsent(self.expected_pending.len())
                )));
            }
            1 => {
                // Down::Message carrying Class A/Class B Merkle heartbeat or
                // Setup (which must be filtered out on phones).
                let next_seq = cursor.map_or(1, |c| c.seq + 1);
                let new_cursor = FeedCursor {
                    feed: self.hosts[host_idx].feed,
                    seq: next_seq,
                };
                let send_heartbeat = tc.draw(gs::booleans());
                let update = if send_heartbeat {
                    HostUpdate::RootHeartbeat(RootDigest {
                        crdt_state: [1; 32],
                        intents_ack: [2; 32],
                        catalog: [3; 32],
                        runs: [4; 32],
                        views: [5; 32],
                    })
                } else {
                    HostUpdate::Setup(SetupUpdate::ReposLoading)
                };
                let body = Payload::encode_wire(&update).unwrap();
                let step = self.sut.handle(MachineEvent::SessionDown {
                    from,
                    cursor: Some(new_cursor),
                    down: Down::Message {
                        seq: next_seq,
                        body,
                    },
                });
                self.expected_session = ExpectedSession::Connected {
                    host_idx,
                    credentials,
                    conn_id,
                    cursor: Some(new_cursor),
                };
                if send_heartbeat {
                    assert_eq!(step.outs.len(), 1);
                    assert!(matches!(
                        step.outs[0],
                        RemoteOut::RootHeartbeat(_)
                    ));
                } else {
                    assert!(
                        step.outs.is_empty(),
                        "HostUpdate::Setup must be filtered out on phones"
                    );
                }
            }
            _ => {
                // Connection drops: enters BackingOff keeping `cursor` and
                // `failures == 0`.
                let step =
                    self.sut.handle(MachineEvent::SessionDisconnected { from });
                self.expected_session = ExpectedSession::BackingOff {
                    host_idx,
                    credentials,
                    failures: 0,
                    cursor,
                };
                assert_eq!(
                    step.commands,
                    vec![DriverCommand::WaitRetry {
                        from,
                        delay: retry_backoff(0),
                    }]
                );
            }
        }
    }

    /// Explicitly forgets/unpairs the current computer, wiping credentials and
    /// pending outbox items while preserving monotonic sequence IDs.
    #[rule]
    fn forget_computer(&mut self, _tc: TestCase) {
        if self.expected_pairing != ExpectedPairing::Idle {
            let _ = self.bump_pairing_gen();
        }
        if !matches!(self.expected_session, ExpectedSession::Unpaired) {
            let _ = self.bump_session_gen();
        }
        let step = self.sut.handle(MachineEvent::Forget);
        self.expected_pairing = ExpectedPairing::Idle;
        self.expected_session = ExpectedSession::Unpaired;
        self.expected_pending.clear();

        assert!(step.commands.contains(&DriverCommand::DeleteCredentials));
        assert!(step.commands.contains(&DriverCommand::DeleteReplica));
        assert!(step.outs.contains(&RemoteOut::ResetCrdt));
        assert!(
            step.outs
                .contains(&RemoteOut::Pairing(PairingUpdate::Unsent(0)))
        );
        assert!(
            step.outs
                .contains(&RemoteOut::StartPairing(PairStep::Welcome))
        );
    }

    /// Injects adversarial stale `From::Session(old)` and `From::Pairing(old)`
    /// messages (including `Revoked`, `Ack(u64::MAX)`, `PairFinished(Ok)`,
    /// `Disconnected`, and cross-kind tags) and asserts zero state mutation
    /// and zero side effects.
    #[rule(weight = 4)]
    fn inject_stale_generation_message(&mut self, tc: TestCase) {
        let stale_pairing = if !self.retired_pairing_gens.is_empty()
            && tc.draw(gs::booleans())
        {
            let idx = tc.draw(
                gs::integers::<usize>()
                    .max_value(self.retired_pairing_gens.len() - 1),
            );
            From::Pairing(self.retired_pairing_gens[idx])
        } else {
            From::Pairing(self.expected_pairing_gen + 10)
        };

        let stale_session = if !self.retired_session_gens.is_empty()
            && tc.draw(gs::booleans())
        {
            let idx = tc.draw(
                gs::integers::<usize>()
                    .max_value(self.retired_session_gens.len() - 1),
            );
            From::Session(self.retired_session_gens[idx])
        } else {
            From::Session(self.expected_session_gen + 10)
        };

        let before_pairing = self.sut.pairing_state().clone();
        let before_session = self.sut.session_state().clone();
        let before_outbox = self.sut.outbox().clone();
        let before_p_gen = self.sut.pairing_gen();
        let before_s_gen = self.sut.session_gen();

        let bogus_creds = Credentials {
            version: 1,
            host_id: ReplicaId::from_bytes([0xFE; 16]),
            host: "stale-host".into(),
            address: "10.0.0.99:7443".parse().unwrap(),
            fingerprint: Fingerprint([0xAB; 32]),
            device: "d".repeat(22),
            token: "t".repeat(43),
        };

        let event = match tc.draw(gs::integers::<u8>().max_value(7)) {
            0 => MachineEvent::ScanFinished {
                from: stale_pairing,
                result: Ok(None),
            },
            1 => MachineEvent::ProbeFinished {
                from: stale_pairing,
                result: Ok(Fingerprint([0xCC; 32])),
            },
            2 => MachineEvent::PairFinished {
                from: stale_pairing,
                result: Ok(PairedSession {
                    credentials: bogus_creds,
                    conn_id: 999_999,
                    executed: DotContext::new(),
                    store_error: None,
                }),
            },
            3 => MachineEvent::SessionConnected {
                from: stale_session,
                conn_id: 888_888,
                executed: DotContext::new(),
            },
            4 => MachineEvent::SessionConnectFailed {
                from: stale_session,
                failure: SessionFailure::Revoked,
            },
            5 => MachineEvent::SessionDown {
                from: stale_session,
                cursor: None,
                down: Down::Ack { up: u64::MAX },
            },
            6 => MachineEvent::SessionDisconnected {
                from: stale_session,
            },
            _ => MachineEvent::SessionRetryReady {
                from: stale_pairing,
            },
        };

        let step = self.sut.handle(event);
        assert!(
            step.is_empty(),
            "stale generation message emitted side effects: {step:?}"
        );
        assert_eq!(self.sut.pairing_state(), &before_pairing);
        assert_eq!(self.sut.session_state(), &before_session);
        assert_eq!(self.sut.outbox(), &before_outbox);
        assert_eq!(self.sut.pairing_gen(), before_p_gen);
        assert_eq!(self.sut.session_gen(), before_s_gen);
    }

    #[invariant(always_run)]
    fn pairing_and_session_states_match_oracle(&self, _tc: TestCase) {
        assert_eq!(self.sut.pairing_gen(), self.expected_pairing_gen);
        assert_eq!(self.sut.session_gen(), self.expected_session_gen);

        match (&self.expected_pairing, self.sut.pairing_state()) {
            (ExpectedPairing::Idle, PairingState::Idle {}) => {}
            (ExpectedPairing::Scanning, PairingState::Scanning {}) => {}
            (
                ExpectedPairing::Probing { address, secret },
                PairingState::ProbingTyped {
                    address: got_addr,
                    secret: got_secret,
                },
            ) => {
                assert_eq!(got_addr, address);
                assert_eq!(got_secret, secret);
            }
            (
                ExpectedPairing::AwaitingTrust {
                    address,
                    secret,
                    fingerprint,
                },
                PairingState::AwaitingTrust {
                    address: got_addr,
                    secret: got_secret,
                    fingerprint: got_fp,
                },
            ) => {
                assert_eq!(got_addr, address);
                assert_eq!(got_secret, secret);
                assert_eq!(got_fp, fingerprint);
            }
            (
                ExpectedPairing::Trading {
                    address,
                    fingerprint,
                    ..
                },
                PairingState::Trading {
                    address: got_addr,
                    fingerprint: got_fp,
                },
            ) => {
                assert_eq!(got_addr, address);
                assert_eq!(got_fp, fingerprint);
            }
            (expected, actual) => {
                panic!(
                    "pairing state mismatch: expected {expected:?}, got {actual:?}"
                );
            }
        }

        match (&self.expected_session, self.sut.session_state()) {
            (ExpectedSession::Unpaired, SessionState::Unpaired {}) => {
                assert!(self.sut.credentials().is_none());
                assert_eq!(self.sut.consecutive_failures(), 0);
            }
            (
                ExpectedSession::Connecting {
                    credentials,
                    failures,
                    cursor,
                    retry_queued,
                    ..
                },
                SessionState::Connecting {
                    credentials: got_creds,
                    failures: got_failures,
                    last_seq: got_cursor,
                    retry_queued: got_retry,
                },
            ) => {
                assert_eq!(got_creds, credentials);
                assert_eq!(got_failures, failures);
                assert_eq!(got_cursor, cursor);
                assert_eq!(got_retry, retry_queued);
            }
            (
                ExpectedSession::Connected {
                    credentials,
                    conn_id,
                    cursor,
                    ..
                },
                SessionState::Connected {
                    credentials: got_creds,
                    failures: got_failures,
                    last_seq: got_cursor,
                    conn_id: got_conn,
                },
            ) => {
                assert_eq!(got_creds, credentials);
                assert_eq!(*got_failures, 0);
                assert_eq!(got_cursor, cursor);
                assert_eq!(got_conn, conn_id);
            }
            (
                ExpectedSession::BackingOff {
                    credentials,
                    failures,
                    cursor,
                    ..
                },
                SessionState::BackingOff {
                    credentials: got_creds,
                    failures: got_failures,
                    last_seq: got_cursor,
                },
            ) => {
                assert_eq!(got_creds, credentials);
                assert_eq!(got_failures, failures);
                assert_eq!(got_cursor, cursor);
            }
            (expected, actual) => {
                panic!(
                    "session state mismatch: expected {expected:?}, got {actual:?}"
                );
            }
        }
    }

    #[invariant(always_run)]
    fn outbox_sequence_and_pruning_match_oracle(&self, _tc: TestCase) {
        let actual: Vec<(u64, Payload)> = self
            .sut
            .outbox()
            .pending()
            .map(|up| match up {
                Up::Up { id, body } => (id, body),
                other => {
                    panic!("unexpected non-durable frame in Outbox: {other:?}")
                }
            })
            .collect();
        assert_eq!(actual, self.expected_pending);
        for window in actual.windows(2) {
            assert!(
                window[0].0 < window[1].0,
                "outbox pending IDs must be strictly increasing"
            );
        }

        // Probing a cloned Outbox confirms the monotonic counter never
        // regresses below `expected_highest_id`, even when `pending` was
        // emptied by acks, Forget, or switching computers.
        let mut probe = self.sut.outbox().clone();
        let next = probe.push(Payload::encode_wire(&0u8).unwrap());
        let Up::Up { id: next_id, .. } = next else {
            panic!("expected Up::Up");
        };
        assert_eq!(next_id, self.expected_highest_id + 1);
    }
}

#[hegel::test(test_cases = 120)]
fn remote_machine_obeys_lifecycle_stale_generation_retry_and_outbox_laws(
    tc: TestCase,
) {
    hegel::stateful::machine(RemoteLifecycleModel::new())
        .steps(45)
        .run(tc);
}

// ---------------------------------------------------------------------------
// Deterministic Plain `#[test]` Regressions
// ---------------------------------------------------------------------------

#[test]
fn stale_session_and_pairing_messages_after_cancel_repair_forget_and_revoke_have_zero_effects()
 {
    let mut host_a = HostFixture::new(0);
    let mut host_b = HostFixture::new(1);
    let creds_a = host_a.mint_credentials();
    let creds_b = host_b.mint_credentials();

    let (mut machine, _) = RemoteMachine::boot(
        "phone".into(),
        Some(creds_a),
        Outbox::with_replica(ReplicaId::from_bytes([1; 16])),
        None,
    );
    let session_1 = From::Session(machine.session_gen());

    // Start typed probe, then cancel: stale ProbeFinished produces nothing.
    machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
        PairRequest::Typed {
            address: host_b.address.clone(),
            secret: host_b.secret.clone(),
        },
    )));
    let cancelled_pairing = From::Pairing(machine.pairing_gen());
    machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
        PairRequest::Cancel,
    )));
    assert!(
        machine
            .handle(MachineEvent::ProbeFinished {
                from: cancelled_pairing,
                result: Ok(host_b.fingerprint),
            })
            .is_empty()
    );

    // Switch computers to `host_b` via QR scan.
    machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
        PairRequest::Scan,
    )));
    let scan_gen = From::Pairing(machine.pairing_gen());
    machine.handle(MachineEvent::ScanFinished {
        from: scan_gen,
        result: Ok(Some(host_b.pairing_code().to_string())),
    });
    machine.handle(MachineEvent::PairFinished {
        from: scan_gen,
        result: Ok(PairedSession {
            credentials: creds_b.clone(),
            conn_id: 10,
            executed: DotContext::new(),
            store_error: None,
        }),
    });
    let session_2 = From::Session(machine.session_gen());
    assert_ne!(session_1, session_2);

    // Queue a request for `host_b`; late `Revoked` and `Ack(u64::MAX)` from
    // `session_1` must do nothing at all.
    machine.handle(MachineEvent::Workspace(WorkspaceEvent::Cancel {
        run: RunId("r1".into()),
    }));
    assert_eq!(machine.outbox().len(), 1);
    assert!(
        machine
            .handle(MachineEvent::SessionConnectFailed {
                from: session_1,
                failure: SessionFailure::Revoked,
            })
            .is_empty()
    );
    assert!(
        machine
            .handle(MachineEvent::SessionDown {
                from: session_1,
                cursor: None,
                down: Down::Ack { up: u64::MAX },
            })
            .is_empty()
    );
    assert_eq!(machine.credentials(), Some(&creds_b));
    assert_eq!(machine.outbox().len(), 1);

    // Forget `host_b`: stale `SessionDisconnected` / `SessionConnected` from
    // `session_2` must also produce zero effects.
    machine.handle(MachineEvent::Forget);
    assert_eq!(machine.session_state(), &SessionState::Unpaired {});
    assert!(
        machine
            .handle(MachineEvent::SessionConnected {
                from: session_2,
                conn_id: 99,
                executed: DotContext::new(),
            })
            .is_empty()
    );
    assert_eq!(machine.session_state(), &SessionState::Unpaired {});
}

#[test]
fn consecutive_failures_surface_unreachable_on_third_try_keep_retrying_and_reset_on_connected()
 {
    let mut host = HostFixture::new(0);
    let creds = host.mint_credentials();
    let (mut machine, _) = RemoteMachine::boot(
        "phone".into(),
        Some(creds.clone()),
        Outbox::with_replica(ReplicaId::from_bytes([2; 16])),
        None,
    );
    let session = From::Session(machine.session_gen());

    // Tries 1 and 2 (`< TRIES`): quiet exponential backoff, no Unreachable UI.
    for expected_try in 1..TRIES {
        let step = machine.handle(MachineEvent::SessionConnectFailed {
            from: session,
            failure: SessionFailure::Unreachable,
        });
        assert_eq!(machine.consecutive_failures(), expected_try);
        assert!(
            step.outs.is_empty(),
            "try {expected_try} must not report Unreachable yet"
        );
        assert_eq!(
            step.commands,
            vec![DriverCommand::WaitRetry {
                from: session,
                delay: Duration::from_secs(1 << expected_try),
            }]
        );
        machine.handle(MachineEvent::SessionRetryReady { from: session });
    }

    // Try 3 (`TRIES`) and Try 4: surfaces Unreachable while continuing retries.
    for expected_try in [TRIES, TRIES + 1] {
        let step = machine.handle(MachineEvent::SessionConnectFailed {
            from: session,
            failure: SessionFailure::Unreachable,
        });
        assert_eq!(machine.consecutive_failures(), expected_try);
        assert_eq!(
            step.outs,
            vec![RemoteOut::Pairing(PairingUpdate::Unreachable {
                computer: computer_of(&creds),
                tries: expected_try,
            })]
        );
        machine.handle(MachineEvent::SessionRetryReady { from: session });
    }

    // Connected resets consecutive_failures to 0, so a subsequent disconnect +
    // single failure is silent again.
    machine.handle(MachineEvent::SessionConnected {
        from: session,
        conn_id: 7,
        executed: DotContext::new(),
    });
    assert_eq!(machine.consecutive_failures(), 0);
    machine.handle(MachineEvent::SessionDisconnected { from: session });
    machine.handle(MachineEvent::SessionRetryReady { from: session });
    let after_reset = machine.handle(MachineEvent::SessionConnectFailed {
        from: session,
        failure: SessionFailure::Unreachable,
    });
    assert_eq!(machine.consecutive_failures(), 1);
    assert!(after_reset.outs.is_empty());
}

#[test]
fn outbox_monotonic_ids_partial_acks_reconnect_resend_and_forget_or_revoke_cleanup()
 {
    let mut host = HostFixture::new(0);
    let creds = host.mint_credentials();
    let replica = ReplicaId::from_bytes([3; 16]);
    let mut outbox = Outbox::with_replica(replica);
    outbox.bind_host(creds.host_id);
    let (mut machine, _) =
        RemoteMachine::boot("phone".into(), Some(creds), outbox, None);
    let session = From::Session(machine.session_gen());

    // Queue 4 requests while still connecting (offline): IDs 1..=4.
    for n in 1..=4 {
        machine.handle(MachineEvent::Workspace(WorkspaceEvent::Cancel {
            run: RunId(format!("offline-{n}").into()),
        }));
    }
    assert_eq!(machine.outbox().len(), 4);

    // Connect: all 4 resend in ascending order [1, 2, 3, 4].
    let connected = machine.handle(MachineEvent::SessionConnected {
        from: session,
        conn_id: 1,
        executed: DotContext::new(),
    });
    assert_eq!(
        pending_ids_from_save(&connected.commands),
        Some(vec![1, 2, 3, 4])
    );

    // Partial ack `Taken(2)` prunes 1..=2 and retains [3, 4].
    machine.handle(MachineEvent::SessionDown {
        from: session,
        cursor: None,
        down: Down::Ack { up: 2 },
    });
    let remaining: Vec<u64> =
        machine.outbox().pending().filter_map(|u| u.id()).collect();
    assert_eq!(remaining, vec![3, 4]);

    // Disconnect and reconnect where host already executed dot 3 too: only [4]
    // resends.
    machine.handle(MachineEvent::SessionDisconnected { from: session });
    machine.handle(MachineEvent::SessionRetryReady { from: session });
    let mut executed = DotContext::new();
    executed.insert(Dot::new(replica, 3));
    let reconnected = machine.handle(MachineEvent::SessionConnected {
        from: session,
        conn_id: 2,
        executed,
    });
    assert_eq!(pending_ids_from_save(&reconnected.commands), Some(vec![4]));

    // Disconnect and receive `Revoked`: credentials & session wipe cleanly.
    machine.handle(MachineEvent::SessionDisconnected { from: session });
    machine.handle(MachineEvent::SessionRetryReady { from: session });
    let revoked = machine.handle(MachineEvent::SessionConnectFailed {
        from: session,
        failure: SessionFailure::Revoked,
    });
    assert!(machine.credentials().is_none());
    assert_eq!(machine.session_state(), &SessionState::Unpaired {});
    assert!(revoked.commands.contains(&DriverCommand::DeleteCredentials));

    // Explicit `Forget` wipes pending outbox entries while keeping monotonic
    // sequence IDs (next push gets ID 5, never reusing 1..=4).
    machine.handle(MachineEvent::Forget);
    assert!(machine.outbox().is_empty());
    let next =
        machine.handle(MachineEvent::Workspace(WorkspaceEvent::Cancel {
            run: RunId("after-forget".into()),
        }));
    let saved = next
        .commands
        .iter()
        .find_map(|cmd| match cmd {
            DriverCommand::SaveOutbox { snapshot, .. } => Some(snapshot),
            _ => None,
        })
        .unwrap();
    let ids: Vec<u64> = saved.pending().filter_map(|u| u.id()).collect();
    assert_eq!(ids, vec![5]);
}

#[test]
fn typed_pairing_requires_matching_fingerprint_trust_and_cancel_drops_secret() {
    let mut host = HostFixture::new(0);
    let mut machine = RemoteMachine::new(
        "phone",
        Outbox::with_replica(ReplicaId::from_bytes([4; 16])),
    );

    // Typed -> ProbeFinished -> Compare -> Cancel -> Trust must NOT pair.
    machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
        PairRequest::Typed {
            address: host.address.clone(),
            secret: host.secret.clone(),
        },
    )));
    let p1 = From::Pairing(machine.pairing_gen());
    machine.handle(MachineEvent::ProbeFinished {
        from: p1,
        result: Ok(host.fingerprint),
    });
    assert!(matches!(
        machine.pairing_state(),
        PairingState::AwaitingTrust { .. }
    ));
    machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
        PairRequest::Cancel,
    )));
    assert_eq!(machine.pairing_state(), &PairingState::Idle {});
    assert!(
        machine
            .handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
                PairRequest::Trust(host.fingerprint),
            )))
            .is_empty()
    );

    // Typed -> ProbeFinished -> Compare -> Trust(wrong) ignored -> Trust(right)
    // pairs and connects.
    machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
        PairRequest::Typed {
            address: host.address.clone(),
            secret: host.secret.clone(),
        },
    )));
    let p2 = From::Pairing(machine.pairing_gen());
    machine.handle(MachineEvent::ProbeFinished {
        from: p2,
        result: Ok(host.fingerprint),
    });
    assert!(
        machine
            .handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
                PairRequest::Trust(Fingerprint([0xFF; 32])),
            )))
            .is_empty()
    );
    let trust_step = machine.handle(MachineEvent::Workspace(
        WorkspaceEvent::Pair(PairRequest::Trust(host.fingerprint)),
    ));
    let p3 = From::Pairing(machine.pairing_gen());
    assert!(trust_step.commands.iter().any(|cmd| matches!(
        cmd,
        DriverCommand::Pair { from, .. } if *from == p3
    )));
    let creds = host.mint_credentials();
    machine.handle(MachineEvent::PairFinished {
        from: p3,
        result: Ok(PairedSession {
            credentials: creds.clone(),
            conn_id: 1,
            executed: DotContext::new(),
            store_error: None,
        }),
    });
    assert_eq!(machine.pairing_state(), &PairingState::Idle {});
    assert_eq!(machine.credentials(), Some(&creds));
    assert_eq!(machine.active_connection(), Some(1));
}

#[test]
fn scan_cancel_and_switching_computers_mid_session_preserve_session_and_isolate_outbox()
 {
    let mut host_a = HostFixture::new(0);
    let mut host_b = HostFixture::new(1);
    let creds_a = host_a.mint_credentials();
    let creds_b = host_b.mint_credentials();

    let mut outbox = Outbox::with_replica(ReplicaId::from_bytes([5; 16]));
    outbox.bind_host(creds_a.host_id);
    let (mut machine, _) = RemoteMachine::boot(
        "phone".into(),
        Some(creds_a.clone()),
        outbox,
        None,
    );
    let s1 = From::Session(machine.session_gen());
    machine.handle(MachineEvent::SessionConnected {
        from: s1,
        conn_id: 1,
        executed: DotContext::new(),
    });
    machine.handle(MachineEvent::Workspace(WorkspaceEvent::Cancel {
        run: RunId("for-host-a".into()),
    }));
    assert_eq!(machine.outbox().len(), 1);

    // Start QR scan mid-session, then cancel camera (`Ok(None)`): session with
    // `host_a` and its pending outbox stay completely intact!
    machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
        PairRequest::Scan,
    )));
    let scan_1 = From::Pairing(machine.pairing_gen());
    let cancel_step = machine.handle(MachineEvent::ScanFinished {
        from: scan_1,
        result: Ok(None),
    });
    assert!(cancel_step.outs.contains(&RemoteOut::NavigateBack));
    assert_eq!(machine.credentials(), Some(&creds_a));
    assert_eq!(machine.active_connection(), Some(1));
    assert_eq!(machine.outbox().len(), 1);

    // Now scan `host_b`'s code and finish pairing mid-session: `s1` is aborted,
    // `host_a`'s unacknowledged request is wiped, CRDT resets, and `host_b`
    // becomes active with 0 unsent items.
    machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
        PairRequest::Scan,
    )));
    let scan_2 = From::Pairing(machine.pairing_gen());
    machine.handle(MachineEvent::ScanFinished {
        from: scan_2,
        result: Ok(Some(host_b.pairing_code().to_string())),
    });
    let switch_step = machine.handle(MachineEvent::PairFinished {
        from: scan_2,
        result: Ok(PairedSession {
            credentials: creds_b.clone(),
            conn_id: 2,
            executed: DotContext::new(),
            store_error: None,
        }),
    });
    assert!(switch_step.commands.contains(&DriverCommand::AbortSession));
    assert!(switch_step.commands.contains(&DriverCommand::DeleteReplica));
    assert!(switch_step.outs.contains(&RemoteOut::ResetCrdt));
    assert_eq!(
        pending_ids_from_save(&switch_step.commands),
        Some(Vec::new())
    );
    assert_eq!(machine.credentials(), Some(&creds_b));
    assert_eq!(machine.active_connection(), Some(2));
    assert!(machine.outbox().is_empty());
}
