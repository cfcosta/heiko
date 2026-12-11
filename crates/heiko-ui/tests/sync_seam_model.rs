//! Fast, zero-I/O, production-backed Hegel state-machine model and
//! deterministic regression tests driving the real sync seams end-to-end:
//!
//!   `RemoteMachine` + `HeadlessWorkspace`
//!     <-> fault-injecting in-memory frame / clock / disk bus
//!     <-> `ServerCore` + in-memory `Devices`
//!     <-> `MirrorReactor` + host `Synced`
//!
//! Zero TCP sockets, zero TLS handshakes, zero filesystem writes.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};

use hegel::{TestCase, generators as gs};
use heiko_agent::tool::RunId;
use heiko_crdt::dot::{Dot, Hlc, HlcClock, ReplicaId};
use heiko_remote::{
    Address,
    Clock,
    CommitUpDecision,
    ConnId,
    Credentials,
    Down,
    FeedCursor,
    Fingerprint,
    HelloDecision,
    Payload,
    Refusal,
    ServerAction,
    ServerCore,
    ServerEvent,
    Up,
    devices::Devices,
    feed::Feed,
    outbox::Outbox,
    wire::{Answer, Hello, VERSION},
};
use heiko_ui::mirror::{MirrorReactor, MirrorTarget, from_phone};
use heiko_ui_plugin::ProjectId;
use heiko_ui_state::{
    catalog::{Catalog, Project, Repo},
    class_a::ClassAState,
    remote::machine::{
        DriverCommand,
        From,
        MachineEvent,
        PairedSession,
        RemoteMachine,
        RemoteOut,
        SessionFailure,
        SessionState,
    },
    update::HostUpdate,
    view::RunView,
    workspace::{
        ClassAStamp,
        RunFlows,
        Synced,
        WorkspaceEvent,
        headless::HeadlessWorkspace,
    },
};

const TEST_FINGERPRINT: Fingerprint = Fingerprint([0x42; 32]);
const SMALL_REPLAY_CAP: usize = 4;

#[derive(Clone)]
struct VirtualClock {
    now: Arc<Mutex<Instant>>,
}

impl VirtualClock {
    fn new() -> Self {
        Self {
            now: Arc::new(Mutex::new(Instant::now())),
        }
    }

    fn advance(&self, delta: Duration) {
        *self.now.lock().expect("clock") += delta;
    }
}

impl Clock for VirtualClock {
    fn now(&self) -> SystemTime {
        SystemTime::UNIX_EPOCH
    }

    fn instant(&self) -> Instant {
        *self.now.lock().expect("clock")
    }
}

struct HostSyncedTarget<'a> {
    synced: &'a mut Synced,
    flows: &'a mut RunFlows,
    hlc: &'a mut HlcClock,
    now: u64,
}

impl MirrorTarget for HostSyncedTarget<'_> {
    fn synced(&self) -> &Synced {
        self.synced
    }

    fn apply_class_a(&mut self, state: Box<ClassAState>) {
        let _ = self.synced.apply_update(
            self.flows,
            self.hlc,
            self.now,
            &HostUpdate::ClassADelta(state),
        );
    }
}

#[derive(Debug, Clone)]
struct PendingHostUp {
    dot: Dot,
    event: WorkspaceEvent,
}

/// Fault-injecting in-memory bus wiring production `RemoteMachine` +
/// `HeadlessWorkspace` to production `ServerCore` + `MirrorReactor` with an
/// independent oracle.
struct SyncSeamHarness {
    clock: VirtualClock,
    hlc_now: u64,

    // Phone side (production)
    phone_machine: RemoteMachine,
    phone_ws: HeadlessWorkspace,
    phone_creds: Option<Credentials>,
    phone_conn_id: Option<ConnId>,
    phone_feed_id: Option<ReplicaId>,
    pending_connect: Option<(From, Credentials, ReplicaId, Option<FeedCursor>)>,
    pending_retry: Option<From>,

    // Host side (production)
    server: ServerCore,
    devices: Devices,
    mirror: MirrorReactor,
    host_synced: Synced,
    host_flows: RunFlows,
    host_hlc: HlcClock,
    device_id: Option<String>,

    // Simulated durable host disk
    persisted_devices_cbor: Vec<u8>,
    persisted_host_synced: Synced,
    persisted_applied_dots: BTreeMap<Dot, usize>,

    // In-memory network & host persistence queues
    next_conn_id: u64,
    up_wire: VecDeque<(ConnId, Up)>,
    down_wire: VecDeque<(ConnId, Down)>,
    pending_host_ups: VecDeque<PendingHostUp>,

    // Independent oracle
    oracle_acked_ids: BTreeSet<u64>,
    oracle_durable_edits: BTreeMap<u64, String>,
    oracle_last_ack_per_conn: BTreeMap<u64, u64>,
}

impl SyncSeamHarness {
    fn new() -> Self {
        let clock = VirtualClock::new();
        let devices = Devices::in_memory(Arc::new(clock.clone()));
        let persisted_devices_cbor = devices.encode().expect("encode devices");
        let server = ServerCore::with_feed(
            "desk".into(),
            Feed::keeping(0, SMALL_REPLAY_CAP),
        );
        let mut mirror = MirrorReactor::new();
        mirror.set_mirrored(true);

        let host_replica = ReplicaId::from_bytes([1; 16]);
        let phone_replica = ReplicaId::from_bytes([2; 16]);
        let mut host_synced = Synced::default();
        let mut host_flows = RunFlows::default();
        let mut host_hlc = HlcClock::new(host_replica);

        // Seed 3 projects so Class A hide/show edits have real targets.
        let mut catalog = Catalog::default();
        for idx in 0..3 {
            let pid = format!("proj-{idx}");
            let repo =
                Repo::new(format!("repo-{idx}"), format!("/repos/{idx}"))
                    .in_project(pid.clone());
            catalog.projects.push(Project::new(
                pid.clone(),
                pid,
                [repo.id.clone()],
            ));
            catalog.repos.push(repo);
        }
        let _ = host_synced.apply_update(
            &mut host_flows,
            &mut host_hlc,
            1_000,
            &HostUpdate::catalog(catalog),
        );

        let outbox = Outbox::with_replica(phone_replica);
        let (phone_machine, boot_step) =
            RemoteMachine::boot("Pixel".into(), None, outbox, None);
        let mut phone_ws = HeadlessWorkspace::new(phone_replica);
        for out in boot_step.outs {
            if let RemoteOut::RestoreClassA(ca) = out {
                phone_ws.restore_class_a(*ca, 1_000);
            }
        }

        let persisted_host_synced = host_synced.clone();
        let mut harness = Self {
            clock,
            hlc_now: 2_000,
            phone_machine,
            phone_ws,
            phone_creds: None,
            phone_conn_id: None,
            phone_feed_id: None,
            pending_connect: None,
            pending_retry: None,
            server,
            devices,
            mirror,
            host_synced,
            host_flows,
            host_hlc,
            device_id: None,
            persisted_devices_cbor,
            persisted_host_synced,
            persisted_applied_dots: BTreeMap::new(),
            next_conn_id: 1,
            up_wire: VecDeque::new(),
            down_wire: VecDeque::new(),
            pending_host_ups: VecDeque::new(),
            oracle_acked_ids: BTreeSet::new(),
            oracle_durable_edits: BTreeMap::new(),
            oracle_last_ack_per_conn: BTreeMap::new(),
        };
        harness.pair_phone(true);
        harness
    }

