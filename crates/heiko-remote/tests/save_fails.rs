//! A phone's requests while the computer cannot save its paired phones,
//! against a model of what must come through: each request the phone
//! is told was taken is taken once, and once the disk has room again,
//! every request is.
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
    collections::BTreeMap,
    os::unix::fs::PermissionsExt as _,
    path::Path,
    sync::Arc,
    time::Duration,
};

use hegel::{TestCase, generators as gs};
use heiko_remote::{
    Address,
    Down,
    Server,
    ServerConfig,
    ServerEvent,
    ServerHandle,
    SystemClock,
    client,
    outbox::Outbox,
};
use serde_json::json;
use tokio::{sync::mpsc::UnboundedReceiver, time::timeout};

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
    last_seq: Option<u64>,
    outbox: Outbox,
    /// How often the computer said it took each request, by number.
    taken: BTreeMap<u64, usize>,
    made: u64,
}

impl World {
    /// Takes what the computer says to the app: a phone that needs
    /// everything gets it, a request it took is counted.
    fn on_events(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                ServerEvent::NeedSnapshot { conn, .. } => {
                    self.handle.snapshot(conn, vec![json!("everything")]);
                }
                ServerEvent::Up { body, .. } => {
                    let id = body.as_u64().expect("a request's number");
                    *self.taken.entry(id).or_default() += 1;
                }
                ServerEvent::DevicesChanged(_) | ServerEvent::Left { .. } => {}
            }
        }
    }

    /// Reads what the computer answers, for as long as `wait` or until
    /// the outbox is empty, as the phone app would.
    async fn settle(&mut self, wait: Duration) {
        while let Some(phone) = self.phone.as_mut() {
            if self.outbox.is_empty() && wait == WAIT {
                break;
            }
            match timeout(wait, phone.recv()).await {
                Err(_) => break,
                Ok(Ok(Some(Down::Ack { up }))) => self.outbox.taken(up),
                Ok(Ok(Some(down))) => {
                    if let Some(seq) = down.seq() {
                        self.last_seq = Some(seq);
                    }
                }
                Ok(Ok(None) | Err(_)) => self.phone = None,
            }
        }
        // The event of a request comes before its answer.
        self.on_events();
    }

    async fn reconnect(&mut self) {
        self.phone = None;
        let Ok(phone) =
            client::resume(&self.credentials, self.last_seq).await
        else {
            return;
        };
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
    let code = handle.pairing_code(address.clone());
    let (phone, credentials) =
        client::pair(&address, code.fingerprint, &code.secret, "Pixel")
            .await
            .unwrap();
    // Taken here rather than by `World`, which has no phone yet.
    loop {
        let event = timeout(WAIT, events.recv()).await.unwrap().unwrap();
        if let ServerEvent::NeedSnapshot { conn, .. } = event {
            handle.snapshot(conn, vec![json!("everything")]);
            break;
        }
    }
    let mut world = World {
        handle,
        events,
        credentials,
        phone: Some(phone),
        last_seq: None,
        outbox: Outbox::new(0),
        taken: BTreeMap::new(),
        made: 0,
    };
    let mut full = false;
    for step in steps {
        match step {
            Step::Full => full = true,
            Step::Free => full = false,
            Step::Ask => {
                world.made += 1;
                let up = world.outbox.push(json!(world.made));
                if let Some(phone) = &world.phone {
                    phone.sender().send(up).unwrap();
                }
            }
            Step::Reconnect => world.reconnect().await,
        }
        writable(dir.path(), !full);
        world.settle(if full { QUIET } else { WAIT }).await;
        let told: Vec<u64> = (1..=world.made)
            .filter(|id| {
                !world
                    .outbox
                    .pending()
                    .any(|heiko_remote::wire::Up::Up { id: pending, .. }| {
                        pending == *id
                    })
            })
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
