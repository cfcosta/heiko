//! Drive real HTTP framing and inference parsing with a paused clock.

mod churn;
mod deadline;
mod faults;

use std::{io, sync::Mutex, time::Duration};

use futures_util::{FutureExt, StreamExt};
use heiko_ai::{
    event::AssistantEvent,
    http::{self, Dialer, Request},
    llm::EventStream,
    openrouter::{SseResponsesParser, classify_http_error},
    retry::{AttemptBudget, Class, Delivery},
    sse::{SseLimits, SseTurn, drive_sse_turn, drive_sse_with_client},
};
use heiko_testing::block_on;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream},
    time::{Instant, sleep, timeout},
};
use url::Url;

const HEAD: &[u8] =
    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";
const START: &[u8] =
    b"data: {\"type\":\"response.created\",\"response\":{\"id\":\"r1\"}}\n\n";
const TEXT:&[u8]=concat!(
    "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"m\"}}\n\n",
    "data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"delta\":\"hi\"}\n\n"
).as_bytes();
const CLOSE:&[u8]= b"data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"m\",\"content\":[{\"type\":\"output_text\",\"text\":\"hi\"}]}}\n\n";
const END: &[u8] = b"data: {\"type\":\"response.completed\",\"response\":{\"id\":\"r1\",\"status\":\"completed\"}}\n\n";

struct Pipe(Mutex<Option<DuplexStream>>);

impl Dialer for Pipe {
    type Stream = DuplexStream;

    async fn dial(&self, _: &Url) -> io::Result<Self::Stream> {
        if let Some(stream) = self.0.lock().unwrap().take() {
            return Ok(stream);
        }
        std::future::pending().await
    }
}

fn request() -> Request {
    Request::get(Url::parse("https://example.test/stream").unwrap())
}

fn stream() -> (EventStream, DuplexStream) {
    let (client, server) = tokio::io::duplex(4096);
    let turn = SseTurn::new(
        "m",
        1,
        SseResponsesParser::new("m", 1),
        classify_http_error,
    )
    .with_limits(SseLimits {
        first_event_timeout: Duration::from_secs(7),
        progress_timeout: Duration::from_secs(3),
        ..SseLimits::default()
    });
    (
        drive_sse_turn(
            Pipe(Mutex::new(Some(client))),
            Default::default(),
            turn,
            "test",
            || async { Ok(request()) },
        ),
        server,
    )
}

async fn head(peer: &mut DuplexStream, bytes: &[u8]) {
    let mut req = [0; 4096];
    let n = peer.read(&mut req).await.unwrap();
    assert!(req[..n].starts_with(b"GET /stream "));
    peer.write_all(bytes).await.unwrap();
}

#[test]
fn heartbeats_cannot_extend_either_progress_deadline() {
    for (accepted, seconds, phase) in
        [(false, 7, "first event"), (true, 3, "progress")]
    {
        block_on(async move {
            let (events, mut peer) = stream();
            let task = tokio::spawn(async move {
                head(&mut peer, HEAD).await;
                if accepted {
                    peer.write_all(START).await.unwrap();
                }
                for _ in 0..12 {
                    sleep(Duration::from_secs(1)).await;
                    if peer
                        .write_all(
                            b": ping\n\ndata: {\"type\":\"unknown\"}\n\n",
                        )
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
                panic!("timers did not stop the request");
            });
            let before = Instant::now();
            let events = events.collect::<Vec<_>>().await;
            assert!(
                matches!(events.as_slice(), [
                AssistantEvent::Start { .. },
                AssistantEvent::Error { message, class: Class::Fatal, .. }
            ] if message.contains(phase)),
                "{events:?}"
            );
            assert!(
                before.elapsed().abs_diff(Duration::from_secs(seconds))
                    < Duration::from_millis(10)
            );
            task.await.unwrap();
        });
    }
}

#[test]
fn an_unpolled_consumer_does_not_time_out_the_provider() {
    block_on(async {
        let (mut events, mut peer) = stream();
        let task = tokio::spawn(async move {
            head(&mut peer, HEAD).await;
            peer.write_all(START).await.unwrap();
            peer
        });
        assert!(matches!(
            events.next().await,
            Some(AssistantEvent::Start { .. })
        ));
        let mut peer = task.await.unwrap();
        sleep(Duration::from_secs(1000)).await;
        peer.write_all(END).await.unwrap();
        assert!(matches!(
            events.next().await,
            Some(AssistantEvent::Done { .. })
        ));
        assert_eq!(events.next().await, None);
    });
}

#[test]
fn the_turn_byte_limit_stops_at_the_first_terminal() {
    let bytes = [b": hello\n\n".as_slice(), START, END].concat();
    for split in 1..=bytes.len() + 3 {
        for excess in [0, 1] {
            let mut turn = SseTurn::new(
                "m",
                1,
                SseResponsesParser::new("m", 1),
                classify_http_error,
            )
            .with_limits(SseLimits {
                max_turn_bytes: bytes.len() - excess,
                ..SseLimits::default()
            });
            let input = [bytes.as_slice(), b"xxx"].concat();
            let events: Vec<_> = input
                .chunks(split)
                .flat_map(|chunk| turn.chunk(chunk))
                .collect();
            assert!(turn.is_finished());
            assert_eq!(events.len(), 2);
            if excess == 0 {
                assert!(matches!(events[1], AssistantEvent::Done { .. }));
            } else {
                assert!(
                    matches!(&events[1], AssistantEvent::Error { message, .. } if message.contains("limit"))
                );
            }
        }
    }
}

#[test]
fn connect_headers_and_whole_body_have_independent_timeouts() {
    block_on(async {
        let result = http::open(&Pipe(Mutex::new(None)), &request()).await;
        let err = result.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(err.to_string().contains("connect"));
        for (wire, phase) in [
            (b"".as_slice(), "headers"),
            (b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nok", "body"),
        ] {
            let (client, mut peer) = tokio::io::duplex(4096);
            let server = tokio::spawn(async move {
                head(&mut peer, wire).await;
                let mut byte = [0];
                assert_eq!(peer.read(&mut byte).await.unwrap(), 0);
            });
            let request = request();
            let dialer = Pipe(Mutex::new(Some(client)));
            let result = timeout(
                Duration::from_secs(180),
                http::send(&dialer, &request),
            )
            .await
            .unwrap();
            let err = result.unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::TimedOut);
            assert!(err.to_string().contains(phase));
            server.await.unwrap();
        }
    });
}

struct Peers(tokio::sync::mpsc::UnboundedSender<(Url, DuplexStream)>);

impl Dialer for Peers {
    type Stream = DuplexStream;

    async fn dial(&self, url: &Url) -> io::Result<Self::Stream> {
        let (client, peer) = tokio::io::duplex(4096);
        self.0.send((url.clone(), peer)).unwrap();
        Ok(client)
    }

    async fn dial_with_alpn(
        &self,
        url: &Url,
    ) -> io::Result<(Self::Stream, ::http::Version)> {
        Ok((self.dial(url).await?, ::http::Version::HTTP_2))
    }
}

fn pool(
    limits: http::Limits,
) -> (
    http::Client<Peers>,
    tokio::sync::mpsc::UnboundedReceiver<(Url, DuplexStream)>,
) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    (http::Client::new(Peers(tx), limits), rx)
}