    fn tick_hlc(&mut self) -> u64 {
        self.hlc_now += 1_000;
        self.hlc_now
    }

    fn alloc_conn(&mut self) -> ConnId {
        let id = ConnId::new(self.next_conn_id);
        self.next_conn_id += 1;
        id
    }

    fn test_address() -> Address {
        Address {
            host: "127.0.0.1".into(),
            port: 7443,
        }
    }

    /// Pairs the phone through `ServerCore::begin_hello` + `finish_hello` and
    /// activates the session on `RemoteMachine`. Returns `true` if pairing
    /// succeeded.
    fn pair_phone(&mut self, devices_save_ok: bool) -> bool {
        let secret = self.devices.open_secret();
        let conn = self.alloc_conn();
        let replica = self.phone_machine.outbox().replica();
        let hello = Hello::Pair {
            version: VERSION,
            replica,
            secret: secret.as_str().to_owned(),
            name: "Pixel".into(),
        };
        let mut pending =
            match self.server.begin_hello(conn, hello, &mut self.devices) {
                HelloDecision::Refuse(_) => return false,
                HelloDecision::Persist(p) => p,
            };
        let undo = pending.take_undo().expect("pair undo");
        if devices_save_ok {
            self.persisted_devices_cbor =
                self.devices.encode().expect("encode devices");
        } else {
            self.devices.undo(undo);
        }
        let actions =
            self.server
                .finish_hello(*pending, devices_save_ok, &self.devices);
        if !devices_save_ok {
            assert!(
                actions
                    .iter()
                    .any(|a| matches!(a, ServerAction::Close { conn: c } if *c == conn)),
                "failed devices save must close connection"
            );
            assert!(!self.server.has_conn(conn));
            return false;
        }

        let mut welcome_answer = None;
        let mut remaining = Vec::new();
        for action in actions {
            if let ServerAction::Welcome {
                conn: c, answer, ..
            } = &action
                && *c == conn
            {
                welcome_answer = Some(answer.clone());
            } else {
                remaining.push(action);
            }
        }
        let Some(Answer::Welcome {
            host_id,
            host,
            device,
            token: Some(token),
            feed,
            executed,
            ..
        }) = welcome_answer
        else {
            panic!("expected Welcome with token on pair");
        };

        let creds = Credentials {
            version: VERSION,
            address: Self::test_address(),
            fingerprint: TEST_FINGERPRINT,
            host_id,
            host,
            device: device.clone(),
            token,
        };
        self.device_id = Some(device);
        self.phone_creds = Some(creds.clone());
        self.phone_conn_id = Some(conn);
        self.phone_feed_id = Some(feed);

        // Drive RemoteMachine pairing flow cleanly via Typed -> Trust -> PairFinished.
        let step1 = self.phone_machine.handle(MachineEvent::Workspace(
            WorkspaceEvent::Pair(heiko_ui_state::pairing::PairRequest::Typed {
                address: Self::test_address(),
                secret,
            }),
        ));
        self.process_machine_step(step1);
        let pairing_from = From::Pairing(self.phone_machine.pairing_gen());
        let step2 = self.phone_machine.handle(MachineEvent::ProbeFinished {
            from: pairing_from,
            result: Ok(TEST_FINGERPRINT),
        });
        self.process_machine_step(step2);
        let step3 = self.phone_machine.handle(MachineEvent::Workspace(
            WorkspaceEvent::Pair(heiko_ui_state::pairing::PairRequest::Trust(
                TEST_FINGERPRINT,
            )),
        ));
        self.process_machine_step(step3);
        let pair_from = From::Pairing(self.phone_machine.pairing_gen());
        let step4 = self.phone_machine.handle(MachineEvent::PairFinished {
            from: pair_from,
            result: Ok(PairedSession {
                credentials: creds,
                conn_id: conn.0,
                executed: executed.clone(),
                store_error: None,
            }),
        });
        assert!(
            self.phone_machine.active_connection() == Some(conn.0),
            "RemoteMachine must be Connected after PairFinished"
        );
        // Record any dots already acknowledged by `Welcome.executed`.
        for id in self.oracle_durable_edits.keys() {
            if executed.contains(Dot::new(replica, *id)) {
                self.oracle_acked_ids.insert(*id);
            }
        }
        self.process_machine_step(step4);
        self.dispatch_server_actions(remaining);
        true
    }

