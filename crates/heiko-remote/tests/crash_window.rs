//! Deterministic fault injection and property-based crash-window model for
//! phone-to-host delivery, durable persistence, `phones.cbor` `executed`
//! commit, and `Down::Ack` (issue #62).
//!
//! Injects forced host restarts around every stage of the lifecycle:
//! 1. Before durable host state persistence
//! 2. After durable host state persistence, before `phones.cbor` `executed` commit
//! 3. After `phones.cbor` `executed` commit, before `Down::Ack` reaches the phone
//! 4. After `Down::Ack` reaches the phone (phone discards its outbox entry)
//! 5. Out-of-order completion on a pipelined connection

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use hegel::{TestCase, generators as gs};
use heiko_crdt::canonical;
use heiko_remote::{
    Address,
    Dot,
    Down,
    FeedCursor,
    Payload,
    Server,
    ServerConfig,
    ServerEvent,
    ServerHandle,
    SystemClock,
    client,
    outbox::Outbox,
};
use serde::{Deserialize, Serialize};
use tokio::{sync::mpsc::UnboundedReceiver, time::timeout};

const WAIT: Duration = Duration::from_secs(2);
const QUIET: Duration = Duration::from_millis(30);
const STATE_FILE: &str = "host_state.cbor";

fn p<T: serde::Serialize + ?Sized>(v: &T) -> Payload {
    Payload::encode_wire(v).unwrap()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Edit {
    id: u64,
    value: String,
}

/// Simulated durable host application state persisted atomically beside
/// `phones.cbor`, tracking both the committed edits and side-effect execution
/// counts per edit id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct DurableHostState {
    edits: BTreeMap<u64, String>,
    applied_dots: BTreeSet<Dot>,
    side_effects: BTreeMap<u64, usize>,
}

impl DurableHostState {
    fn load(dir: &Path) -> Self {
        let path = dir.join(STATE_FILE);
        match std::fs::read(&path) {
            Ok(bytes) => canonical::decode(&bytes).expect("valid host state"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Self::default()
            }
            Err(error) => panic!("failed to read {}: {error}", path.display()),
        }
    }

    fn save(&self, dir: &Path) {
        let path = dir.join(STATE_FILE);
        let bytes = canonical::encode(self).expect("encode host state");
        heiko_ai::files::write_private(&path, &bytes)
            .expect("atomic write host state");
    }

    /// Idempotently applies `edit` for `dot` and persists to disk.
    fn apply_and_persist(&mut self, dir: &Path, dot: Dot, edit: &Edit) {
        if self.applied_dots.insert(dot) {
            self.edits.insert(edit.id, edit.value.clone());
            *self.side_effects.entry(edit.id).or_default() += 1;
        }
        self.save(dir);
    }
}

struct PendingUp {
    dot: Dot,
    edit: Edit,
}

struct Harness {
    dir: tempfile::TempDir,
    handle: ServerHandle,
    events: UnboundedReceiver<ServerEvent>,
    address: Address,
    credentials: client::Credentials,
    phone: Option<client::Connection>,
    last_cursor: Option<FeedCursor>,
    outbox: Outbox,
    /// In-memory view of durable host state (reloaded from disk on every restart).
    host_state: DurableHostState,
    /// Dispatched `ServerEvent::Up`s awaiting host persistence / ack.
    pending_ups: VecDeque<PendingUp>,
    /// Edit ids whose `Down::Ack` or `Welcome.executed` has been observed by
    /// the phone (discarded from the phone's outbox).
    acked_by_phone: BTreeSet<u64>,
    made: u64,
}

