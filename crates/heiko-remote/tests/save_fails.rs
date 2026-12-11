//! A phone's requests while the computer cannot save its paired phones,
//! against a model of what must come through: each request the phone
//! is told was taken is taken once, and once the disk has room again,
//! every request is. And phones pairing and resuming meanwhile: a
//! hello not saved changes nothing, and what is saved is what is in
//! memory.
//!
//! The computer runs the real server on a data directory the test
//! makes unwritable and writable again. One phone runs the real client
//! the way the phone app does: an [`Outbox`] it sends again, in order,
//! whenever it connects.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    collections::{BTreeMap, BTreeSet},
    os::unix::fs::PermissionsExt as _,
    path::Path,
    sync::Arc,
    time::Duration,
};

use hegel::{TestCase, generators as gs};
use heiko_remote::{
    Address,
    Dot,
    Down,
    FeedCursor,
    Payload,
    ReplicaId,
    Server,
    ServerConfig,
    ServerEvent,
    ServerHandle,
    SystemClock,
    client,
    devices,
    outbox::Outbox,
};
use tokio::{sync::mpsc::UnboundedReceiver, time::timeout};

fn p<T: serde::Serialize + ?Sized>(v: &T) -> Payload {
    Payload::encode_wire(v).unwrap()
}

/// How long an answer may take before the test says none came.
const QUIET: Duration = Duration::from_millis(100);
/// How long an answer that must come may take.
const WAIT: Duration = Duration::from_secs(1);

/// What happens to the computer's disk and the phone, in turn.
#[derive(Debug, Clone, Copy)]
enum Step {
    /// Saving fails from now on.
    Full,
    /// Saving works again.
    Free,
    /// The phone makes a new request.
    Ask,
    /// The phone connects again, and sends what is not taken.
    Reconnect,
}

hegel::pretty_print_as_debug!(Step);

fn writable(dir: &Path, yes: bool) {
    let mode = if yes { 0o700 } else { 0o500 };
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode))
        .unwrap();
}

struct World {
    handle: ServerHandle,
    events: UnboundedReceiver<ServerEvent>,
    credentials: client::Credentials,
    phone: Option<client::Connection>,
    last_seq: Option<FeedCursor>,
    outbox: Outbox,
    /// How often the computer said it took each request, by number.
    taken: BTreeMap<u64, usize>,
    /// Dots already applied idempotently by the host app (simulating CRDT /
    /// idempotent state so a retry after `phones.cbor` save failure does not
    /// double-apply).
    applied: BTreeSet<Dot>,
    made: u64,
}

impl World {
    /// Handles one event from the server.
    fn on_event(&mut self, event: ServerEvent) {
        match event {
            ServerEvent::NeedSnapshot { conn, .. } => {
                self.handle.snapshot(conn, vec![p("everything")]);
            }
            ServerEvent::Up { dot, body, .. } => {
                let id: u64 = body.decode().expect("a request's number");
                if let Some(dot) = dot {
                    if self.applied.insert(dot) {
                        *self.taken.entry(id).or_default() += 1;
                    }
                    self.handle.ack_up(dot);
                } else {
                    *self.taken.entry(id).or_default() += 1;
                }
            }
            ServerEvent::DevicesChanged(_) | ServerEvent::Left { .. } => {}
        }
    }

    /// Takes what the computer says to the app: a phone that needs
    /// everything gets it, a request it took is counted.
    fn on_events(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            self.on_event(event);
        }
    }

    /// Reads what the computer answers, for as long as `wait` or until
    /// the outbox is empty, as the phone app would.
    async fn settle(&mut self, wait: Duration) {
        while self.phone.is_some() {
            if self.outbox.is_empty() && wait == WAIT {
                break;
            }
            let phone = self.phone.as_mut().expect("checked");
            let next = timeout(wait, async {
                tokio::select! {
                    biased;
                    Some(event) = self.events.recv() => Err(event),
                    down = phone.recv() => Ok(down),
                }
            })
            .await;
            match next {
                Err(_) => break,
                Ok(Err(event)) => self.on_event(event),
                Ok(Ok(Ok(Some(Down::Ack { up })))) => self.outbox.taken(up),
                Ok(Ok(Ok(Some(down)))) => {
                    if let Some(seq) = down.seq() {
                        self.last_seq = Some(phone.cursor(seq));
                    }
                }
                Ok(Ok(Ok(None) | Err(_))) => self.phone = None,
            }
        }
        // Drain any remaining server events.
        self.on_events();
    }

    async fn reconnect(&mut self) {
        self.phone = None;
        let Ok(phone) = client::resume(
            &self.credentials,
            self.outbox.replica(),
            self.last_seq,
        )
        .await
        else {
            return;
        };
        self.outbox.acknowledge(phone.executed());
        for up in self.outbox.pending() {
            phone.sender().send(up).unwrap();
        }
        self.phone = Some(phone);
    }
}