    fn process_machine_step(
        &mut self,
        step: heiko_ui_state::remote::machine::MachineStep,
    ) {
        let mut follow_up_ups = Vec::new();
        for out in step.outs {
            match out {
                RemoteOut::Host(update) => {
                    let now = self.tick_hlc();
                    let _ = self.phone_ws.apply(&update, now);
                }
                RemoteOut::RootHeartbeat { generation, root } => {
                    follow_up_ups.extend(
                        self.phone_ws.reconcile_heartbeat(generation, &root),
                    );
                }
                RemoteOut::MerkleReply {
                    generation,
                    domain,
                    target_root,
                    answers,
                } => {
                    let now = self.tick_hlc();
                    let applied = self.phone_ws.apply_merkle_reply(
                        generation,
                        domain,
                        target_root,
                        &answers,
                        now,
                    );
                    follow_up_ups.extend(applied.ups);
                }
                RemoteOut::MerklePut {
                    generation,
                    domain,
                    target_root,
                    entries,
                    chunks,
                    deleted,
                } => {
                    let now = self.tick_hlc();
                    let _ = self.phone_ws.apply_merkle_put(
                        generation,
                        domain,
                        target_root,
                        entries,
                        &chunks,
                        &deleted,
                        now,
                    );
                }
                RemoteOut::ResetCrdt => {
                    self.phone_ws.reset_replica();
                }
                RemoteOut::RestoreClassA(ca) => {
                    let now = self.tick_hlc();
                    let _ = self.phone_ws.restore_class_a(*ca, now);
                }
                RemoteOut::RestoreReplica(rep) => {
                    let now = self.tick_hlc();
                    let _ = self.phone_ws.restore_replica(*rep, now);
                }
                RemoteOut::PhoneName(_)
                | RemoteOut::StartPairing(_)
                | RemoteOut::Pairing(_)
                | RemoteOut::NavigateBack
                | RemoteOut::PersistReplica
                | RemoteOut::Alert { .. } => {}
            }
        }

        let mut saves = Vec::new();
        for cmd in step.commands {
            match cmd {
                DriverCommand::SaveOutbox { save, .. } => saves.push(save),
                DriverCommand::SendUps { conn_id, ups } => {
                    for up in ups {
                        self.up_wire.push_back((ConnId::new(conn_id), up));
                    }
                }
                DriverCommand::WaitSaveRetry { .. } => {}
                DriverCommand::SendEphemeral { conn_id, up } => {
                    self.up_wire.push_back((ConnId::new(conn_id), up));
                }
                DriverCommand::ConnectSession {
                    from,
                    credentials,
                    replica,
                    last_seq,
                } => {
                    self.pending_connect =
                        Some((from, credentials, replica, last_seq));
                }
                DriverCommand::WaitRetry { from, .. } => {
                    self.pending_retry = Some(from);
                }
                DriverCommand::DeleteCredentials => {
                    self.phone_creds = None;
                }
                DriverCommand::AbortSession => {
                    self.pending_connect = None;
                    self.pending_retry = None;
                }
                DriverCommand::AbortPairing
                | DriverCommand::Scan { .. }
                | DriverCommand::Probe { .. }
                | DriverCommand::Pair { .. }
                | DriverCommand::ActivatePairedConnection { .. }
                | DriverCommand::DeleteReplica => {}
            }
        }

        // The phone's disk always succeeds here.
        for save in saves {
            let next = self.phone_machine.handle(MachineEvent::OutboxSaved {
                save,
                result: Ok(()),
            });
            self.process_machine_step(next);
        }

        for up in follow_up_ups {
            let next = self.phone_machine.handle(MachineEvent::SendUp(up));
            self.process_machine_step(next);
        }
    }

    fn dispatch_server_actions(&mut self, actions: Vec<ServerAction>) {
        for action in actions {
            match action {
                ServerAction::Welcome { .. } | ServerAction::Refuse { .. } => {}
                ServerAction::Send { conn, down } => {
                    self.down_wire.push_back((conn, down));
                }
                ServerAction::SendMany { conns, down } => {
                    for conn in conns {
                        self.down_wire.push_back((conn, down.clone()));
                    }
                }
                ServerAction::SendBatch { conn, downs } => {
                    for down in downs {
                        self.down_wire.push_back((conn, down));
                    }
                }
                ServerAction::Close { conn } => {
                    if self.phone_conn_id == Some(conn) {
                        self.phone_conn_id = None;
                        self.phone_feed_id = None;
                        let from =
                            From::Session(self.phone_machine.session_gen());
                        let step = self
                            .phone_machine
                            .handle(MachineEvent::SessionDisconnected { from });
                        self.process_machine_step(step);
                    }
                }
                ServerAction::Event(event) => self.handle_server_event(event),
            }
        }
    }

    fn handle_server_event(&mut self, event: ServerEvent) {
        match event {
            ServerEvent::NeedSnapshot { conn, device } => {
                self.mirror.see(&device.id);
                let bodies: Vec<Payload> = self
                    .mirror
                    .snapshot(&self.host_synced)
                    .into_iter()
                    .map(Payload::new)
                    .collect();
                let actions = self.server.snapshot(conn, bodies);
                self.dispatch_server_actions(actions);
            }
            ServerEvent::Up {
                dot, device, body, ..
            } => {
                let Some(phone_up) = from_phone(body.into_vec()) else {
                    if let Some(dot) = dot {
                        self.commit_dot_now(dot, true, true);
                    }
                    return;
                };
                let now = self.tick_hlc();
                let mut target = HostSyncedTarget {
                    synced: &mut self.host_synced,
                    flows: &mut self.host_flows,
                    hlc: &mut self.host_hlc,
                    now,
                };
                let step = self.mirror.handle_phone_up(
                    &device.id,
                    phone_up,
                    None,
                    &mut target,
                );
                for feed in step.feeds {
                    self.dispatch_mirror_feed(feed);
                }
                if step.events.is_empty() {
                    // Pure read-only/view request (no host driver durability needed).
                    if let Some(dot) = dot {
                        self.commit_dot_now(dot, true, true);
                    }
                } else {
                    for (ws_ev, _) in step.events {
                        if let Some(dot) = dot {
                            self.pending_host_ups
                                .push_back(PendingHostUp { dot, event: ws_ev });
                        } else {
                            // Ephemeral SyncClassA/event: apply immediately.
                            self.apply_host_workspace_event(&ws_ev);
                        }
                    }
                }
            }
            ServerEvent::Left { device } => {
                self.mirror.leave(&device);
            }
            ServerEvent::DevicesChanged(_) => {}
        }
    }