impl Harness {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (handle, mut events) = start_server(dir.path()).await;
        let address = Address {
            host: "127.0.0.1".into(),
            port: handle.local_addr().port(),
        };
        let outbox = Outbox::new(0);
        let code = handle.pairing_code(address.clone());
        let (mut phone, credentials) = client::pair(
            &address,
            code.fingerprint,
            &code.secret,
            "Pixel",
            outbox.replica(),
        )
        .await
        .unwrap();
        loop {
            let event = timeout(WAIT, events.recv()).await.unwrap().unwrap();
            if let ServerEvent::NeedSnapshot { conn, .. } = event {
                handle.snapshot(conn, vec![p("snapshot")]);
                break;
            }
        }
        let Down::Snapshot { seq, .. } =
            timeout(WAIT, phone.recv()).await.unwrap().unwrap().unwrap()
        else {
            panic!("expected opening snapshot");
        };
        let last_cursor = Some(phone.cursor(seq));
        Self {
            dir,
            handle,
            events,
            address,
            credentials,
            phone: Some(phone),
            last_cursor,
            outbox,
            host_state: DurableHostState::default(),
            pending_ups: VecDeque::new(),
            acked_by_phone: BTreeSet::new(),
            made: 0,
        }
    }

    fn dir_path(&self) -> PathBuf {
        self.dir.path().to_path_buf()
    }

    /// Phone enqueues a new edit in its durable outbox and sends it if connected.
    fn phone_send_edit(&mut self) -> u64 {
        self.made += 1;
        let id = self.made;
        let edit = Edit {
            id,
            value: format!("edit-{id}"),
        };
        let up = self.outbox.push(p(&edit));
        if let Some(phone) = &self.phone {
            let _ = phone.sender().send(up);
        }
        id
    }

    /// Drains currently queued server events without blocking, capturing any
    /// `ServerEvent::Up` into `pending_ups` without persisting or acking yet.
    fn drain_server_events(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            self.record_server_event(event);
        }
    }

    fn record_server_event(&mut self, event: ServerEvent) {
        match event {
            ServerEvent::NeedSnapshot { conn, .. } => {
                self.handle.snapshot(conn, vec![p("snapshot")]);
            }
            ServerEvent::Up { dot, body, .. } => {
                let edit: Edit = body.decode().expect("edit payload");
                let dot = dot.expect("durable outbox request carries dot");
                self.pending_ups.push_back(PendingUp { dot, edit });
            }
            ServerEvent::DevicesChanged(_) | ServerEvent::Left { .. } => {}
        }
    }

    /// Waits for at least one `ServerEvent::Up` to arrive from the server.
    async fn wait_for_up(&mut self) -> bool {
        if !self.pending_ups.is_empty() {
            return true;
        }
        let deadline = tokio::time::Instant::now() + WAIT;
        while tokio::time::Instant::now() < deadline {
            let rem =
                deadline.saturating_duration_since(tokio::time::Instant::now());
            match timeout(rem, self.events.recv()).await {
                Ok(Some(event)) => {
                    self.record_server_event(event);
                    if !self.pending_ups.is_empty() {
                        return true;
                    }
                }
                _ => break,
            }
        }
        !self.pending_ups.is_empty()
    }

    /// Reads any `Down` frames available on the phone connection within `wait`.
    async fn drain_phone_downs(&mut self, wait: Duration) {
        while let Some(phone) = self.phone.as_mut() {
            match timeout(wait, phone.recv()).await {
                Err(_) => break,
                Ok(Ok(Some(Down::Ack { up }))) => {
                    for item in self.outbox.pending() {
                        if let Some(id) = item.id()
                            && id <= up
                        {
                            self.acked_by_phone.insert(id);
                        }
                    }
                    self.outbox.taken(up);
                }
                Ok(Ok(Some(down))) => {
                    if let Some(seq) = down.seq() {
                        self.last_cursor = Some(phone.cursor(seq));
                    }
                }
                Ok(Ok(None) | Err(_)) => {
                    self.phone = None;
                    break;
                }
            }
        }
    }

    /// Waits until the phone observes `Down::Ack { up }` (at least `target_up`).
    async fn wait_for_phone_ack(&mut self, target_up: u64) -> bool {
        let deadline = tokio::time::Instant::now() + WAIT;
        while !self.acked_by_phone.contains(&target_up) {
            let Some(phone) = self.phone.as_mut() else {
                return false;
            };
            let rem =
                deadline.saturating_duration_since(tokio::time::Instant::now());
            if rem.is_zero() {
                return false;
            }
            match timeout(rem, phone.recv()).await {
                Ok(Ok(Some(Down::Ack { up }))) => {
                    for item in self.outbox.pending() {
                        if let Some(id) = item.id()
                            && id <= up
                        {
                            self.acked_by_phone.insert(id);
                        }
                    }
                    self.outbox.taken(up);
                }
                Ok(Ok(Some(down))) => {
                    if let Some(seq) = down.seq() {
                        self.last_cursor = Some(phone.cursor(seq));
                    }
                }
                Ok(Ok(None) | Err(_)) | Err(_) => {
                    self.phone = None;
                    return false;
                }
            }
        }
        true
    }

    /// Forces a host crash and restart: drops in-memory state (`pending_ups`,
    /// `host_state`), stops the server, restarts a fresh `Server` on the same
    /// directory, and reloads `DurableHostState` from disk.
    async fn force_restart(&mut self) {
        self.phone = None;
        self.pending_ups.clear();
        self.handle.stop();
        while timeout(WAIT, self.events.recv())
            .await
            .ok()
            .flatten()
            .is_some()
        {}
        let (handle, events) = start_server(self.dir.path()).await;
        self.address.port = handle.local_addr().port();
        self.credentials.address = self.address.clone();
        self.handle = handle;
        self.events = events;
        self.host_state = DurableHostState::load(self.dir.path());
    }

    /// Reconnects the phone via `client::resume`, prunes outbox entries confirmed
    /// in `Welcome.executed`, and replays all remaining pending outbox entries.
    async fn reconnect_phone(&mut self) {
        self.phone = None;
        let phone = client::resume(
            &self.credentials,
            self.outbox.replica(),
            self.last_cursor,
        )
        .await
        .expect("phone resumes cleanly");
        let executed = phone.executed().clone();
        for item in self.outbox.pending() {
            if let Some(id) = item.id()
                && executed.contains(Dot::new(self.outbox.replica(), id))
            {
                self.acked_by_phone.insert(id);
            }
        }
        self.outbox.acknowledge(&executed);
        for up in self.outbox.pending() {
            phone.sender().send(up).unwrap();
        }
        self.phone = Some(phone);
        // Handle `NeedSnapshot` on the restarted server so the connection is ready.
        let deadline = tokio::time::Instant::now() + WAIT;
        while tokio::time::Instant::now() < deadline {
            self.drain_server_events();
            let Some(phone) = self.phone.as_mut() else {
                break;
            };
            match timeout(Duration::from_millis(40), phone.recv()).await {
                Ok(Ok(Some(Down::Snapshot { seq, .. }))) => {
                    self.last_cursor = Some(phone.cursor(seq));
                    break;
                }
                Ok(Ok(Some(Down::Ack { up }))) => {
                    for item in self.outbox.pending() {
                        if let Some(id) = item.id()
                            && id <= up
                        {
                            self.acked_by_phone.insert(id);
                        }
                    }
                    self.outbox.taken(up);
                }
                Ok(Ok(Some(down))) => {
                    if let Some(seq) = down.seq() {
                        self.last_cursor = Some(phone.cursor(seq));
                    }
                }
                _ => break,
            }
        }
    }

    /// Verifies the three core invariants of issue #62 against on-disk durable
    /// state:
    /// 1. Every acknowledged edit is recoverable from durable state on disk.
    /// 2. Every uncommitted edit is still eligible for replay in the phone outbox.
    /// 3. Replay never duplicates completed side effects.
    fn assert_invariants(&self) {
        let on_disk = DurableHostState::load(self.dir.path());
        for &id in &self.acked_by_phone {
            assert_eq!(
                on_disk.edits.get(&id).map(String::as_str),
                Some(format!("edit-{id}").as_str()),
                "acknowledged edit {id} MUST be recoverable from durable state on disk"
            );
        }
        let pending_ids: BTreeSet<u64> =
            self.outbox.pending().filter_map(|up| up.id()).collect();
        for id in 1..=self.made {
            if !on_disk.edits.contains_key(&id) {
                assert!(
                    pending_ids.contains(&id),
                    "uncommitted edit {id} MUST remain eligible for replay in phone outbox"
                );
            }
            let count = on_disk.side_effects.get(&id).copied().unwrap_or(0);
            assert!(
                count <= 1,
                "edit {id} side effect duplicated ({count} times)"
            );
        }
    }
}