async fn run(steps: Vec<Step>) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, mut events) = Server::start(ServerConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        dir: dir.path().to_owned(),
        host: "desk".into(),
        clock: Arc::new(SystemClock),
    })
    .await
    .unwrap();
    let address = Address {
        host: "127.0.0.1".into(),
        port: handle.local_addr().port(),
    };
    let outbox = Outbox::new(0);
    let code = handle.pairing_code(address.clone());
    let (phone, credentials) = client::pair(
        &address,
        code.fingerprint,
        &code.secret,
        "Pixel",
        outbox.replica(),
    )
    .await
    .unwrap();
    // Taken here rather than by `World`, which has no phone yet.
    loop {
        let event = timeout(WAIT, events.recv()).await.unwrap().unwrap();
        if let ServerEvent::NeedSnapshot { conn, .. } = event {
            handle.snapshot(conn, vec![p("everything")]);
            break;
        }
    }
    let mut world = World {
        handle,
        events,
        credentials,
        phone: Some(phone),
        last_seq: None,
        outbox,
        taken: BTreeMap::new(),
        applied: BTreeSet::new(),
        made: 0,
    };
    let mut full = false;
    for step in steps {
        match step {
            Step::Full => full = true,
            Step::Free => full = false,
            Step::Ask => {
                world.made += 1;
                let up = world.outbox.push(p(&world.made));
                if let Some(phone) = &world.phone {
                    phone.sender().send(up).unwrap();
                }
            }
            Step::Reconnect => world.reconnect().await,
        }
        writable(dir.path(), !full);
        world.settle(if full { QUIET } else { WAIT }).await;
        let told: Vec<u64> = (1..=world.made)
            .filter(|id| !world.outbox.pending().any(|up| up.id() == Some(*id)))
            .collect();
        for id in told {
            assert_eq!(
                world.taken.get(&id),
                Some(&1),
                "request {id} answered as taken: {:?}",
                world.taken
            );
        }
    }
    // With room again, the phone connects until all it asked is taken.
    writable(dir.path(), true);
    for _ in 0..3 {
        if world.outbox.is_empty() {
            break;
        }
        world.reconnect().await;
        world.settle(WAIT).await;
    }
    assert!(world.outbox.is_empty(), "never taken: {:?}", world.outbox);
    let once: BTreeMap<u64, usize> =
        (1..=world.made).map(|id| (id, 1)).collect();
    assert_eq!(world.taken, once);
}

/// Each request the phone is told was taken was taken once, whenever
/// saving fails, and all of them are once it works again.
#[hegel::test(test_cases = 40)]
fn a_request_is_taken_once_even_if_saving_fails(tc: TestCase) {
    let steps = tc.draw(
        gs::vecs(gs::sampled_from(vec![
            Step::Full,
            Step::Free,
            Step::Ask,
            Step::Ask,
            Step::Reconnect,
        ]))
        .max_size(8),
    );
    tokio::runtime::Runtime::new().unwrap().block_on(run(steps));
}

/// A request the computer could not save is not answered as taken when
/// the phone sends it again: the property found it, the request taken
/// in memory, its saving failed, and its resending answered and never
/// taken.
#[test]
fn a_request_not_saved_is_taken_when_sent_again() {
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(run(vec![Step::Full, Step::Ask]));
}

/// A request after one the computer could not save, on the same
/// connection, does not answer for it: an answer to the later request
/// would tell the phone the earlier one was taken too.
#[test]
fn a_request_after_one_not_saved_does_not_answer_for_it() {
    tokio::runtime::Runtime::new().unwrap().block_on(run(vec![
        Step::Full,
        Step::Ask,
        Step::Free,
        Step::Ask,
    ]));
}