    fn dispatch_mirror_feed(&mut self, feed: heiko_ui_plugin::app::Feed) {
        let payload = Payload::new(feed.body);
        let actions = match (feed.transient, feed.target.as_deref()) {
            (true, Some(device)) => self.server.transient_to(device, payload),
            (true, None) => self.server.transient(payload),
            (false, _) => self.server.broadcast(payload),
        };
        self.dispatch_server_actions(actions);
    }

    fn apply_host_workspace_event(&mut self, event: &WorkspaceEvent) {
        let now = self.tick_hlc();
        match event {
            WorkspaceEvent::SyncClassA(state) => {
                let update = HostUpdate::ClassADelta(state.clone());
                let (feeds, _) = self.mirror.apply_update(
                    &mut self.host_synced,
                    &mut self.host_flows,
                    &mut self.host_hlc,
                    now,
                    &update,
                );
                if let Some(feed) = self.mirror.feed_update(&update) {
                    self.dispatch_mirror_feed(feed);
                }
                for feed in feeds {
                    self.dispatch_mirror_feed(feed);
                }
            }
            WorkspaceEvent::HideProject { project, class_a } => {
                let delta = class_a
                    .as_ref()
                    .and_then(|s| s.delta.as_deref().cloned())
                    .unwrap_or_else(|| {
                        let replica = self.host_hlc.replica();
                        ClassAState::new()
                            .hide_project(project.0.clone(), replica)
                    });
                let update = HostUpdate::ClassADelta(Box::new(delta));
                let (feeds, _) = self.mirror.apply_update(
                    &mut self.host_synced,
                    &mut self.host_flows,
                    &mut self.host_hlc,
                    now,
                    &update,
                );
                if let Some(feed) = self.mirror.feed_update(&update) {
                    self.dispatch_mirror_feed(feed);
                }
                for feed in feeds {
                    self.dispatch_mirror_feed(feed);
                }
            }
            _ => {}
        }
    }

    fn commit_dot_now(&mut self, dot: Dot, ok: bool, devices_save_ok: bool) {
        let decision = self.server.begin_commit_up(dot, ok, &mut self.devices);
        let actions = match decision {
            CommitUpDecision::Done(actions) => actions,
            CommitUpDecision::Persist(mut pending) => {
                let undo = pending.take_undo().expect("commit undo");
                if devices_save_ok {
                    self.persisted_devices_cbor =
                        self.devices.encode().expect("encode devices");
                } else {
                    self.devices.undo(undo);
                }
                self.server.finish_commit_up(pending, devices_save_ok)
            }
        };
        self.dispatch_server_actions(actions);
    }

    /// Phone performs a durable Class A edit (hiding a project) via
    /// `HeadlessWorkspace` + `RemoteMachine`.
    fn phone_hide_project(&mut self, project_idx: usize) {
        if self.phone_machine.credentials().is_none() {
            return;
        }
        let project = format!("proj-{}", project_idx % 3);
        let replica = self.phone_machine.outbox().replica();
        let delta = self
            .phone_ws
            .synced
            .crdt
            .hide_project(project.clone(), replica);
        let now = self.tick_hlc();
        let _ = self
            .phone_ws
            .apply(&HostUpdate::ClassADelta(Box::new(delta.clone())), now);
        let step = self.phone_machine.handle(MachineEvent::Workspace(
            WorkspaceEvent::HideProject {
                project: ProjectId(project.clone()),
                class_a: Some(ClassAStamp::new(
                    Hlc {
                        millis: now,
                        logical: 0,
                        replica,
                    },
                    Some(delta),
                )),
            },
        ));
        if let Some(assigned_id) = self
            .phone_machine
            .outbox()
            .pending()
            .last()
            .and_then(|u| u.id())
        {
            self.oracle_durable_edits.insert(assigned_id, project);
        }
        self.process_machine_step(step);
    }

    /// Host creates/updates a run and broadcasts it through `MirrorReactor` ->
    /// `ServerCore`.
    fn host_upsert_run(&mut self, run_idx: usize, step_num: usize) {
        let id = RunId(format!("run-{}", run_idx % 3).into());
        let mut rv = RunView::new(id, "coder", "repo-0", "gpt-5");
        rv.title = format!("title-{step_num}");
        let update = HostUpdate::Run(Box::new(rv));
        let now = self.tick_hlc();
        if let Some(feed) = self.mirror.feed_update(&update) {
            self.dispatch_mirror_feed(feed);
        }
        let (feeds, _) = self.mirror.apply_update(
            &mut self.host_synced,
            &mut self.host_flows,
            &mut self.host_hlc,
            now,
            &update,
        );
        for feed in feeds {
            self.dispatch_mirror_feed(feed);
        }
        self.persisted_host_synced = self.host_synced.clone();
    }

    /// Delivers the next queued `Up` frame from the phone to `ServerCore`.
    fn deliver_next_up(&mut self) -> bool {
        let Some((conn, up)) = self.up_wire.pop_front() else {
            return false;
        };
        let actions = match up {
            Up::Up { id, body } => {
                self.server.up(conn, id, body, &self.devices)
            }
            Up::Ephemeral { body } => {
                self.server.ephemeral(conn, body, &self.devices)
            }
        };
        self.dispatch_server_actions(actions);
        true
    }

    /// Drops an in-flight `Up` frame and severs the connection (matching
    /// reliable in-order TLS/WebSocket transport semantics: a lost uplink
    /// frame breaks the stream rather than delivering later frames past a gap).
    fn drop_next_up(&mut self) -> bool {
        if self.up_wire.pop_front().is_none() {
            return false;
        }
        self.up_wire.clear();
        self.disconnect_phone();
        true
    }

