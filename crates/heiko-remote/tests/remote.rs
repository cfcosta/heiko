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

/// Regression for #63: a cold snapshot exceeding the 16 MiB WebSocket message
/// limit transfers in bounded chunks, delivers concurrent live updates in
/// order, and converges at the declared cursor; interrupted transfers retry
/// cleanly on reconnect.
#[tokio::test(flavor = "multi_thread")]
async fn oversized_snapshot_exceeding_16_mib_transfers_with_live_updates_and_retries_cleanly()
 {
    let mut host = host().await;
    // Advance feed to seq 3 before connecting.
    for n in 1..=3u64 {
        host.handle.broadcast(p(&n));
    }

    // Build synthetic snapshot history > 18 MiB (exceeding MAX_WS_MESSAGE = 16 MiB).
    let giant = Payload::new(vec![0x5a; 18 * 1024 * 1024]);
    assert!(giant.len() > heiko_remote::wire::MAX_WS_MESSAGE);

    let code = host.handle.pairing_code(host.address.clone());
    let replica = ReplicaId::random();
    let (phone, creds) = client::pair(
        &host.address,
        code.fingerprint,
        &code.secret,
        "Pixel",
        replica,
    )
    .await
    .unwrap();
    let ServerEvent::NeedSnapshot { conn, .. } = host.event().await else {
        panic!("expected NeedSnapshot");
    };

    // Start the >18 MiB snapshot transfer and immediately interrupt it by
    // dropping `phone`, verifying reconnect retries cleanly.
    host.handle.snapshot(conn, vec![giant.clone()]);
    drop(phone);
    assert_eq!(host.left().await, creds.device);

    // Reconnect with `last: None` (cursor was never set by interrupted transfer).
    let mut phone = client::resume(&creds, replica, None).await.unwrap();
    assert!(!phone.resumed());
    let ServerEvent::NeedSnapshot { conn, .. } = host.event().await else {
        panic!("expected NeedSnapshot after interrupted transfer");
    };

    // Send the >18 MiB snapshot AND queue 5 live updates while it is in flight.
    host.handle.snapshot(conn, vec![giant.clone()]);
    for live in 1..=5u64 {
        host.handle.broadcast(p(&format!("live-{live}")));
    }

    let Down::Snapshot { seq, bodies } =
        tokio::time::timeout(Duration::from_secs(15), phone.recv())
            .await
            .expect("timed out receiving chunked snapshot")
            .unwrap()
            .unwrap()
    else {
        panic!("expected reassembled Down::Snapshot");
    };
    assert_eq!(seq, 3, "snapshot must declare exact feed cursor");
    assert_eq!(bodies.len(), 1);
    assert_eq!(bodies[0].len(), giant.len());
    assert_eq!(bodies[0], giant);

    // Every live update broadcast during the snapshot transfer must follow in
    // exact sequence order.
    for live in 1..=5u64 {
        let Down::Message {
            seq: msg_seq,
            body: msg_body,
        } = recv(&mut phone).await
        else {
            panic!("expected live Down::Message {live}");
        };
        assert_eq!(msg_seq, 3 + live);
        assert_eq!(msg_body, p(&format!("live-{live}")));
    }
}

/// Regression for #63: an individual broadcast update exceeding the 16 MiB
/// WebSocket message limit must transfer in bounded chunks both live and on
/// replay without disconnecting or permanently poisoning replay.
#[tokio::test(flavor = "multi_thread")]
async fn oversized_individual_update_exceeding_16_mib_does_not_poison_replay() {
    let mut host = host().await;
    let (mut phone, creds, replica) = host.pair().await;
    let last_seq = recv(&mut phone).await.seq().unwrap();
    let cursor = phone.cursor(last_seq);

    // Disconnect phone, broadcast a >17 MiB single update + a small follow-up.
    drop(phone);
    let huge_update = Payload::new(vec![0xa5; 17 * 1024 * 1024]);
    host.handle.broadcast(huge_update.clone());
    host.handle.broadcast(p("after-huge"));

    // Resume from `cursor`: replay must deliver the >17 MiB update and the
    // follow-up cleanly without poisoning replay.
    let mut phone =
        client::resume(&creds, replica, Some(cursor)).await.unwrap();
    assert!(phone.resumed());

    let Down::Message { seq, body } =
        tokio::time::timeout(Duration::from_secs(15), phone.recv())
            .await
            .expect("timed out receiving oversized replayed update")
            .unwrap()
            .unwrap()
    else {
        panic!("expected oversized Down::Message");
    };
    assert_eq!(seq, last_seq + 1);
    assert_eq!(body.len(), huge_update.len());
    assert_eq!(body, huge_update);

    let Down::Message { seq, body } = recv(&mut phone).await else {
        panic!("expected follow-up Down::Message");
    };
    assert_eq!(seq, last_seq + 2);
    assert_eq!(body, p("after-huge"));
}

