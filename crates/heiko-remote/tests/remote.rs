//! A host and phones in one process, over real TLS and WebSockets on
//! the loopback.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::time::Duration;

use heiko_remote::{
    Address,
    ClientError,
    Down,
    Fingerprint,
    Payload,
    Refusal,
    ReplicaId,
    Server,
    ServerConfig,
    ServerEvent,
    ServerHandle,
    SystemClock,
    client,
    outbox::Outbox,
    server::REPLAY,
};
use tokio::sync::mpsc::UnboundedReceiver;

fn p<T: serde::Serialize + ?Sized>(v: &T) -> Payload {
    Payload::encode_wire(v).unwrap()
}

struct Host {
    handle: ServerHandle,
    events: UnboundedReceiver<ServerEvent>,
    address: Address,
    _dir: tempfile::TempDir,
}

async fn host() -> Host {
    let dir = tempfile::tempdir().unwrap();
    let (handle, events) = Server::start(ServerConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        dir: dir.path().to_owned(),
        host: "desk".into(),
        clock: std::sync::Arc::new(SystemClock),
    })
    .await
    .unwrap();
    let address = Address {
        host: "127.0.0.1".into(),
        port: handle.local_addr().port(),
    };
    Host {
        handle,
        events,
        address,
        _dir: dir,
    }
}

impl Host {
    /// The next event that is not a change to the list of phones, nor a
    /// phone leaving.
    async fn event(&mut self) -> ServerEvent {
        loop {
            let event = self.any_event().await;
            if !matches!(
                event,
                ServerEvent::DevicesChanged(_) | ServerEvent::Left { .. }
            ) {
                return event;
            }
        }
    }

    async fn any_event(&mut self) -> ServerEvent {
        tokio::time::timeout(Duration::from_secs(5), self.events.recv())
            .await
            .expect("an event in time")
            .expect("the server runs")
    }

    /// The next phone that left.
    async fn left(&mut self) -> String {
        loop {
            if let ServerEvent::Left { device } = self.any_event().await {
                return device;
            }
        }
    }

    async fn pair(
        &mut self,
    ) -> (client::Connection, client::Credentials, ReplicaId) {
        let replica = ReplicaId::random();
        let code = self.handle.pairing_code(self.address.clone());
        let (conn, creds) = client::pair(
            &self.address,
            code.fingerprint,
            &code.secret,
            "Pixel",
            replica,
        )
        .await
        .unwrap();
        // A new phone needs everything.
        let ServerEvent::NeedSnapshot { conn: cid, device } =
            self.event().await
        else {
            panic!("no snapshot asked for");
        };
        assert_eq!(device.name, "Pixel");
        self.handle.snapshot(cid, vec![p("everything")]);
        (conn, creds, replica)
    }
}

async fn recv(connection: &mut client::Connection) -> Down {
    connection.recv().await.unwrap().expect("a message")
}