    /// Delivers the next queued `Down` frame from `ServerCore` to
    /// `RemoteMachine` and verifies ordered-Ack invariants.
    fn deliver_next_down(&mut self) -> bool {
        let Some((conn, down)) = self.down_wire.pop_front() else {
            return false;
        };
        if self.phone_conn_id != Some(conn) {
            return true;
        }
        if let Down::Ack { up } = &down {
            let prev = self
                .oracle_last_ack_per_conn
                .get(&conn.0)
                .copied()
                .unwrap_or(0);
            assert!(
                *up >= prev,
                "Down::Ack went backwards on {conn:?}: {up} < {prev}"
            );
            self.oracle_last_ack_per_conn.insert(conn.0, *up);
            for item in self.phone_machine.outbox().pending() {
                if let Some(id) = item.id()
                    && id <= *up
                {
                    self.oracle_acked_ids.insert(id);
                }
            }
        }
        let cursor = down.seq().and_then(|seq| {
            self.phone_feed_id.map(|feed| FeedCursor { feed, seq })
        });
        let from = From::Session(self.phone_machine.session_gen());
        let step = self.phone_machine.handle(MachineEvent::SessionDown {
            from,
            cursor,
            down,
        });
        self.process_machine_step(step);
        // A phone that gave up on the session (a sequence gap or an
        // unreadable update) closes its socket, as the driver's
        // `AbortSession` does.
        if self.phone_machine.active_connection().is_none()
            && self.phone_conn_id == Some(conn)
        {
            self.phone_conn_id = None;
            self.phone_feed_id = None;
            let actions = self.server.leave(conn);
            self.dispatch_server_actions(actions);
        }
        true
    }

    /// Drops one `Down` frame in flight (simulating network loss).
    fn drop_next_down(&mut self) -> bool {
        self.down_wire.pop_front().is_some()
    }

    /// Completes one pending host durable `Up` (either front or back for
    /// out-of-order completion!), with controllable host persistence and
    /// `phones.cbor` save success/failure.
    fn commit_pending_up(
        &mut self,
        pick_last: bool,
        host_persist_ok: bool,
        devices_save_ok: bool,
    ) -> bool {
        let pending = if pick_last {
            self.pending_host_ups.pop_back()
        } else {
            self.pending_host_ups.pop_front()
        };
        let Some(pending) = pending else {
            return false;
        };
        if host_persist_ok {
            // `ServerCore` must never dispatch a dot that is already durably
            // recorded in `phones.cbor`!
            let persisted_devices = Devices::decode(
                &self.persisted_devices_cbor,
                Arc::new(self.clock.clone()),
            )
            .expect("decode persisted devices");
            assert!(
                !persisted_devices.is_executed(pending.dot),
                "ServerCore dispatched already-executed dot {:?}",
                pending.dot
            );
            // Host application state applies each dot idempotently (a retry
            // after a prior `phones.cbor` save failure sees `dot` already
            // applied in host state and skips duplicating side effects).
            let count =
                self.persisted_applied_dots.entry(pending.dot).or_insert(0);
            if *count == 0 {
                *count = 1;
                self.apply_host_workspace_event(&pending.event);
                self.persisted_host_synced = self.host_synced.clone();
            }
        }
        self.commit_dot_now(pending.dot, host_persist_ok, devices_save_ok);
        true
    }

    /// Disconnects the phone abruptly (cuts the socket on both ends).
    fn disconnect_phone(&mut self) {
        if let Some(conn) = self.phone_conn_id.take() {
            self.phone_feed_id = None;
            let actions = self.server.leave(conn);
            self.dispatch_server_actions(actions);
            let from = From::Session(self.phone_machine.session_gen());
            let step = self
                .phone_machine
                .handle(MachineEvent::SessionDisconnected { from });
            self.process_machine_step(step);
        }
    }

    /// Drives any pending retry timer and reconnect (`Hello::Resume`) through
    /// `ServerCore::begin_hello` + `finish_hello`.
    fn reconnect_phone(&mut self, devices_save_ok: bool) -> bool {
        if let Some(from) = self.pending_retry.take() {
            let step = self
                .phone_machine
                .handle(MachineEvent::SessionRetryReady { from });
            self.process_machine_step(step);
        }
        let Some((from, credentials, replica, last_seq)) =
            self.pending_connect.take()
        else {
            return false;
        };
        let conn = self.alloc_conn();
        let hello = Hello::Resume {
            version: VERSION,
            replica,
            token: credentials.token,
            last: last_seq,
        };
        let mut pending =
            match self.server.begin_hello(conn, hello, &mut self.devices) {
                HelloDecision::Refuse(refusal) => {
                    let failure = match refusal {
                        Refusal::UnknownToken => SessionFailure::Revoked,
                        Refusal::Version { .. } => SessionFailure::Rejected {
                            reason: "version".into(),
                        },
                        Refusal::BadSecret => SessionFailure::Unreachable,
                    };
                    let step = self.phone_machine.handle(
                        MachineEvent::SessionConnectFailed { from, failure },
                    );
                    self.process_machine_step(step);
                    return false;
                }
                HelloDecision::Persist(p) => p,
            };
        let undo = pending.take_undo().expect("resume undo");
        if devices_save_ok {
            self.persisted_devices_cbor =
                self.devices.encode().expect("encode devices");
        } else {
            self.devices.undo(undo);
        }
        let actions =
            self.server
                .finish_hello(*pending, devices_save_ok, &self.devices);
        if !devices_save_ok {
            let step =
                self.phone_machine
                    .handle(MachineEvent::SessionConnectFailed {
                        from,
                        failure: SessionFailure::Unreachable,
                    });
            self.process_machine_step(step);
            return false;
        }

        let mut welcome_answer = None;
        let mut remaining = Vec::new();
        for action in actions {
            if let ServerAction::Welcome {
                conn: c, answer, ..
            } = &action
                && *c == conn
            {
                welcome_answer = Some(answer.clone());
            } else {
                remaining.push(action);
            }
        }
        let Some(Answer::Welcome {
            device,
            feed,
            executed,
            ..
        }) = welcome_answer
        else {
            let step =
                self.phone_machine
                    .handle(MachineEvent::SessionConnectFailed {
                        from,
                        failure: SessionFailure::Revoked,
                    });
            self.process_machine_step(step);
            return false;
        };

        self.mirror.see(&device);
        self.phone_conn_id = Some(conn);
        self.phone_feed_id = Some(feed);
        for id in self.oracle_durable_edits.keys() {
            if executed.contains(Dot::new(replica, *id)) {
                self.oracle_acked_ids.insert(*id);
            }
        }
        let step = self.phone_machine.handle(MachineEvent::SessionConnected {
            from,
            conn_id: conn.0,
            executed,
        });
        self.process_machine_step(step);
        self.dispatch_server_actions(remaining);
        true
    }