async fn start_server(
    dir: &Path,
) -> (ServerHandle, UnboundedReceiver<ServerEvent>) {
    Server::start(ServerConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        dir: dir.to_owned(),
        host: "desk".into(),
        clock: Arc::new(SystemClock),
    })
    .await
    .unwrap()
}

/// Fault injection 1: crash after `ServerEvent::Up` dispatch, BEFORE durable
/// host state persistence and BEFORE `ack_up`.
#[tokio::test(flavor = "multi_thread")]
async fn crash_before_persist_leaves_edit_unacked_and_replayable() {
    let mut h = Harness::start().await;
    let id = h.phone_send_edit();
    assert!(h.wait_for_up().await, "server dispatched Up");

    // No Ack must arrive before the host confirms durability.
    h.drain_phone_downs(QUIET).await;
    assert!(!h.acked_by_phone.contains(&id));
    assert_eq!(h.outbox.len(), 1);

    // Forced crash BEFORE persist!
    h.force_restart().await;
    h.assert_invariants();
    assert!(!h.host_state.edits.contains_key(&id));

    // Reconnect: edit is still eligible for replay and applies cleanly once.
    h.reconnect_phone().await;
    assert!(
        h.wait_for_up().await,
        "replayed Up dispatched after restart"
    );
    let up = h.pending_ups.pop_front().unwrap();
    let dir = h.dir_path();
    h.host_state.apply_and_persist(&dir, up.dot, &up.edit);
    h.handle.ack_up(up.dot);
    assert!(h.wait_for_phone_ack(id).await);
    assert!(h.outbox.is_empty());

    // Final forced restart verifies durability and zero duplicates.
    h.force_restart().await;
    h.assert_invariants();
    assert_eq!(
        h.host_state.edits.get(&id).map(String::as_str),
        Some("edit-1")
    );
    assert_eq!(h.host_state.side_effects.get(&id), Some(&1));
}