#[test]
fn one_shot_connects_obey_the_shared_dial_limit() {
    // Hold the dial and the response headers separately. Releasing the
    // first must admit the next dial, even while headers are outstanding.
    struct Dials(
        tokio::sync::mpsc::UnboundedSender<
            tokio::sync::oneshot::Sender<DuplexStream>,
        >,
    );
    impl Dialer for Dials {
        type Stream = DuplexStream;
        async fn dial(&self, _: &Url) -> io::Result<Self::Stream> {
            let (release, stream) = tokio::sync::oneshot::channel();
            self.0.send(release).unwrap();
            Ok(stream.await.unwrap())
        }
    }
    block_on(async {
        let (tx, mut dials) = tokio::sync::mpsc::unbounded_channel();
        let client = http::Client::new(
            Dials(tx),
            http::Limits {
                max_idle_per_host: 0,
                max_connecting: 1,
                ..Default::default()
            },
        );
        let mut first = Box::pin(client.open(request()));
        let second = client.clone();
        let mut next = Box::pin(second.open(request()));
        assert!(first.as_mut().now_or_never().is_none());
        let cancelled = dials.try_recv().unwrap();
        assert!(next.as_mut().now_or_never().is_none());
        assert!(
            dials.try_recv().is_err(),
            "concurrent dial exceeded the cap"
        );
        drop(first);
        assert!(cancelled.is_closed());
        assert!(next.as_mut().now_or_never().is_none());
        let (socket, mut server) = tokio::io::duplex(4096);
        dials.try_recv().unwrap().send(socket).unwrap();
        assert!(next.as_mut().now_or_never().is_none());
        let mut third = Box::pin(client.open(request()));
        assert!(third.as_mut().now_or_never().is_none());
        let waiting = dials.try_recv().unwrap();
        assert!(!waiting.is_closed());
        let (response, ()) = tokio::join!(next, head(&mut server, HEAD));
        assert_eq!(response.unwrap().status, 200);
        drop(third);
        assert!(waiting.is_closed());
    });
}

#[test]
fn a_full_http_queue_refuses_before_preparation_and_releases_cancelled_waits() {
    block_on(async {
        let (client, mut peers) = pool(http::Limits {
            max_active: 1,
            max_waiting: 1,
            ..Default::default()
        });
        let held = AttemptBudget::default();
        let mut active = drive_sse_with_client(
            client.clone(),
            Default::default(),
            deadline_turn(&held),
            "test",
            || async { std::future::pending().await },
        );
        assert!(active.next().now_or_never().is_none());
        let enqueue = |budget| {
            drive_sse_with_client(
                client.clone(),
                Default::default(),
                deadline_turn(budget),
                "test",
                || async { panic!("an excess request reached preparation") },
            )
        };
        let queued = AttemptBudget::default();
        let mut waiter = enqueue(&queued);
        assert!(waiter.next().now_or_never().is_none());
        sleep(Duration::from_millis(50)).await;
        let denied = AttemptBudget::default();
        let events =
            enqueue(&denied).collect::<Vec<_>>().now_or_never().unwrap();
        assert!(matches!(events.as_slice(), [
            AssistantEvent::Start { .. },
            AssistantEvent::Error { message, class: Class::Fatal, .. }
        ] if message.contains("queue is full")));
        assert_eq!(denied.history()[0].delivery, Delivery::Rejected);
        assert_eq!(
            client
                .open(request())
                .now_or_never()
                .unwrap()
                .unwrap_err()
                .kind(),
            io::ErrorKind::WouldBlock
        );
        drop(waiter);
        assert!(queued.wait_for_idle().now_or_never().is_some());
        let attempt = &queued.history()[0];
        assert!(
            attempt.cancelled
                && attempt.queued_for >= Duration::from_millis(50),
            "{attempt:?}"
        );
        assert!(peers.try_recv().is_err());
        let mut replacement = Box::pin(client.open(request()));
        assert!(replacement.as_mut().now_or_never().is_none());
        drop(active);
        let (stream, ()) = tokio::join!(replacement, async {
            let (_, mut peer) = peers.recv().await.unwrap();
            head(&mut peer, b"HTTP/1.1 204 No Content\r\n\r\n").await;
        });
        assert_eq!(stream.unwrap().status, 204);
        assert!(peers.try_recv().is_err());
    });
}