    /// Simulates a hard host crash and restart: volatile `ServerCore`,
    /// `MirrorReactor`, and `pending_host_ups` are discarded; `Devices` and
    /// `host_synced` are reloaded strictly from simulated durable disk.
    fn host_restart(&mut self) {
        self.pending_host_ups.clear();
        self.up_wire.clear();
        self.down_wire.clear();
        self.disconnect_phone();

        self.devices = Devices::decode(
            &self.persisted_devices_cbor,
            Arc::new(self.clock.clone()),
        )
        .expect("decode persisted devices");
        self.server = ServerCore::with_feed(
            "desk".into(),
            Feed::keeping(0, SMALL_REPLAY_CAP),
        );
        self.mirror = MirrorReactor::new();
        self.mirror.set_mirrored(true);
        self.host_synced = self.persisted_host_synced.clone();
    }

    /// Revokes the phone on the host, verifies revocation closes its
    /// connection and refuses its old token, then re-pairs the same replica.
    fn revoke_and_repair(&mut self) {
        let Some(device_id) = self.device_id.clone() else {
            return;
        };
        let Some(_undo) = self.devices.revoke(&device_id) else {
            return;
        };
        self.persisted_devices_cbor =
            self.devices.encode().expect("encode devices after revoke");
        let actions = self.server.revoked(&device_id);
        self.dispatch_server_actions(actions);
        // Attempt reconnect with the revoked token: must transition to Unpaired.
        let _ = self.reconnect_phone(true);
        assert!(
            matches!(
                self.phone_machine.session_state(),
                SessionState::Unpaired {}
            ),
            "revoked phone must transition to Unpaired after UnknownToken"
        );
        // Re-pair same replica: executed dots remain intact!
        assert!(self.pair_phone(true));
    }

    /// Fires a host `MirrorReactor::heartbeat_feeds` tick to connected phones.
    fn host_heartbeat(&mut self) {
        for feed in self.mirror.heartbeat_feeds(&self.host_synced) {
            self.dispatch_mirror_feed(feed);
        }
    }

    /// Asserts all safety invariants that must hold at every intermediate step.
    fn assert_step_invariants(&self) {
        let replica = self.phone_machine.outbox().replica();
        let persisted_devices = Devices::decode(
            &self.persisted_devices_cbor,
            Arc::new(self.clock.clone()),
        )
        .expect("persisted devices valid");

        // 1. Durability: every acked phone edit must be durably recorded in
        //    both `phones.cbor` (`executed`) and durable host state.
        for &acked_id in &self.oracle_acked_ids {
            let dot = Dot::new(replica, acked_id);
            assert!(
                persisted_devices.is_executed(dot),
                "acked edit {acked_id} missing from persisted phones.cbor executed set"
            );
            assert!(
                self.persisted_applied_dots.contains_key(&dot),
                "acked edit {acked_id} was never durably applied on host"
            );
        }

        // 2. Idempotency: no durable dot was ever executed more than once.
        for (dot, count) in &self.persisted_applied_dots {
            assert_eq!(
                *count, 1,
                "dot {dot:?} executed {count} times (must be at most once)"
            );
        }
    }

    /// Quiesces the system (ensuring paired + connected, draining all frames,
    /// committing all pending host ups, and running heartbeat anti-entropy)
    /// and asserts full Class A + Class B convergence.
    fn quiesce_and_assert_convergence(&mut self) {
        if matches!(
            self.phone_machine.session_state(),
            SessionState::Unpaired {}
        ) {
            assert!(self.pair_phone(true));
        }
        if self.phone_conn_id.is_none() {
            let _ = self.reconnect_phone(true);
        }

        for _round in 0..24 {
            let mut progressed = false;
            if self.phone_conn_id.is_none() && self.reconnect_phone(true) {
                progressed = true;
            }
            while self.deliver_next_up() {
                progressed = true;
            }
            while self.commit_pending_up(false, true, true) {
                progressed = true;
            }
            while self.deliver_next_down() {
                progressed = true;
            }
            if !progressed {
                break;
            }
        }

        // Trigger heartbeat anti-entropy and drain until steady state.
        for _ in 0..8 {
            self.host_heartbeat();
            let mut progressed = false;
            while self.deliver_next_down() {
                progressed = true;
            }
            while self.deliver_next_up() {
                progressed = true;
            }
            while self.commit_pending_up(false, true, true) {
                progressed = true;
            }
            while self.deliver_next_down() {
                progressed = true;
            }
            if !progressed {
                break;
            }
        }

        self.assert_step_invariants();

        // Outbox must be completely drained.
        assert!(
            self.phone_machine.outbox().is_empty(),
            "phone outbox not empty after quiescence: {} pending",
            self.phone_machine.outbox().len()
        );

        // Every durable phone edit must be durably applied on the host.
        let replica = self.phone_machine.outbox().replica();
        for (&id, project) in &self.oracle_durable_edits {
            assert!(
                self.persisted_applied_dots
                    .contains_key(&Dot::new(replica, id)),
                "phone edit {id} ({project}) lost after convergence"
            );
            assert!(
                self.host_synced.crdt.hidden_projects.contains(project),
                "hidden project {project} missing from host CRDT"
            );
        }

        // Full Class A CRDT convergence.
        assert_eq!(
            self.phone_ws.synced.crdt, self.host_synced.crdt,
            "Class A CRDT did not converge between phone and host"
        );

        // Full Class B BLAKE3 Merkle convergence (Catalog + Runs).
        let phone_root = self.phone_ws.root_digest();
        let host_roots: BTreeMap<String, _> = self
            .mirror
            .root_digests(&self.host_synced)
            .into_iter()
            .map(|(dev, _, root)| (dev, root))
            .collect();
        let device_id = self.device_id.as_deref().expect("device paired");
        let host_root = host_roots
            .get(device_id)
            .expect("paired device present in host root_digests");
        assert_eq!(
            phone_root.catalog, host_root.catalog,
            "Class B Catalog Merkle root did not converge"
        );
        assert_eq!(
            phone_root.runs, host_root.runs,
            "Class B Runs Merkle root did not converge"
        );
    }
}