/// Fault injection 2: crash AFTER durable host state persistence, BEFORE
/// `phones.cbor` `executed` commit and BEFORE `Down::Ack`.
#[tokio::test(flavor = "multi_thread")]
async fn crash_after_persist_before_executed_recovers_without_duplicate() {
    let mut h = Harness::start().await;
    let id = h.phone_send_edit();
    assert!(h.wait_for_up().await);

    // Host persists durable state, then crashes BEFORE calling `ack_up`.
    let up = h.pending_ups.pop_front().unwrap();
    let dir = h.dir_path();
    h.host_state.apply_and_persist(&dir, up.dot, &up.edit);

    h.drain_phone_downs(QUIET).await;
    assert!(!h.acked_by_phone.contains(&id));

    h.force_restart().await;
    h.assert_invariants();
    assert_eq!(
        h.host_state.edits.get(&id).map(String::as_str),
        Some("edit-1")
    );
    assert_eq!(h.host_state.side_effects.get(&id), Some(&1));

    // Phone replays because it never got Ack; idempotent durable state does
    // not duplicate the completed side effect, then confirms `ack_up`.
    h.reconnect_phone().await;
    assert!(h.wait_for_up().await);
    let replayed = h.pending_ups.pop_front().unwrap();
    let dir = h.dir_path();
    h.host_state
        .apply_and_persist(&dir, replayed.dot, &replayed.edit);
    h.handle.ack_up(replayed.dot);
    assert!(h.wait_for_phone_ack(id).await);
    assert!(h.outbox.is_empty());
    h.assert_invariants();
    assert_eq!(h.host_state.side_effects.get(&id), Some(&1));
}