/// Regression for #65: two real paired phones submitting different numbered
/// intents receive distinct, durable per-device executed-intent frontiers from
/// `ServerHandle::executed_for_device`, including across host restart, without
/// disclosing the other phone's intent state.
#[tokio::test(flavor = "multi_thread")]
async fn two_paired_phones_have_distinct_durable_executed_frontiers_across_restart()
 {
    let dir = tempfile::tempdir().unwrap();
    let start_server = |dir_path: std::path::PathBuf| async move {
        Server::start(ServerConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            dir: dir_path,
            host: "desk".into(),
            clock: std::sync::Arc::new(SystemClock),
        })
        .await
        .unwrap()
    };

    let (server, mut events) = start_server(dir.path().to_path_buf()).await;
    let addr = Address {
        host: "127.0.0.1".into(),
        port: server.local_addr().port(),
    };

    async fn pair_phone(
        server: &ServerHandle,
        events: &mut tokio::sync::mpsc::UnboundedReceiver<ServerEvent>,
        addr: &Address,
        name: &str,
    ) -> (client::Connection, client::Credentials, ReplicaId) {
        let code = server.pairing_code(addr.clone());
        let replica = ReplicaId::random();
        let (mut conn, creds) =
            client::pair(addr, code.fingerprint, &code.secret, name, replica)
                .await
                .unwrap();
        loop {
            match events.recv().await.unwrap() {
                ServerEvent::NeedSnapshot { conn: cid, .. } => {
                    server.snapshot(cid, vec![p("snap")]);
                    break;
                }
                ServerEvent::DevicesChanged(_) => {}
                other => panic!("unexpected event: {other:?}"),
            }
        }
        let _ = recv(&mut conn).await;
        (conn, creds, replica)
    }

    let (mut phone_a, creds_a, replica_a) =
        pair_phone(&server, &mut events, &addr, "Phone A").await;
    let (mut phone_b, creds_b, replica_b) =
        pair_phone(&server, &mut events, &addr, "Phone B").await;

    // Phone A submits 2 numbered intents; Phone B submits 1 numbered intent.
    let mut outbox_a = Outbox::with_replica(replica_a);
    let mut outbox_b = Outbox::with_replica(replica_b);
    phone_a.sender().send(outbox_a.push(p("a-1"))).unwrap();
    phone_a.sender().send(outbox_a.push(p("a-2"))).unwrap();
    phone_b.sender().send(outbox_b.push(p("b-1"))).unwrap();

    for _ in 0..3 {
        let dot = loop {
            match events.recv().await.unwrap() {
                ServerEvent::Up { dot: Some(dot), .. } => break dot,
                ServerEvent::DevicesChanged(_) => {}
                other => panic!("unexpected event: {other:?}"),
            }
        };
        server.ack_up(dot);
    }

    // Wait for all ACKs so `phones.cbor` is durably persisted.
    assert_eq!(recv(&mut phone_a).await, Down::Ack { up: 1 });
    assert_eq!(recv(&mut phone_a).await, Down::Ack { up: 2 });
    assert_eq!(recv(&mut phone_b).await, Down::Ack { up: 1 });

    let mut expected_a = heiko_crdt::dot::DotContext::new();
    expected_a.insert(heiko_crdt::dot::Dot::new(replica_a, 1));
    expected_a.insert(heiko_crdt::dot::Dot::new(replica_a, 2));
    let mut expected_b = heiko_crdt::dot::DotContext::new();
    expected_b.insert(heiko_crdt::dot::Dot::new(replica_b, 1));

    assert_eq!(server.executed_for_device(&creds_a.device), expected_a);
    assert_eq!(server.executed_for_device(&creds_b.device), expected_b);
    assert_ne!(
        server.executed_for_device(&creds_a.device),
        server.executed_for_device(&creds_b.device)
    );

    // Restart server against the same `dir` and verify durable frontiers survive.
    drop(phone_a);
    drop(phone_b);
    server.stop();
    drop(server);

    let (restarted, _events) = start_server(dir.path().to_path_buf()).await;
    assert_eq!(restarted.executed_for_device(&creds_a.device), expected_a);
    assert_eq!(restarted.executed_for_device(&creds_b.device), expected_b);
}