#[derive(Debug, Clone, Copy)]
enum SeamOp {
    PhoneHideProject(usize),
    HostUpsertRun(usize),
    DeliverUp,
    DropUp,
    DeliverDown,
    DropDown,
    CommitUp {
        pick_last: bool,
        host_ok: bool,
        devices_ok: bool,
    },
    Disconnect,
    Reconnect {
        devices_ok: bool,
    },
    HostRestart,
    RevokeAndRepair,
    Heartbeat,
    AdvanceClock,
}

hegel::pretty_print_as_debug!(SeamOp);

/// Production-backed Hegel state-machine model driving `RemoteMachine` +
/// `HeadlessWorkspace` <-> fault-injecting in-memory bus <-> `ServerCore` <->
/// `MirrorReactor` with zero sockets, TLS, or disk I/O.
#[hegel::test(test_cases = 300)]
fn sync_seam_model_preserves_durability_idempotency_and_convergence(
    tc: TestCase,
) {
    let ops = tc.draw(
        gs::vecs(gs::sampled_from(vec![
            SeamOp::PhoneHideProject(0),
            SeamOp::PhoneHideProject(1),
            SeamOp::PhoneHideProject(2),
            SeamOp::HostUpsertRun(0),
            SeamOp::HostUpsertRun(1),
            SeamOp::HostUpsertRun(2),
            SeamOp::DeliverUp,
            SeamOp::DeliverUp,
            SeamOp::DropUp,
            SeamOp::DeliverDown,
            SeamOp::DeliverDown,
            SeamOp::DropDown,
            SeamOp::CommitUp {
                pick_last: false,
                host_ok: true,
                devices_ok: true,
            },
            SeamOp::CommitUp {
                pick_last: true,
                host_ok: true,
                devices_ok: true,
            },
            SeamOp::CommitUp {
                pick_last: false,
                host_ok: false,
                devices_ok: true,
            },
            SeamOp::CommitUp {
                pick_last: false,
                host_ok: true,
                devices_ok: false,
            },
            SeamOp::Disconnect,
            SeamOp::Reconnect { devices_ok: true },
            SeamOp::Reconnect { devices_ok: false },
            SeamOp::HostRestart,
            SeamOp::RevokeAndRepair,
            SeamOp::Heartbeat,
            SeamOp::AdvanceClock,
        ]))
        .min_size(4)
        .max_size(32),
    );

    let mut h = SyncSeamHarness::new();
    for (step_idx, op) in ops.into_iter().enumerate() {
        match op {
            SeamOp::PhoneHideProject(idx) => h.phone_hide_project(idx),
            SeamOp::HostUpsertRun(idx) => h.host_upsert_run(idx, step_idx),
            SeamOp::DeliverUp => {
                h.deliver_next_up();
            }
            SeamOp::DropUp => {
                h.drop_next_up();
            }
            SeamOp::DeliverDown => {
                h.deliver_next_down();
            }
            SeamOp::DropDown => {
                h.drop_next_down();
            }
            SeamOp::CommitUp {
                pick_last,
                host_ok,
                devices_ok,
            } => {
                h.commit_pending_up(pick_last, host_ok, devices_ok);
            }
            SeamOp::Disconnect => h.disconnect_phone(),
            SeamOp::Reconnect { devices_ok } => {
                h.reconnect_phone(devices_ok);
            }
            SeamOp::HostRestart => h.host_restart(),
            SeamOp::RevokeAndRepair => h.revoke_and_repair(),
            SeamOp::Heartbeat => h.host_heartbeat(),
            SeamOp::AdvanceClock => h.clock.advance(Duration::from_secs(30)),
        }
        h.assert_step_invariants();
    }
    h.quiesce_and_assert_convergence();
}

// ---------------------------------------------------------------------------
// Deterministic edge-case regression tests
// ---------------------------------------------------------------------------

#[test]
fn out_of_order_commit_up_holds_ack_until_earlier_dot_commits() {
    let mut h = SyncSeamHarness::new();
    // Drain initial snapshot so phone is live.
    while h.deliver_next_down() {}

    // Pipeline two durable phone edits (id 1 and id 2).
    h.phone_hide_project(0);
    h.phone_hide_project(1);
    assert!(h.deliver_next_up());
    assert!(h.deliver_next_up());
    assert_eq!(h.pending_host_ups.len(), 2);

    // Commit #2 BEFORE #1: ServerCore must NOT emit Down::Ack { up: 2 } yet!
    assert!(h.commit_pending_up(true, true, true));
    let has_ack = h
        .down_wire
        .iter()
        .any(|(_, down)| matches!(down, Down::Ack { .. }));
    assert!(
        !has_ack,
        "Down::Ack must not be sent for #2 while earlier #1 is uncommitted"
    );

    // Now commit #1: both #1 and #2 must flush in order.
    assert!(h.commit_pending_up(false, true, true));
    let acks: Vec<u64> = h
        .down_wire
        .iter()
        .filter_map(|(_, down)| match down {
            Down::Ack { up } => Some(*up),
            _ => None,
        })
        .collect();
    assert_eq!(acks, vec![1, 2]);
    h.quiesce_and_assert_convergence();
}

#[test]
fn devices_save_failure_on_hello_rolls_back_and_keeps_secret_usable() {
    let clock = VirtualClock::new();
    let mut devices = Devices::in_memory(Arc::new(clock));
    let mut server = ServerCore::new("desk".into());
    let secret = devices.open_secret();
    let replica = ReplicaId::from_bytes([9; 16]);

    // First pairing attempt fails to persist `phones.cbor`: must roll back.
    let mut pending = match server.begin_hello(
        ConnId::new(1),
        Hello::Pair {
            version: VERSION,
            replica,
            secret: secret.as_str().to_owned(),
            name: "Pixel".into(),
        },
        &mut devices,
    ) {
        HelloDecision::Persist(p) => p,
        HelloDecision::Refuse(r) => panic!("unexpected refusal: {r:?}"),
    };
    let undo = pending.take_undo().unwrap();
    devices.undo(undo);
    let actions = server.finish_hello(*pending, false, &devices);
    assert_eq!(
        actions,
        vec![ServerAction::Close {
            conn: ConnId::new(1)
        }]
    );
    assert!(devices.list().is_empty());

    // The exact same secret must still pair cleanly once persistence succeeds.
    let pending2 = match server.begin_hello(
        ConnId::new(2),
        Hello::Pair {
            version: VERSION,
            replica,
            secret: secret.as_str().to_owned(),
            name: "Pixel".into(),
        },
        &mut devices,
    ) {
        HelloDecision::Persist(p) => p,
        HelloDecision::Refuse(r) => panic!("secret should still work: {r:?}"),
    };
    let actions2 = server.finish_hello(*pending2, true, &devices);
    assert!(
        actions2
            .iter()
            .any(|a| matches!(a, ServerAction::Welcome { conn, .. } if *conn == ConnId::new(2)))
    );
    assert_eq!(devices.list().len(), 1);
}