fn body(down: Down) -> Payload {
    match down {
        Down::Message { body, .. } => body,
        other => panic!("{other:?}, not a message"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_pairs_and_messages_go_both_ways() {
    let mut host = host().await;
    let (mut phone, credentials, _replica) = host.pair().await;
    assert_eq!(credentials.host, "desk");
    assert_eq!(credentials.fingerprint, host.handle.fingerprint());
    assert_eq!(host.handle.paired().len(), 1);
    let Down::Snapshot { seq, bodies } = recv(&mut phone).await else {
        panic!("no snapshot");
    };
    assert_eq!(bodies, [p("everything")]);
    host.handle.broadcast(p(&("run", 1u64)));
    let message = recv(&mut phone).await;
    assert_eq!(message.seq(), Some(seq + 1));
    assert_eq!(body(message), p(&("run", 1u64)));
    let mut outbox = Outbox::new(0);
    phone
        .sender()
        .send(outbox.push(p(&("steer", "go"))))
        .unwrap();
    let ServerEvent::Up {
        dot, device, body, ..
    } = host.event().await
    else {
        panic!("nothing came up");
    };
    assert_eq!(device.id, credentials.device);
    assert_eq!(body, p(&("steer", "go")));
    host.handle.ack_up(dot.expect("durable dot"));
    assert_eq!(recv(&mut phone).await, Down::Ack { up: 1 });
}

/// A request the phone sends again, its answer lost with a connection,
/// is answered again and taken once; the
/// next is taken.
#[tokio::test(flavor = "multi_thread")]
async fn a_request_sent_again_is_taken_once() {
    let mut host = host().await;
    let (mut phone, credentials, replica) = host.pair().await;
    let last_seq = recv(&mut phone).await.seq().unwrap();
    let last = phone.cursor(last_seq);
    let mut outbox = Outbox::new(0);
    let first = outbox.push(p("first"));
    phone.sender().send(first.clone()).unwrap();
    let ServerEvent::Up { dot, .. } = host.event().await else {
        panic!("nothing came up");
    };
    host.handle.ack_up(dot.expect("durable dot"));
    assert_eq!(recv(&mut phone).await, Down::Ack { up: 1 });
    // Its answer was lost: the phone sends it again on a new connection.
    drop(phone);
    let mut phone = client::resume(&credentials, replica, Some(last))
        .await
        .unwrap();
    phone.sender().send(first).unwrap();
    assert_eq!(recv(&mut phone).await, Down::Ack { up: 1 });
    phone.sender().send(outbox.push(p("second"))).unwrap();
    let ServerEvent::Up { dot, body, .. } = host.event().await else {
        panic!("nothing came up");
    };
    assert_eq!(body, p("second"), "the first was not taken again");
    host.handle.ack_up(dot.expect("durable dot"));
    assert_eq!(recv(&mut phone).await, Down::Ack { up: 2 });
}

/// A transient message reaches the phone connected now, takes no
/// number, and is not replayed to a phone that comes back; that phone
/// resumes, gets what it missed in order, and what follows after.
#[tokio::test(flavor = "multi_thread")]
async fn a_transient_message_reaches_who_is_there_and_is_not_kept() {
    let mut host = host().await;
    let (mut phone, credentials, replica) = host.pair().await;
    let last_seq = recv(&mut phone).await.seq().unwrap();
    let last = phone.cursor(last_seq);
    host.handle.broadcast_transient(p(&("image", "bytes")));
    let transient = recv(&mut phone).await;
    assert_eq!(
        transient,
        Down::Transient {
            body: p(&("image", "bytes"))
        }
    );
    assert_eq!(transient.seq(), None);
    drop(phone);
    host.handle.broadcast_transient(p("missed"));
    host.handle.broadcast(p(&1u64));
    host.handle.broadcast(p(&2u64));
    let mut phone = client::resume(&credentials, replica, Some(last))
        .await
        .unwrap();
    assert!(phone.resumed());
    let first = recv(&mut phone).await;
    assert_eq!(
        first.seq(),
        Some(last_seq + 1),
        "the transients took no number"
    );
    assert_eq!(body(first), p(&1u64));
    let second = recv(&mut phone).await;
    assert_eq!(second.seq(), Some(last_seq + 2));
    assert_eq!(body(second), p(&2u64));
    // New messages follow.
    host.handle.broadcast(p(&3u64));
    assert_eq!(body(recv(&mut phone).await), p(&3u64));
}

#[tokio::test(flavor = "multi_thread")]
async fn unicast_transient_reaches_only_target_device() {
    let mut host = host().await;
    let (mut phone_a, creds_a, _) = host.pair().await;
    let _ = recv(&mut phone_a).await;
    let (mut phone_b, _creds_b, _) = host.pair().await;
    let _ = recv(&mut phone_b).await;

    host.handle
        .send_transient(&creds_a.device, p(&("only", "a")));
    host.handle.broadcast(p("after"));

    let a_first = recv(&mut phone_a).await;
    assert_eq!(
        a_first,
        Down::Transient {
            body: p(&("only", "a"))
        }
    );
    assert_eq!(body(recv(&mut phone_a).await), p("after"));

    // Phone B must NOT have seen the unicast transient; its very next
    // message is the broadcast `"after"`.
    assert_eq!(body(recv(&mut phone_b).await), p("after"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_away_for_hundreds_of_messages_replays_all_of_them() {
    let mut host = host().await;
    let (mut phone, credentials, replica) = host.pair().await;
    let last_seq = recv(&mut phone).await.seq().unwrap();
    let last = phone.cursor(last_seq);
    drop(phone);
    // Exceeds the server's per-connection outbound queue (256), while
    // still well inside `REPLAY` (4096): the phone must resume without
    // being evicted mid-replay and receive every missed message in order.
    let missed = 320usize;
    for n in 0..missed {
        host.handle.broadcast(p(&n));
    }
    let mut phone = client::resume(&credentials, replica, Some(last))
        .await
        .unwrap();
    assert!(phone.resumed(), "missed {missed} <= REPLAY must replay");
    for n in 0..missed {
        let Down::Message { seq, body } = recv(&mut phone).await else {
            panic!("expected replayed message {n}");
        };
        assert_eq!(seq, last_seq + 1 + n as u64);
        assert_eq!(body, p(&n));
    }
    // Live messages after the replay keep arriving on the same link.
    host.handle.broadcast(p("live"));
    let Down::Message { seq, body } = recv(&mut phone).await else {
        panic!("expected live message after replay");
    };
    assert_eq!(seq, last_seq + 1 + missed as u64);
    assert_eq!(body, p("live"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_away_too_long_gets_a_snapshot() {
    let mut host = host().await;
    let (mut phone, credentials, replica) = host.pair().await;
    let last_seq = recv(&mut phone).await.seq().unwrap();
    let last = phone.cursor(last_seq);
    drop(phone);
    for n in 0..=REPLAY {
        host.handle.broadcast(p(&n));
    }
    let mut phone = client::resume(&credentials, replica, Some(last))
        .await
        .unwrap();
    assert!(!phone.resumed());
    let ServerEvent::NeedSnapshot { conn, .. } = host.event().await else {
        panic!("no snapshot asked for");
    };
    host.handle.snapshot(conn, vec![p("again")]);
    let Down::Snapshot { seq, bodies } = recv(&mut phone).await else {
        panic!("no snapshot");
    };
    assert_eq!(seq, last_seq + REPLAY as u64 + 1);
    assert_eq!(bodies, [p("again")]);
}

/// A phone whose connection closes has left, and says which; the app
/// drops what it kept for it (ADR 0046). A revoked one has left too.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_that_goes_has_left() {
    let mut host = host().await;
    let (mut phone, credentials, replica) = host.pair().await;
    recv(&mut phone).await;
    drop(phone);
    assert_eq!(host.left().await, credentials.device);
    let mut phone = client::resume(&credentials, replica, None).await.unwrap();
    let ServerEvent::NeedSnapshot { conn, .. } = host.event().await else {
        panic!("no snapshot asked for");
    };
    host.handle.snapshot(conn, vec![p("again")]);
    recv(&mut phone).await;
    assert!(host.handle.revoke(&credentials.device).await.unwrap());
    assert_eq!(host.left().await, credentials.device);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revoked_phone_is_cut_off() {
    let mut host = host().await;
    let (mut phone, credentials, replica) = host.pair().await;
    recv(&mut phone).await;
    assert!(host.handle.revoke(&credentials.device).await.unwrap());
    assert!(matches!(phone.recv().await, Ok(None) | Err(_)));
    let refused = client::resume(&credentials, replica, None).await;
    assert!(matches!(
        refused,
        Err(ClientError::Refused(Refusal::UnknownToken))
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn another_certificate_is_caught() {
    let host = host().await;
    assert_eq!(
        client::probe(&host.address).await.unwrap(),
        host.handle.fingerprint()
    );
    let code = host.handle.pairing_code(host.address.clone());
    let other = Fingerprint([7; 32]);
    let caught = client::pair(
        &host.address,
        other,
        &code.secret,
        "Pixel",
        ReplicaId::random(),
    )
    .await;
    let Err(ClientError::CertificateMismatch { found }) = caught else {
        panic!("not caught: {:?}", caught.err());
    };
    assert_eq!(found, host.handle.fingerprint());
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_listening_is_unreachable() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let address = Address {
        host: "127.0.0.1".into(),
        port,
    };
    let error = client::probe(&address).await.unwrap_err();
    assert!(error.is_unreachable(), "{error}");
}