/// Fault injection 3: crash AFTER durable host state persistence AND
/// `phones.cbor` `executed` commit, BEFORE `Down::Ack` reaches the phone.
#[tokio::test(flavor = "multi_thread")]
async fn crash_after_executed_before_ack_deduplicates_replay_and_recovers() {
    let mut h = Harness::start().await;
    let id = h.phone_send_edit();
    assert!(h.wait_for_up().await);

    let up = h.pending_ups.pop_front().unwrap();
    let dir = h.dir_path();
    h.host_state.apply_and_persist(&dir, up.dot, &up.edit);

    // Drop the phone's socket BEFORE `ack_up` so the phone never reads `Down::Ack`,
    // then confirm `ack_up` so `phones.cbor` commits `executed` before crash.
    h.phone = None;
    h.handle.ack_up(up.dot);
    // Forced restart drains `Command::CommitUp` ahead of `Command::Stop`.
    h.force_restart().await;
    h.assert_invariants();
    assert!(!h.outbox.is_empty(), "phone never received Down::Ack");

    // Reconnect: even if the phone forcefully resends the raw `Up` frame
    // without pruning via `Welcome.executed`, the host deduplicates it via
    // `phones.cbor` and NEVER dispatches a second `ServerEvent::Up`.
    let mut raw_phone =
        client::resume(&h.credentials, h.outbox.replica(), h.last_cursor)
            .await
            .unwrap();
    assert!(
        raw_phone.executed().contains(up.dot),
        "Welcome.executed must include committed dot"
    );
    let raw_up = h.outbox.pending().next().unwrap();
    raw_phone.sender().send(raw_up).unwrap();
    // Answer snapshot if requested, then expect `Down::Ack { up: 1 }` with ZERO
    // duplicate `ServerEvent::Up`.
    let deadline = tokio::time::Instant::now() + WAIT;
    let mut got_ack = false;
    while tokio::time::Instant::now() < deadline {
        h.drain_server_events();
        assert!(
            h.pending_ups.is_empty(),
            "committed dot must NOT be re-dispatched as ServerEvent::Up"
        );
        if let Ok(Ok(Some(Down::Ack { up: 1 }))) =
            timeout(Duration::from_millis(50), raw_phone.recv()).await
        {
            got_ack = true;
            break;
        }
    }
    assert!(got_ack, "host must answer duplicate Up with Down::Ack");
    h.assert_invariants();
    assert_eq!(h.host_state.side_effects.get(&id), Some(&1));
}

/// Fault injection 4: crash immediately AFTER `Down::Ack` reaches the phone
/// and the phone discards its outbox entry.
#[tokio::test(flavor = "multi_thread")]
async fn crash_after_ack_is_recoverable_from_durable_state() {
    let mut h = Harness::start().await;
    let id = h.phone_send_edit();
    assert!(h.wait_for_up().await);

    let up = h.pending_ups.pop_front().unwrap();
    let dir = h.dir_path();
    h.host_state.apply_and_persist(&dir, up.dot, &up.edit);
    h.handle.ack_up(up.dot);
    assert!(h.wait_for_phone_ack(id).await);
    assert!(
        h.outbox.is_empty(),
        "phone discarded acknowledged outbox entry"
    );

    // Forced restart immediately after Ack!
    h.force_restart().await;
    h.assert_invariants();
    assert_eq!(
        h.host_state.edits.get(&id).map(String::as_str),
        Some("edit-1")
    );
    assert_eq!(h.host_state.side_effects.get(&id), Some(&1));
}