#[test]
fn devices_save_failure_on_commit_up_rolls_back_and_phone_retries_cleanly() {
    let mut h = SyncSeamHarness::new();
    while h.deliver_next_down() {}

    h.phone_hide_project(0);
    assert!(h.deliver_next_up());

    // Host persistence fails to save `phones.cbor`: ServerCore must roll back
    // `executed`, close the connection, and NOT send Down::Ack.
    assert!(h.commit_pending_up(false, true, false));
    assert!(h.phone_conn_id.is_none());
    assert!(h.oracle_acked_ids.is_empty());
    assert_eq!(h.phone_machine.outbox().len(), 1);

    // Reconnect and let the phone retry; host idempotently records and acks.
    assert!(h.reconnect_phone(true));
    while h.deliver_next_up() {}
    // Dot was already applied to `persisted_applied_dots` on first attempt, so
    // simulate idempotent host handler (does not double-execute) + commit!
    while let Some(pending) = h.pending_host_ups.pop_front() {
        h.commit_dot_now(pending.dot, true, true);
    }
    h.quiesce_and_assert_convergence();
}

#[test]
fn revoke_and_repair_same_replica_never_reexecutes_committed_dots() {
    let mut h = SyncSeamHarness::new();
    while h.deliver_next_down() {}

    h.phone_hide_project(0);
    assert!(h.deliver_next_up());
    assert!(h.commit_pending_up(false, true, true));
    // Drop the Ack so the phone still has the edit in its outbox when revoked!
    h.down_wire.clear();
    assert_eq!(h.phone_machine.outbox().len(), 1);

    // Revoke + re-pair the exact same replica.
    h.revoke_and_repair();
    // Welcome.executed carried the already-executed dot, so the phone pruned it
    // and never re-executes it on the host.
    assert!(h.phone_machine.outbox().is_empty());
    h.quiesce_and_assert_convergence();
}

#[test]
fn replay_buffer_overflow_triggers_snapshot_and_converges_workspace() {
    let mut h = SyncSeamHarness::new();
    while h.deliver_next_down() {}

    // Disconnect phone and broadcast more updates than SMALL_REPLAY_CAP (4).
    h.disconnect_phone();
    for step in 0..(SMALL_REPLAY_CAP + 4) {
        h.host_upsert_run(step % 3, step);
    }

    // Reconnect: feed cannot replay all missed frames, so ServerCore emits
    // NeedSnapshot and MirrorReactor answers with a full snapshot.
    assert!(h.reconnect_phone(true));
    let has_snapshot = h
        .down_wire
        .iter()
        .any(|(_, down)| matches!(down, Down::Snapshot { .. }));
    assert!(
        has_snapshot,
        "overflowing replay buffer must trigger Snapshot"
    );
    h.quiesce_and_assert_convergence();
}

#[test]
fn dropped_broadcast_converges_via_mirror_reactor_heartbeat_and_merkle_sync() {
    let mut h = SyncSeamHarness::new();
    while h.deliver_next_down() {}

    // Broadcast a run update, then drop the wire frame so the phone misses it.
    h.host_upsert_run(0, 99);
    assert!(h.drop_next_down());
    assert_ne!(
        h.phone_ws.root_digest().runs,
        h.mirror
            .class_b_merkle_for(&h.host_synced, h.device_id.as_deref().unwrap())
            .runs
            .root()
    );

    // Heartbeat detects the drift and drives MerkleProbe -> MerkleFetch -> MerklePut.
    h.quiesce_and_assert_convergence();
}

#[test]
fn sync_class_a_converges_both_directions_even_when_host_is_ahead() {
    let mut h = SyncSeamHarness::new();
    while h.deliver_next_down() {}

    // Mutate host Class A directly without broadcasting (simulating dropped delta).
    let host_replica = h.host_hlc.replica();
    let host_delta = h.host_synced.crdt.hide_project("proj-2", host_replica);
    let now = h.tick_hlc();
    let _ = h.host_synced.apply_update(
        &mut h.host_flows,
        &mut h.host_hlc,
        now,
        &HostUpdate::ClassADelta(Box::new(host_delta)),
    );
    h.persisted_host_synced = h.host_synced.clone();
    assert!(
        !h.phone_ws
            .synced
            .crdt
            .hidden_projects
            .contains(&"proj-2".to_owned())
    );

    // Heartbeat triggers PhoneUp::SyncClassA; MirrorReactor replies with host's
    // ClassADelta even though the phone had nothing new to contribute.
    h.quiesce_and_assert_convergence();
    assert!(
        h.phone_ws
            .synced
            .crdt
            .hidden_projects
            .contains(&"proj-2".to_owned())
    );
}

#[test]
fn reconnect_while_dot_in_flight_deduplicates_and_converges_after_resume() {
    let mut h = SyncSeamHarness::new();
    // Pinned edge case found by the Hegel model:
    // [PhoneHideProject(0), DeliverUp, DeliverDown, Disconnect]
    // The phone sends edit #1, host receives it into `in_flight`, phone gets
    // the initial snapshot (recording `FeedCursor`), then disconnects before
    // #1 commits. On resume, `ServerCore` replays empty feed and deduplicates
    // the retried `Up { id: 1 }` against `in_flight`, then flushes `Down::Ack`
    // once #1 commits.
    h.phone_hide_project(0);
    assert!(h.deliver_next_up());
    assert!(h.deliver_next_down());
    h.disconnect_phone();
    h.quiesce_and_assert_convergence();
}