#[test]
fn dropping_a_stalled_body_releases_the_permit_and_the_connection() {
    block_on(async {
        let (client, mut peers) = pool(http::Limits {
            max_active: 1,
            admission_timeout: Duration::from_secs(2),
            ..http::Limits::default()
        });
        let server = tokio::spawn(async move {
            let (_, mut peer) = peers.recv().await.unwrap();
            head(&mut peer, HEAD).await;
            let mut byte = [0];
            assert_eq!(
                timeout(Duration::from_secs(5), peer.read(&mut byte))
                    .await
                    .unwrap()
                    .unwrap(),
                0
            );
            let (_, mut next) = peers.recv().await.unwrap();
            head(&mut next, b"HTTP/1.1 204 No Content\r\n\r\n").await;
            assert!(peers.try_recv().is_err());
        });
        let response = client.open(request()).await.unwrap();
        let err = client.clone().open(request()).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(err.to_string().contains("admission"));
        drop(response);
        let next = client.open(request()).await.unwrap();
        assert_eq!(next.status, 204);
        server.await.unwrap();
    });
}

#[test]
fn pool_separates_origins_refreshes_credentials_and_expires_idle_connections() {
    block_on(async {
        let (client, mut peers) = pool(http::Limits {
            idle_timeout: Duration::from_secs(3),
            ..http::Limits::default()
        });
        let server = tokio::spawn(async move {
            let (url, mut a) = peers.recv().await.unwrap();
            assert_eq!(url.host_str(), Some("example.test"));
            for bearer in ["first", "second"] {
                let mut buf = [0; 4096];
                let n = a.read(&mut buf).await.unwrap();
                let wire = std::str::from_utf8(&buf[..n]).unwrap();
                assert!(
                    wire.starts_with("GET /stream?q=1 HTTP/1.1\r\n"),
                    "{wire}"
                );
                assert!(
                    wire.contains(&format!(
                        "authorization: Bearer {bearer}\r\n"
                    ))
                );
                assert_eq!(wire.matches("authorization:").count(), 1);
                a.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                    .await
                    .unwrap();
            }
            let (url, mut b) = peers.recv().await.unwrap();
            assert_eq!(url.host_str(), Some("another.test"));
            head(&mut b, b"HTTP/1.1 204 No Content\r\n\r\n").await;
            for mut peer in [a, b] {
                let mut byte = [0];
                assert_eq!(
                    timeout(Duration::from_secs(8), peer.read(&mut byte))
                        .await
                        .unwrap()
                        .unwrap(),
                    0
                );
            }
        });
        for bearer in ["first", "second"] {
            let url =
                Url::parse("https://example.test/stream?q=1#omitted").unwrap();
            let mut response =
                client.open(Request::get(url).bearer(bearer)).await.unwrap();
            assert_eq!(response.bytes().await.unwrap().unwrap(), "ok");
            assert!(response.bytes().await.unwrap().is_none());
        }
        let url = Url::parse("https://another.test/stream").unwrap();
        assert_eq!(client.open(Request::get(url)).await.unwrap().status, 204);
        server.await.unwrap();
    });
}

#[test]
fn a_shared_client_can_move_to_a_new_runtime_and_rejects_bad_requests_before_dial()
 {
    let (client, mut peers) = pool(http::Limits {
        max_request_bytes: 2,
        ..http::Limits::default()
    });
    for _ in 0..2 {
        block_on(async {
            let mut large = request();
            large.body = vec![1; 3];
            for invalid in [
                large,
                request().header("Host", "elsewhere.test"),
                request().bearer("x\nbad"),
                request().header("Connection", "keep-alive"),
            ] {
                assert_eq!(
                    client.open(invalid).await.unwrap_err().kind(),
                    io::ErrorKind::InvalidData
                );
            }
            assert!(peers.try_recv().is_err());
            let (response, _peer) =
                tokio::join!(client.open(request()), async {
                    let (_, mut peer) = peers.recv().await.unwrap();
                    head(&mut peer, b"HTTP/1.1 204 No Content\r\n\r\n").await;
                    peer
                });
            assert_eq!(response.unwrap().status, 204);
        });
    }
}

fn pooled_turn<D: Dialer>(client: http::Client<D>) -> EventStream {
    heiko_ai::sse::drive_sse_with_client(
        client,
        Default::default(),
        SseTurn::new(
            "m",
            1,
            SseResponsesParser::new("m", 1),
            classify_http_error,
        ),
        "test",
        || async { Ok(request()) },
    )
}