/// Out-of-order completion on the same connection: `id = 2` commits while
/// `id = 1` is still uncommitted and then fails/crashes. `Down::Ack { up: 2 }`
/// must NEVER be sent ahead of `id = 1` (since `Outbox::taken(2)` is
/// cumulative and would drop uncommitted `id = 1`).
#[tokio::test(flavor = "multi_thread")]
async fn out_of_order_commit_never_cumulatively_acks_uncommitted_earlier_edit()
{
    let mut h = Harness::start().await;
    let id1 = h.phone_send_edit();
    let id2 = h.phone_send_edit();
    while h.pending_ups.len() < 2 {
        assert!(h.wait_for_up().await);
        h.drain_server_events();
    }
    let up1 = h.pending_ups.pop_front().unwrap();
    let up2 = h.pending_ups.pop_front().unwrap();
    assert_eq!(up1.edit.id, id1);
    assert_eq!(up2.edit.id, id2);

    // Commit edit 2 FIRST while edit 1 is still uncommitted.
    let dir = h.dir_path();
    h.host_state.apply_and_persist(&dir, up2.dot, &up2.edit);
    h.handle.ack_up(up2.dot);

    // Phone MUST NOT receive `Down::Ack { up: 2 }` while edit 1 is pending!
    h.drain_phone_downs(QUIET).await;
    assert!(
        !h.acked_by_phone.contains(&id1) && !h.acked_by_phone.contains(&id2),
        "cumulative Ack for edit 2 must wait for edit 1"
    );

    // Now edit 1 fails persistence -> reject_up closes the connection.
    h.handle.reject_up(up1.dot);
    h.drain_phone_downs(WAIT).await;
    assert!(h.phone.is_none(), "connection must close on reject_up");
    h.assert_invariants();

    // Restart and reconnect: Welcome.executed prunes edit 2, keeps edit 1 for replay!
    h.force_restart().await;
    h.reconnect_phone().await;
    assert!(h.acked_by_phone.contains(&id2));
    assert!(!h.acked_by_phone.contains(&id1));
    assert!(h.wait_for_up().await);
    let replayed = h.pending_ups.pop_front().unwrap();
    assert_eq!(replayed.edit.id, id1);
    let dir = h.dir_path();
    h.host_state
        .apply_and_persist(&dir, replayed.dot, &replayed.edit);
    h.handle.ack_up(replayed.dot);
    assert!(h.wait_for_phone_ack(id1).await);
    assert!(h.outbox.is_empty());
    h.assert_invariants();
    assert_eq!(h.host_state.edits.len(), 2);
    assert_eq!(h.host_state.side_effects.get(&id1), Some(&1));
    assert_eq!(h.host_state.side_effects.get(&id2), Some(&1));
}

#[derive(Debug, Clone, Copy)]
enum CrashStep {
    Ask,
    PersistAndAck,
    RejectPersist,
    CrashBeforePersist,
    CrashAfterPersistBeforeExecuted,
    CrashAfterExecutedBeforeAck,
    CrashAfterAck,
    Reconnect,
}

hegel::pretty_print_as_debug!(CrashStep);