/// What happens to the computer's disk and its phones, in turn, while
/// phones pair and resume.
#[derive(Debug, Clone, Copy)]
enum Meet {
    /// Saving fails from now on.
    Full,
    /// Saving works again.
    Free,
    /// The computer shows a new pairing code.
    Code,
    /// A new phone pairs with the code shown last.
    Pair,
    /// A paired phone, by its place among them, connects again.
    Resume(usize),
}

hegel::pretty_print_as_debug!(Meet);

/// The phones as `phones.cbor` holds them.
fn on_disk(dir: &Path) -> Vec<heiko_remote::Device> {
    devices::read_devices(dir).unwrap()
}

async fn meet(steps: Vec<Meet>) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, _events) = Server::start(ServerConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        dir: dir.path().to_owned(),
        host: "desk".into(),
        clock: Arc::new(SystemClock),
    })
    .await
    .unwrap();
    let address = Address {
        host: "127.0.0.1".into(),
        port: handle.local_addr().port(),
    };
    let mut code = handle.pairing_code(address.clone());
    // The model: whether the code shown last still pairs, and the
    // phones paired, by their device ids.
    let mut open = true;
    let mut phones: Vec<(client::Credentials, ReplicaId)> = Vec::new();
    let mut full = false;
    for step in steps {
        let before = handle.paired();
        let welcomed = match step {
            Meet::Full => {
                full = true;
                None
            }
            Meet::Free => {
                full = false;
                None
            }
            Meet::Code => {
                code = handle.pairing_code(address.clone());
                open = true;
                None
            }
            Meet::Pair => {
                writable(dir.path(), !full);
                let replica = ReplicaId::random();
                let paired = client::pair(
                    &address,
                    code.fingerprint,
                    &code.secret,
                    "Pixel",
                    replica,
                )
                .await;
                assert_eq!(
                    paired.is_ok(),
                    open && !full,
                    "pairing with a code {} on a disk {}: {:?}",
                    if open { "open" } else { "used" },
                    if full { "full" } else { "free" },
                    paired.as_ref().err(),
                );
                if let Ok((_, credentials)) = paired {
                    open = false;
                    phones.push((credentials, replica));
                }
                Some(!full)
            }
            Meet::Resume(at) => {
                let Some((credentials, replica)) =
                    phones.get(at % phones.len().max(1))
                else {
                    continue;
                };
                writable(dir.path(), !full);
                let resumed = client::resume(credentials, *replica, None).await;
                assert_eq!(resumed.is_ok(), !full, "{:?}", resumed.err());
                Some(!full)
            }
        };
        writable(dir.path(), true);
        let now = handle.paired();
        let ids: Vec<&str> =
            now.iter().map(|device| device.id.as_str()).collect();
        let model: Vec<&str> = phones
            .iter()
            .map(|(phone, _)| phone.device.as_str())
            .collect();
        assert_eq!(ids, model, "the phones in memory after {step:?}");
        match welcomed {
            Some(false) => {
                assert_eq!(now, before, "a hello not saved after {step:?}");
            }
            Some(true) => {
                assert_eq!(on_disk(dir.path()), now, "saved after {step:?}");
            }
            None => {}
        }
    }
}

/// A phone that pairs or resumes while the computer cannot save leaves
/// the computer's phones as they were: the pairing code still pairs,
/// and no phone is there that is not saved. Once a save works, what is
/// in memory is what is on disk.
#[hegel::test(test_cases = 40)]
fn a_hello_not_saved_changes_nothing(tc: TestCase) {
    let steps = tc.draw(
        gs::vecs(gs::sampled_from(vec![
            Meet::Full,
            Meet::Free,
            Meet::Code,
            Meet::Pair,
            Meet::Pair,
            Meet::Resume(0),
            Meet::Resume(1),
        ]))
        .max_size(8),
    );
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(meet(steps));
}

/// A phone that pairs while the computer cannot save is not among its
/// phones: the property found it, the device added in memory, its
/// saving failed, and the phone only sent away.
#[test]
fn a_phone_paired_but_not_saved_is_not_there() {
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(meet(vec![Meet::Full, Meet::Pair]));
}

/// The pairing code a phone could not pair with, because the computer
/// could not save it, pairs once saving works again: its secret is not
/// used up.
#[test]
fn a_code_not_saved_still_pairs() {
    tokio::runtime::Runtime::new().unwrap().block_on(meet(vec![
        Meet::Full,
        Meet::Pair,
        Meet::Free,
        Meet::Pair,
    ]));
}