#[test]
fn the_terminal_does_not_wait_for_a_short_trailer_or_a_stalled_tail() {
    for stalled in [true, false] {
        block_on(async move {
            let (client, mut peers) = pool(http::Limits {
                max_active: 1,
                ..http::Limits::default()
            });
            let server = tokio::spawn(async move {
                let (_, mut peer) = peers.recv().await.unwrap();
                head(&mut peer, b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: text/event-stream\r\n\r\n").await;
                let prefix = [START, END].concat();
                peer.write_all(format!("{:x}\r\n", prefix.len()).as_bytes())
                    .await
                    .unwrap();
                peer.write_all(&prefix).await.unwrap();
                peer.write_all(b"\r\n").await.unwrap();
                if stalled {
                    let mut byte = [0];
                    assert_eq!(
                        timeout(
                            Duration::from_millis(100),
                            peer.read(&mut byte)
                        )
                        .await
                        .unwrap()
                        .unwrap(),
                        0
                    );
                    peer = peers.recv().await.unwrap().1;
                } else {
                    sleep(Duration::from_millis(20)).await;
                    peer.write_all(
                        b"e\r\ndata: [DONE]\n\n\r\n0\r\nX-Trace: done\r\n\r\n",
                    )
                    .await
                    .unwrap();
                }
                head(&mut peer, b"HTTP/1.1 204 No Content\r\n\r\n").await;
                assert!(peers.try_recv().is_err());
            });
            let start = Instant::now();
            let budget = AttemptBudget::default();
            let mut events = drive_sse_with_client(
                client.clone(),
                Default::default(),
                deadline_turn(&budget),
                "test",
                || async { Ok(request()) },
            );
            assert!(matches!(
                events.next().await,
                Some(AssistantEvent::Start { .. })
            ));
            assert!(matches!(
                events.next().await,
                Some(AssistantEvent::Done { .. })
            ));
            assert!(start.elapsed() < Duration::from_millis(20));
            // Deliberately retain the terminal stream without polling EOF.
            // Both waiters should wake once the bounded drain releases
            // its permit. Completion itself never waits for this.
            assert!(budget.wait_for_idle().now_or_never().is_none());
            tokio::time::timeout(Duration::from_millis(80), async {
                tokio::join!(budget.wait_for_idle(), budget.wait_for_idle())
            })
            .await
            .unwrap();
            assert!(
                start.elapsed()
                    >= Duration::from_millis(if stalled { 50 } else { 20 })
            );
            assert!(budget.wait_for_idle().now_or_never().is_some());
            let next = client.open(request()).await.unwrap();
            assert_eq!(next.status, 204);
            assert!(start.elapsed() < Duration::from_millis(100));
            assert!(events.next().await.is_none());
            server.await.unwrap();
        });
    }
}

#[test]
fn a_header_timeout_cancels_an_in_flight_pooled_request() {
    block_on(async {
        let (client, mut peers) = pool(http::Limits {
            headers_timeout: Duration::from_secs(2),
            ..http::Limits::default()
        });
        let server = tokio::spawn(async move {
            let (_, mut peer) = peers.recv().await.unwrap();
            head(&mut peer, b"").await;
            let mut byte = [0];
            assert_eq!(
                timeout(Duration::from_secs(3), peer.read(&mut byte))
                    .await
                    .unwrap()
                    .unwrap(),
                0
            );
            assert!(peers.try_recv().is_err());
        });
        let events = pooled_turn(client).collect::<Vec<_>>().await;
        assert!(
            matches!(events.last(), Some(AssistantEvent::Error { message, class: Class::Fatal, .. }) if message.contains("headers timed out"))
        );
        server.await.unwrap();
    });
}

#[test]
fn pool_preserves_permanent_dial_errors_and_transient_failures() {
    struct Failed(io::ErrorKind);
    impl Dialer for Failed {
        type Stream = DuplexStream;
        async fn dial(&self, _: &Url) -> io::Result<Self::Stream> {
            Err(io::Error::new(self.0, "dial failed"))
        }
    }
    block_on(async {
        for (kind, expected) in [
            (io::ErrorKind::InvalidData, Class::Fatal),
            (io::ErrorKind::PermissionDenied, Class::Fatal),
            (io::ErrorKind::ConnectionRefused, Class::Retryable),
        ] {
            let client =
                http::Client::new(Failed(kind), http::Limits::default());
            let events = pooled_turn(client).collect::<Vec<_>>().await;
            assert!(
                matches!(events.last(), Some(AssistantEvent::Error { class, .. }) if *class == expected),
                "{events:?}"
            );
        }
    });
}

#[test]
fn alpn_must_negotiate_http2_and_may_stay_on_http1() {
    heiko_testing::block_on_io(async {
        use crate::common::https::Peer;
        for (offer, support) in [(true, true), (false, true), (true, false)] {
            let peer = Peer::start(support, 4, "{}".into(), "ok".into()).await;
            let client = http::Client::new(
                peer.tls.clone(),
                http::Limits {
                    prefer_http2: offer,
                    ..http::Limits::default()
                },
            );
            let h2 = offer && support;
            for _ in 0..3 {
                let mut body = client
                    .open(Request::post_json(
                        peer.url.clone(),
                        &serde_json::json!({}),
                    ))
                    .await
                    .unwrap();
                assert_eq!(
                    body.version,
                    if h2 {
                        ::http::Version::HTTP_2
                    } else {
                        ::http::Version::HTTP_11
                    }
                );
                assert_eq!(body.bytes().await.unwrap().unwrap(), "ok");
                assert!(body.bytes().await.unwrap().is_none());
            }
            assert_eq!(peer.counts(), (1, usize::from(h2), 3));
            peer.shutdown().await;
        }
    });
}

#[test]
fn unread_http2_streams_respect_the_peers_cap_and_release_it_on_drop() {
    heiko_testing::block_on_io(async {
        use crate::common::https::Peer;
        let peer = Peer::start(true, 2, "{}".into(), "ok".into()).await;
        let client = http::Client::new(
            peer.tls.clone(),
            http::Limits {
                prefer_http2: true,
                ..http::Limits::default()
            },
        );
        let large = || {
            client.open(Request::post_json(
                peer.url.join("/large").unwrap(),
                &serde_json::json!({}),
            ))
        };
        let small = || {
            client.open(Request::post_json(
                peer.url.clone(),
                &serde_json::json!({}),
            ))
        };
        let first = large().await.unwrap();
        let mut second = timeout(Duration::from_secs(2), small())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(second.bytes().await.unwrap().unwrap(), "ok");
        assert!(second.bytes().await.unwrap().is_none());
        let stopped = large().await.unwrap();
        let mut waiting = std::pin::pin!(small());
        assert!(
            timeout(Duration::from_millis(50), &mut waiting)
                .await
                .is_err()
        );
        assert_eq!(peer.counts(), (1, 1, 3));
        drop(first);
        let mut last = timeout(Duration::from_secs(2), waiting)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(last.bytes().await.unwrap().unwrap(), "ok");
        drop(stopped);
        assert_eq!(peer.counts(), (1, 1, 4));
        peer.shutdown().await;
    });
}

#[test]
fn a_cold_burst_shares_the_first_negotiated_http2_connection() {
    heiko_testing::block_on_io(async {
        use crate::common::https::Peer;
        let peer = Peer::start(true, 16, "{}".into(), "ok".into()).await;
        let client = http::Client::new(
            peer.tls.clone(),
            http::Limits {
                prefer_http2: true,
                ..http::Limits::default()
            },
        );
        let mut work = tokio::task::JoinSet::new();
        for _ in 0..16 {
            let client = client.clone();
            let req =
                Request::post_json(peer.url.clone(), &serde_json::json!({}));
            work.spawn(async move {
                let mut stream = client.open(req).await.unwrap();
                assert_eq!(stream.bytes().await.unwrap().unwrap(), "ok");
                assert!(stream.bytes().await.unwrap().is_none());
            });
        }
        while let Some(result) = work.join_next().await {
            result.unwrap();
        }
        assert_eq!(peer.counts(), (1, 1, 16));
        peer.shutdown().await;
    });
}

#[test]
fn a_cancelled_first_dial_yields_to_the_next_waiter_without_blocking_other_origins()
 {
    use std::sync::atomic::{AtomicBool, Ordering};
    struct WaitOnce(AtomicBool, Peers);
    impl Dialer for WaitOnce {
        type Stream = DuplexStream;
        async fn dial(&self, url: &Url) -> io::Result<Self::Stream> {
            if !self.0.swap(true, Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            self.1.dial(url).await
        }
    }
    block_on(async {
        let (tx, mut peers) = tokio::sync::mpsc::unbounded_channel();
        let client = http::Client::new(
            WaitOnce(AtomicBool::new(false), Peers(tx)),
            http::Limits {
                prefer_http2: true,
                ..http::Limits::default()
            },
        );
        let mut first = Box::pin(client.open(request()));
        let mut waiting = Box::pin(client.open(request()));
        assert!(first.as_mut().now_or_never().is_none());
        assert!(waiting.as_mut().now_or_never().is_none());
        assert!(peers.try_recv().is_err());
        let server = tokio::spawn(async move {
            for host in ["other.test", "example.test"] {
                let (url, mut peer) = peers.recv().await.unwrap();
                assert_eq!(url.host_str(), Some(host));
                head(&mut peer, b"HTTP/1.1 204 No Content\r\n\r\n").await;
            }
        });
        let other =
            Request::get(Url::parse("https://other.test/stream").unwrap());
        assert_eq!(client.open(other).await.unwrap().status, 204);
        drop(first);
        assert_eq!(waiting.await.unwrap().status, 204);
        server.await.unwrap();
    });
}

type Classifier =
    fn(u16, &str) -> (Class, String, Option<heiko_ai::refusal::Refusal>);

fn deadline_turn(
    budget: &AttemptBudget,
) -> SseTurn<SseResponsesParser, Classifier> {
    SseTurn::new(
        "m",
        1,
        SseResponsesParser::new("m", 1),
        classify_http_error as Classifier,
    )
    .with_budget(budget)
}

#[test]
fn a_started_sse_turn_can_never_dispatch_another_request() {
    block_on(async {
        for prefix in [b": ping\n\n".as_slice(), START, &[START, END].concat()]
        {
            let budget = AttemptBudget::default();
            let mut turn = deadline_turn(&budget);
            let mut events = turn.chunk(prefix);
            let complete = turn.is_finished();
            let (client, mut peers) = pool(http::Limits::default());
            let stream = drive_sse_with_client(
                client,
                Default::default(),
                turn,
                "second",
                || async {
                    panic!("the same SSE turn reached preparation twice")
                },
            );
            events.extend(stream.collect::<Vec<_>>().await);
            let [AssistantEvent::Start { .. }, terminal] = events.as_slice()
            else {
                panic!("expected one start and one terminal, got {events:?}");
            };
            if complete {
                assert!(matches!(terminal, AssistantEvent::Done { .. }));
            } else {
                assert!(
                    matches!(
                        terminal,
                        AssistantEvent::Error {
                            class: Class::Fatal,
                            ..
                        }
                    ),
                    "{terminal:?}"
                );
            }
            assert!(budget.history()[0].transport.is_none());
            assert!(budget.wait_for_idle().now_or_never().is_some());
            assert!(peers.try_recv().is_err());
        }
    });
}

#[test]
fn an_in_flight_budget_cannot_authorize_a_second_http_send() {
    block_on(async {
        let (client, mut peers) = pool(http::Limits::default());
        let budget = AttemptBudget::default();
        let mut active = drive_sse_with_client(
            client.clone(),
            Default::default(),
            deadline_turn(&budget),
            "first",
            || async { std::future::pending().await },
        );
        assert!(active.next().now_or_never().is_none());
        assert_eq!(
            budget.retry(Class::Retryable, 0.0),
            None,
            "an admitted turn is still preparing"
        );
        let second = drive_sse_with_client(
            client,
            Default::default(),
            deadline_turn(&budget),
            "second",
            || async { panic!("the same attempt reached preparation twice") },
        );
        let events = second.collect::<Vec<_>>().await;
        assert!(
            matches!(events.as_slice(),[AssistantEvent::Start{..},AssistantEvent::Error{class:Class::Fatal,message,..}] if message.contains("budget")),
            "{events:?}"
        );
        assert_eq!(budget.history()[0].class, None);
        assert!(peers.try_recv().is_err());
        assert!(budget.wait_for_idle().now_or_never().is_none());
        drop(active);
        assert!(budget.wait_for_idle().now_or_never().is_some());
        assert_eq!(budget.retry(Class::Retryable, 0.0), None);
        assert_eq!(budget.history()[0].delivery, Delivery::Rejected);
    });
}

#[test]
fn attempt_milestones_follow_content_and_exclude_heartbeats() {
    const PING: &[u8] = b": ping\n\n";
    block_on(async {
        let (client, mut peers) = pool(http::Limits::default());
        let budget = AttemptBudget::default();
        let task = tokio::spawn(async move {
            let (_, mut peer) = peers.recv().await.unwrap();
            head(&mut peer, HEAD).await;
            peer.write_all(PING).await.unwrap();
            for (seconds, bytes) in
                [(2, START), (3, TEXT), (2, CLOSE), (0, END)]
            {
                sleep(Duration::from_secs(seconds)).await;
                peer.write_all(bytes).await.unwrap();
            }
        });
        let events = drive_sse_with_client(
            client,
            Default::default(),
            deadline_turn(&budget),
            "first",
            || async { Ok(request()) },
        )
        .collect::<Vec<_>>()
        .await;
        task.await.unwrap();
        assert!(
            matches!(events.last(), Some(AssistantEvent::Done { .. })),
            "{events:?}"
        );
        let record = &budget.history()[0];
        for (value, target) in [
            (record.accepted_after, 2),
            (record.first_output_after, 5),
            (record.elapsed, 7),
        ] {
            assert!(
                value.unwrap().abs_diff(Duration::from_secs(target))
                    < Duration::from_millis(10),
                "{record:?}"
            );
        }
        assert_eq!(
            record.response_bytes,
            PING.len() + START.len() + TEXT.len() + CLOSE.len() + END.len()
        );
        assert!(!record.cancelled);
    });
}

#[test]
fn dropping_a_reader_preserves_any_already_decoded_terminal() {
    for complete in [true, false] {
        block_on(async move {
            let (client, mut peers) = pool(http::Limits::default());
            let budget = AttemptBudget::default();
            let server = tokio::spawn(async move {
                let (_, mut peer) = peers.recv().await.unwrap();
                let response = if complete {
                    [HEAD, START, END].concat()
                } else {
                    [HEAD, START].concat()
                };
                head(&mut peer, &response).await;
                peer
            });
            let mut stream = drive_sse_with_client(
                client,
                Default::default(),
                deadline_turn(&budget),
                "first",
                || async { Ok(request()) },
            );
            assert!(matches!(
                stream.next().await,
                Some(AssistantEvent::Start { .. })
            ));
            let _peer = server.await.unwrap();
            drop(stream);
            let record = &budget.history()[0];
            assert_eq!(record.cancelled, !complete);
            assert!(record.elapsed.is_some());
            assert!(record.first_output_after.is_none());
            assert_eq!(
                record.delivery,
                if complete {
                    Delivery::Completed
                } else {
                    Delivery::Accepted
                }
            );
            assert_eq!(budget.retry(Class::Retryable, 0.0), None);
        });
    }
}

#[test]
fn a_slow_error_body_spends_the_wait_from_receipt_of_the_hint() {
    block_on(async {
        let (client, mut peers) = pool(http::Limits::default());
        let started = Instant::now();
        let budget = AttemptBudget::default()
            .with_deadline(started + Duration::from_secs(6));
        let server = tokio::spawn(async move {
            let (_, mut peer) = peers.recv().await.unwrap();
            head(&mut peer,b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 4\r\nRetry-After-Ms: 5000\r\nConnection: close\r\nContent-Length: 2\r\nContent-Type: application/json\r\n\r\n").await;
            sleep(Duration::from_secs(3)).await;
            peer.write_all(b"{}").await.unwrap();
            drop(peer);
            let (_, mut peer) = peers.recv().await.unwrap();
            assert!(started.elapsed() >= Duration::from_secs(5));
            head(&mut peer, HEAD).await;
            peer.write_all(END).await.unwrap();
        });
        let send = || {
            drive_sse_with_client(
                client.clone(),
                Default::default(),
                deadline_turn(&budget),
                "test",
                || async { Ok(request()) },
            )
        };
        let events = send().collect::<Vec<_>>().await;
        assert!(
            matches!(
                events.last(),
                Some(AssistantEvent::Error {
                    class: Class::Retryable,
                    ..
                })
            ),
            "{events:?}"
        );
        assert_eq!(
            budget.history()[0].retry_after,
            Some(Duration::from_secs(5))
        );
        let delay = budget
            .retry(Class::Retryable, 0.)
            .expect("two seconds of the five remain");
        let ready = Instant::now() + delay;
        assert_eq!(ready, started + Duration::from_secs(5));
        let early = drive_sse_with_client(
            client.clone(),
            Default::default(),
            deadline_turn(&budget),
            "early",
            || async { panic!("prepared an early retry") },
        );
        assert!(
            matches!(early.collect::<Vec<_>>().await.last(),Some(AssistantEvent::Error{class:Class::Fatal,message,..}) if message.contains("backoff"))
        );
        assert_eq!(budget.retry(Class::Retryable, 0.), None);
        assert_eq!(budget.number(), 2);
        tokio::time::sleep_until(ready).await;
        let events = send().collect::<Vec<_>>().await;
        assert!(
            matches!(events.last(), Some(AssistantEvent::Done { .. })),
            "{events:?}"
        );
        server.await.unwrap();
    });
}

#[test]
fn one_hundred_simultaneous_refusals_share_a_retry_limit() {
    use futures_util::future::join_all;
    block_on(async {
        let (client, mut peers) = pool(http::Limits::default());
        let budgets = (0..100)
            .map(|_| AttemptBudget::default())
            .collect::<Vec<_>>();
        let send = |budget: &AttemptBudget| {
            drive_sse_with_client(
                client.clone(),
                Default::default(),
                deadline_turn(budget),
                "busy",
                || async {
                    Ok(Request::post_json(
                        Url::parse("https://example.test/turn").unwrap(),
                        &serde_json::json!({"model":"m"}),
                    ))
                },
            )
            .collect::<Vec<_>>()
        };
        let mut serve = async |count: usize, reply: &[u8]| {
            for _ in 0..count {
                let (_, mut peer) = peers.recv().await.unwrap();
                let mut wire = Vec::new();
                while !wire.ends_with(b"\r\n\r\n{\"model\":\"m\"}") {
                    assert!(
                        wire.len() < 1024
                            && peer.read_buf(&mut wire).await.unwrap() > 0
                    );
                }
                assert!(wire.starts_with(b"POST /turn "));
                peer.write_all(reply).await.unwrap();
            }
        };
        let busy=b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
        let (responses, ()) =
            tokio::join!(join_all(budgets.iter().map(send)), serve(100, busy));
        assert!(responses.iter().all(|r| matches!(
            r.last(),
            Some(AssistantEvent::Error {
                class: Class::Retryable,
                ..
            })
        )));
        let retry = budgets
            .iter()
            .filter(|b| b.retry(Class::Retryable, 0.).is_some())
            .collect::<Vec<_>>();
        assert_eq!(retry.len(), 16);
        assert_eq!(
            budgets
                .iter()
                .filter(|b| b.history()[0].retry_limited)
                .count(),
            84
        );
        for b in &budgets {
            let first = &b.history()[0];
            assert_eq!(first.status, Some(429));
            assert_eq!(first.class, Some(Class::Retryable));
            assert_eq!(first.delivery, Delivery::Rejected);
            assert_eq!(first.retry_limited, b.number() == 1);
        }
        let reply = [HEAD, END].concat();
        let (responses, ()) = tokio::join!(
            join_all(retry.into_iter().map(send)),
            serve(16, &reply)
        );
        assert!(
            responses
                .iter()
                .all(|r| matches!(r.last(), Some(AssistantEvent::Done { .. })))
        );
        assert!(peers.try_recv().is_err());
    });
}

#[test]
fn one_shot_and_pooled_requests_reject_ambiguous_headers_before_dial() {
    // Count construction of the dial future itself. An eager adapter
    // could already start work before its first poll.
    #[derive(Clone, Default)]
    struct Probe(std::sync::Arc<std::sync::atomic::AtomicUsize>);
    impl Dialer for Probe {
        type Stream = DuplexStream;
        fn dial(
            &self,
            _: &Url,
        ) -> impl Future<Output = io::Result<Self::Stream>> + Send {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            std::future::ready(Err(io::ErrorKind::ConnectionRefused.into()))
        }
    }
    block_on(async {
        let probe = Probe::default();
        let pooled = http::Client::new(probe.clone(), Default::default());
        let once = http::Client::new(
            probe.clone(),
            http::Limits {
                max_idle_per_host: 0,
                ..Default::default()
            },
        );
        for invalid in [
            request().header("hOsT", "elsewhere.test"),
            request().header("CONNECTION", "close"),
            request().header("Content-Length", "0"),
            request().header("transfer-encoding", "chunked"),
            request()
                .bearer("first")
                .header("AUTHORIZATION", "Bearer second"),
            Request::get(
                Url::parse("https://user:secret@example.test/stream").unwrap(),
            ),
        ] {
            for error in [
                http::open(&probe, &invalid).await.unwrap_err(),
                once.open(invalid.clone()).await.unwrap_err(),
                pooled.open(invalid).await.unwrap_err(),
            ] {
                assert_eq!(error.kind(), io::ErrorKind::InvalidData);
                assert!(!error.to_string().contains("secret"));
            }
        }
        assert_eq!(probe.0.load(std::sync::atomic::Ordering::SeqCst), 0);
        for error in [
            http::open(&probe, &request()).await.unwrap_err(),
            once.open(request()).await.unwrap_err(),
            pooled.open(request()).await.unwrap_err(),
        ] {
            assert_eq!(error.kind(), io::ErrorKind::ConnectionRefused);
        }
        assert_eq!(probe.0.load(std::sync::atomic::Ordering::SeqCst), 3);
    });
}

struct BatchParser(Vec<AssistantEvent>);
impl heiko_ai::sse::SseParser for BatchParser {
    fn push(&mut self, _: &[u8]) -> Vec<AssistantEvent> {
        std::mem::take(&mut self.0)
    }
    fn finish(&mut self) -> Vec<AssistantEvent> {
        self.push(&[])
    }
    fn finish_with_error(&mut self, _: &str) -> Vec<AssistantEvent> {
        self.finish()
    }
}

/// An extension parser can return a whole read at once. No trailing
/// event may rewrite the bill, delivery evidence, or right to retry.
#[test]
fn the_first_terminal_owns_the_entire_http_attempt() {
    use heiko_ai::{
        event::{Accumulator, DoneReason, ErrorReason},
        message::Usage,
    };

    let start = AssistantEvent::Start {
        model: "adapter".into(),
        timestamp: 0,
        response_id: None,
    };
    let done = AssistantEvent::Done {
        reason: DoneReason::Stop,
        response_id: None,
        usage: Usage {
            input: 19,
            ..Usage::default()
        },
    };
    let error = AssistantEvent::Error {
        class: Class::Retryable,
        message: "busy".into(),
        reason: ErrorReason::Error,
        usage: Usage::default(),
    };
    for complete in [true, false] {
        let (first, late, expected) = if complete {
            (&done, &error, Delivery::Completed)
        } else {
            (&error, &done, Delivery::Rejected)
        };
        let parser =
            || BatchParser(vec![start.clone(), first.clone(), late.clone()]);
        let turn = || SseTurn::new("adapter", 0, parser(), classify_http_error);
        block_on(async {
            let (client, mut server) = tokio::io::duplex(4096);
            let budget = AttemptBudget::default();
            let stream = drive_sse_turn(
                Pipe(Mutex::new(Some(client))),
                Default::default(),
                turn().with_budget(&budget),
                "test",
                || async { Ok(request()) },
            );
            let (events, ()) =
                tokio::join!(stream.collect::<Vec<_>>(), async {
                    head(&mut server, HEAD).await;
                    server.write_all(b"data: event\n\n").await.unwrap();
                    server.shutdown().await.unwrap();
                });
            budget.wait_for_idle().await;
            assert_eq!(budget.history()[0].delivery, expected);
            assert_eq!(budget.retry(Class::Retryable, 0.).is_some(), !complete);
            for events in
                [events, turn().eof(), turn().transport_error("late reset")]
            {
                assert_eq!(events, [start.clone(), first.clone()]);
                let mut answer = Accumulator::new();
                for event in events {
                    answer.push(event).unwrap();
                }
                assert_eq!(
                    answer.finish().unwrap().usage.input,
                    if complete { 19 } else { 0 }
                );
            }
        });
    }
}

#[test]
fn a_broken_extension_parser_publishes_only_the_valid_prefix_and_a_fatal_error()
{
    use heiko_ai::{
        event::{Accumulator, AssistantEvent::*, DoneReason},
        message::{StopReason, Usage},
    };
    let start = Start {
        model: "m".into(),
        timestamp: 1,
        response_id: None,
    };
    let text = TextStart { index: 0 };
    let delta = TextDelta {
        index: 0,
        delta: "partial".into(),
    };
    let done = Done {
        reason: DoneReason::Stop,
        usage: Usage {
            input: 9,
            ..Usage::default()
        },
        response_id: None,
    };
    for (events, kept, charged) in [
        (vec![], "", 0),
        (vec![done.clone()], "", 9),
        (vec![start.clone(), start.clone(), done.clone()], "", 0),
        (vec![start.clone(), delta.clone()], "", 0),
        (
            vec![start.clone(), text.clone(), delta.clone()],
            "partial",
            0,
        ),
        (vec![start, text, delta, done], "partial", 9),
    ] {
        for close in [false, true] {
            let mut turn = SseTurn::new(
                "m",
                1,
                BatchParser(events.clone()),
                classify_http_error,
            );
            let mut out = if close {
                turn.transport_error("reset")
            } else {
                turn.chunk(b"x")
            };
            out.extend(turn.eof());
            assert!(turn.is_finished());
            assert!(turn.chunk(b"late").is_empty());
            assert!(matches!(
                out.last(),
                Some(Error {
                    class: Class::Fatal,
                    ..
                })
            ));
            let mut answer = Accumulator::new();
            for event in out {
                answer.push(event).unwrap();
            }
            let message = answer.finish().unwrap();
            assert_eq!(message.text(), kept);
            assert_eq!(message.stop_reason, StopReason::Error);
            assert_eq!(message.usage.input, charged);
        }
    }
}