async fn run_crash_model(steps: Vec<CrashStep>) {
    let mut h = Harness::start().await;
    for step in steps {
        match step {
            CrashStep::Ask => {
                h.phone_send_edit();
                if h.phone.is_some() {
                    let _ = h.wait_for_up().await;
                }
                h.drain_server_events();
            }
            CrashStep::PersistAndAck => {
                h.drain_server_events();
                if let Some(up) = h.pending_ups.pop_front() {
                    let dir = h.dir_path();
                    h.host_state.apply_and_persist(&dir, up.dot, &up.edit);
                    h.handle.ack_up(up.dot);
                    h.drain_phone_downs(QUIET).await;
                }
            }
            CrashStep::RejectPersist => {
                h.drain_server_events();
                if let Some(up) = h.pending_ups.pop_front() {
                    h.handle.reject_up(up.dot);
                    h.drain_phone_downs(QUIET).await;
                }
            }
            CrashStep::CrashBeforePersist => {
                h.drain_server_events();
                h.force_restart().await;
            }
            CrashStep::CrashAfterPersistBeforeExecuted => {
                h.drain_server_events();
                if let Some(up) = h.pending_ups.pop_front() {
                    let dir = h.dir_path();
                    h.host_state.apply_and_persist(&dir, up.dot, &up.edit);
                }
                h.force_restart().await;
            }
            CrashStep::CrashAfterExecutedBeforeAck => {
                h.drain_server_events();
                if let Some(up) = h.pending_ups.pop_front() {
                    let dir = h.dir_path();
                    h.host_state.apply_and_persist(&dir, up.dot, &up.edit);
                    h.phone = None;
                    h.handle.ack_up(up.dot);
                }
                h.force_restart().await;
            }
            CrashStep::CrashAfterAck => {
                h.drain_server_events();
                if let Some(up) = h.pending_ups.pop_front() {
                    let dir = h.dir_path();
                    h.host_state.apply_and_persist(&dir, up.dot, &up.edit);
                    h.handle.ack_up(up.dot);
                    h.drain_phone_downs(QUIET).await;
                }
                h.force_restart().await;
            }
            CrashStep::Reconnect => {
                h.reconnect_phone().await;
                h.drain_server_events();
            }
        }
        h.assert_invariants();
    }

    // Heal: reconnect, apply + confirm every remaining outbox edit, and verify
    // every edit converges to durable presence with side_effect == 1.
    for _ in 0..4 {
        if h.outbox.is_empty() {
            break;
        }
        if h.phone.is_none() {
            h.reconnect_phone().await;
        }
        h.drain_server_events();
        if h.pending_ups.is_empty() && !h.outbox.is_empty() {
            let _ = h.wait_for_up().await;
            h.drain_server_events();
        }
        while let Some(up) = h.pending_ups.pop_front() {
            let dir = h.dir_path();
            h.host_state.apply_and_persist(&dir, up.dot, &up.edit);
            h.handle.ack_up(up.dot);
        }
        h.drain_phone_downs(QUIET).await;
    }
    assert!(
        h.outbox.is_empty(),
        "all edits must converge once healed; remaining: {:?}",
        h.outbox
    );
    h.force_restart().await;
    h.assert_invariants();
    for id in 1..=h.made {
        assert_eq!(
            h.host_state.edits.get(&id).map(String::as_str),
            Some(format!("edit-{id}").as_str()),
            "edit {id} missing after final restart"
        );
        assert_eq!(
            h.host_state.side_effects.get(&id),
            Some(&1),
            "edit {id} must execute exactly once"
        );
    }
}

/// Property-based crash-window model: across arbitrary interleavings of sends,
/// persists, rejects, reconnects, and forced crashes at every stage, every
/// acknowledged edit is recoverable on disk, every uncommitted edit remains
/// eligible for replay, and replay never duplicates completed side effects.
#[hegel::test(test_cases = 40)]
fn crash_window_model_preserves_durability_and_replay_invariants(tc: TestCase) {
    let steps = tc.draw(
        gs::vecs(gs::sampled_from(vec![
            CrashStep::Ask,
            CrashStep::Ask,
            CrashStep::PersistAndAck,
            CrashStep::RejectPersist,
            CrashStep::CrashBeforePersist,
            CrashStep::CrashAfterPersistBeforeExecuted,
            CrashStep::CrashAfterExecutedBeforeAck,
            CrashStep::CrashAfterAck,
            CrashStep::Reconnect,
        ]))
        .max_size(10),
    );
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(run_crash_model(steps));
}
