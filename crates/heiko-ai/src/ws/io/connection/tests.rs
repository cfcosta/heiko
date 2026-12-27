//! Failure boundaries with a real WebSocket codec and no wall-clock sleeps.
use std::sync::Mutex;

use heiko_testing::block_on;
use tokio::{
    io::{DuplexStream, duplex},
    time::Instant,
};
use tokio_tungstenite::{
    accept_async,
    tungstenite::client::IntoClientRequest as _,
};

use super::*;

struct Local(Mutex<Option<DuplexStream>>);

impl Connector for Local {
    type Stream = DuplexStream;

    async fn connect(&self) -> io::Result<(DuplexStream, http::Request<()>)> {
        let stream = self.0.lock().unwrap().take();
        let Some(stream) = stream else {
            return std::future::pending().await;
        };
        Ok((
            stream,
            "ws://local/responses".into_client_request().unwrap(),
        ))
    }
}

fn local(stream: Option<DuplexStream>) -> Arc<Local> {
    Arc::new(Local(Mutex::new(stream)))
}

fn limits() -> SocketLimits {
    SocketLimits {
        max_connecting: 1,
        connect_timeout: Duration::from_secs(7),
        upgrade_timeout: Duration::from_secs(3),
        close_timeout: Duration::from_millis(250),
        write_timeout: Duration::from_secs(5),
        max_message_bytes: 512,
        max_request_bytes: 16 * 1024,
    }
}

async fn closed(
    events: &mut mpsc::Receiver<ConnectionEvent>,
    id: ConnectionId,
) -> Option<SocketError> {
    let event = timeout(Duration::from_secs(10), events.recv())
        .await
        .expect("closed within the phase limit");
    let Some(ConnectionEvent::Closed {
        connection,
        refusal: None,
        error,
        ..
    }) = event
    else {
        panic!("expected one close, got {event:?}")
    };
    assert_eq!(connection, id);
    error
}

#[test]
fn stalled_dials_and_upgrades_use_separate_clocks() {
    block_on(async {
        let sockets = Sockets::new(limits());
        for (error, bound) in [
            (SocketError::ConnectTimeout, limits().connect_timeout),
            (SocketError::UpgradeTimeout, limits().upgrade_timeout),
        ] {
            let (tx, mut rx) = mpsc::channel(1);
            let (client, _silent_server) = duplex(1024);
            let dial =
                local((error == SocketError::UpgradeTimeout).then_some(client));
            let start = Instant::now();
            let _handle = sockets.spawn(0, dial, tx);
            assert_eq!(closed(&mut rx, 0).await, Some(error));
            assert!(
                start.elapsed() >= bound
                    && start.elapsed() <= bound + Duration::from_millis(1)
            );
            assert!(rx.recv().await.is_none());
        }
    });
}

#[test]
fn a_cancelled_dial_frees_its_slot_and_never_sends_its_queue() {
    block_on(async {
        let sockets = Sockets::new(limits());
        let (tx, mut rx) = mpsc::channel(4);
        let first = sockets.spawn(0, local(None), tx.clone());
        for _ in 0..8 {
            assert!(first.send(serde_json::json!({"type":"response.create"})));
        }
        assert!(!first.send(Value::Null));
        tokio::task::yield_now().await;
        let (client, server) = duplex(1024);
        let _second = sockets.spawn(1, local(Some(client)), tx);
        tokio::task::yield_now().await;
        assert_eq!(sockets.connecting.available_permits(), 0);
        let start = Instant::now();
        drop(first);
        assert_eq!(closed(&mut rx, 0).await, None);
        let _peer = accept_async(server).await.unwrap();
        assert_eq!(
            rx.recv().await,
            Some(ConnectionEvent::Opened { connection: 1 })
        );
        assert_eq!(start.elapsed(), Duration::ZERO);
    });
}

#[test]
fn a_bad_message_precludes_a_later_success() {
    block_on(async {
        for (bad, expected) in [
            (Message::text("{"), SocketError::InvalidFrame),
            (Message::text("[]"), SocketError::InvalidFrame),
            (Message::text("{}"), SocketError::InvalidFrame),
            (
                Message::text(
                    r#"{"type":"error","\u0074ype":"response.completed"}"#,
                ),
                SocketError::InvalidFrame,
            ),
            (Message::binary(vec![0; 8]), SocketError::InvalidFrame),
            (Message::text("x".repeat(513)), SocketError::MessageTooLarge),
        ] {
            let (tx, mut rx) = mpsc::channel(4);
            let (client, server) = duplex(2048);
            let _handle =
                Sockets::new(limits()).spawn(42, local(Some(client)), tx);
            let mut peer = accept_async(server).await.unwrap();
            assert_eq!(
                rx.recv().await,
                Some(ConnectionEvent::Opened { connection: 42 })
            );
            peer.send(bad).await.unwrap();
            let _ = peer
                .send(Message::text(r#"{"type":"response.completed"}"#))
                .await;
            assert_eq!(closed(&mut rx, 42).await, Some(expected));
            assert!(rx.recv().await.is_none());
        }
    });
}

#[test]
fn blocked_writes_and_shutdown_are_bounded() {
    block_on(async {
        for cancel in [true, false] {
            let (tx, mut rx) = mpsc::channel(4);
            let (client, server) = duplex(1024);
            let handle =
                Sockets::new(limits()).spawn(8, local(Some(client)), tx);
            let _peer = accept_async(server).await.unwrap();
            assert_eq!(
                rx.recv().await,
                Some(ConnectionEvent::Opened { connection: 8 })
            );
            let start = Instant::now();
            assert!(handle.send(Value::String("x".repeat(8192))));
            tokio::task::yield_now().await;
            if cancel {
                drop(handle);
                assert_eq!(closed(&mut rx, 8).await, None);
                assert!(
                    start.elapsed()
                        <= limits().close_timeout + Duration::from_millis(1)
                );
            } else {
                assert_eq!(
                    closed(&mut rx, 8).await,
                    Some(SocketError::WriteTimeout)
                );
                assert!(
                    start.elapsed()
                        <= limits().write_timeout + Duration::from_millis(1)
                );
            }
        }
    });
}

#[test]
fn refused_upgrades_preserve_the_longest_retry_hint() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    block_on(async {
        let (tx, mut rx) = mpsc::channel(2);
        let (client, mut server) = duplex(1024);
        let _handle = Sockets::new(limits()).spawn(1, local(Some(client)), tx);
        let mut request = [0u8; 1024];
        let n = server.read(&mut request).await.unwrap();
        assert!(request[..n].starts_with(b"GET /responses"));
        server.write_all(b"HTTP/1.1 503 Service Unavailable\r\nRetry-After: 4\r\nRetry-After-Ms: 120\r\nX-Request-Id: busy\r\nContent-Length: 0\r\n\r\n").await.unwrap();
        let Some(ConnectionEvent::Closed {
            refusal: Some(refusal),
            retry_after,
            ..
        }) = rx.recv().await
        else {
            panic!("refusal lost")
        };
        assert_eq!(retry_after, Some(Duration::from_secs(4)));
        assert_eq!(refusal.request_id.as_deref(), Some("busy"));
        assert_eq!(refusal.status, Some(503));
    });
}

#[test]
fn local_validation_errors_end_the_attempt_without_exposing_secrets() {
    for kind in [
        io::ErrorKind::InvalidInput,
        io::ErrorKind::InvalidData,
        io::ErrorKind::Unsupported,
        io::ErrorKind::PermissionDenied,
    ] {
        let refusal = connect_refusal(&io::Error::new(kind, "secret material"))
            .expect("invalid URL, credential or TLS data is permanent");
        assert_eq!(refusal.class(), crate::retry::Class::Fatal);
        assert!(!format!("{refusal:?}").contains("secret material"));
    }
    for kind in [io::ErrorKind::ConnectionRefused, io::ErrorKind::TimedOut] {
        assert_eq!(connect_refusal(&io::Error::from(kind)), None);
    }
}

#[test]
fn upgrades_need_explicit_evidence_and_an_empty_error_body() {
    let mut method = http::Response::builder()
        .status(405)
        .header("allow", "OPTIONS, POST")
        .header("content-length", "0")
        .body(None)
        .unwrap();
    let mut version = http::Response::builder()
        .status(426)
        .header("upgrade", "WebSocket")
        .header("sec-websocket-version", "8, 12")
        .header("content-length", "0")
        .body(None)
        .unwrap();
    for positive in [&method, &version] {
        assert!(unsupported_upgrade(positive));
        for status in [200, 302, 400, 401, 403, 404, 408, 429, 500, 502, 503] {
            let mut other = positive.clone();
            *other.status_mut() = http::StatusCode::from_u16(status).unwrap();
            assert!(!unsupported_upgrade(&other));
        }
        for (name, value) in [
            ("transfer-encoding", "chunked"),
            ("location", "https://elsewhere"),
            ("retry-after", "0"),
            ("retry-after-ms", "invalid"),
            ("www-authenticate", "Bearer"),
            ("proxy-authenticate", "Basic"),
            ("content-length", "0"),
        ] {
            let mut conflict = positive.clone();
            conflict.headers_mut().append(
                http::HeaderName::from_static(name),
                value.parse().unwrap(),
            );
            assert!(!unsupported_upgrade(&conflict), "{name}");
        }
        let mut conflict = positive.clone();
        *conflict.body_mut() = Some(b"denied".to_vec());
        assert!(!unsupported_upgrade(&conflict));
        *conflict.body_mut() = None;
        conflict.headers_mut().remove("content-length");
        assert!(!unsupported_upgrade(&conflict));
        conflict
            .headers_mut()
            .insert("content-length", "42".parse().unwrap());
        assert!(!unsupported_upgrade(&conflict));
    }
    for allow in ["", "GET, POST", "OPTIONS", "post", "POST, junk"] {
        method.headers_mut().insert("allow", allow.parse().unwrap());
        assert!(!unsupported_upgrade(&method));
    }
    for versions in ["8, 13", "13", "13, 14", "x", "", "1, 258"] {
        version
            .headers_mut()
            .insert("sec-websocket-version", versions.parse().unwrap());
        assert!(!unsupported_upgrade(&version));
    }
}

#[test]
fn reserving_a_lane_defers_the_upgrade_until_the_attempt_can_record_it() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use crate::{
        event::AssistantEvent,
        retry::{AttemptBudget, Delivery},
        ws::{
            io::driver::Transport,
            proto::pool::{Affinity, Limits},
        },
    };
    struct Stamped(Local);
    impl Connector for Stamped {
        type Stream = DuplexStream;
        async fn connect(
            &self,
        ) -> io::Result<(DuplexStream, http::Request<()>)> {
            let (stream, mut request) = self.0.connect().await?;
            request.extensions_mut().insert(UpgradeGeneration(27));
            Ok((stream, request))
        }
    }
    block_on(async {
        let (client, mut server) = duplex(2048);
        let transport = Transport::start(
            Stamped(Local(Mutex::new(Some(client)))),
            Limits::default(),
        );
        let lane = transport.reserve_lane(Affinity::default()).await.unwrap();
        assert_eq!(transport.stats().await.unwrap().connections_opened, 0);
        let budget = AttemptBudget::default();
        let mut response =
            lane.request_with(Body::default(), "m".into(), 1, &budget);
        let mut buf = [0; 1024];
        let n = server.read(&mut buf).await.unwrap();
        assert!(buf[..n].starts_with(b"GET "));
        assert!(buf[..n].ends_with(b"\r\n\r\n"));
        server.write_all(b"HTTP/1.1 405 Method Not Allowed\r\nAllow: POST\r\nContent-Length: 0\r\n\r\n").await.unwrap();
        assert!(matches!(
            response.next().await,
            Some(AssistantEvent::Start {
                response_id: None,
                ..
            })
        ));
        assert!(matches!(
            response.next().await,
            Some(AssistantEvent::Error { .. })
        ));
        assert!(response.next().await.is_none());
        let attempts = budget.history();
        assert_eq!(attempts.len(), 1);
        assert_eq!(attempts[0].status, Some(405));
        assert_eq!(attempts[0].delivery, Delivery::Rejected);
        assert_eq!(attempts[0].upgrade_generation, Some(27));
        assert_eq!(transport.stats().await.unwrap().connections_opened, 1);
        assert_eq!(server.read(&mut buf).await.unwrap(), 0);
    });
}

#[test]
fn an_expired_queued_write_never_reaches_a_late_upgrade() {
    block_on(async {
        let (client, server) = duplex(1024);
        let (tx, mut events) = mpsc::channel(4);
        let handle = Sockets::new(limits()).spawn(1, local(Some(client)), tx);
        let deadline = Instant::now() + Duration::from_millis(400);
        assert!(handle.send_until(
            Outgoing::Json(serde_json::json!({"type":"response.create"})),
            Some(deadline)
        ));
        tokio::time::sleep_until(deadline).await;
        let mut peer = accept_async(server).await.unwrap();
        assert_eq!(
            events.recv().await,
            Some(ConnectionEvent::Opened { connection: 1 })
        );
        assert_eq!(closed(&mut events, 1).await, Some(SocketError::Deadline));
        assert!(!matches!(peer.next().await, Some(Ok(Message::Text(_)))));
    })
}

#[test]
fn cancelled_writes_cannot_be_flushed_by_the_close_handshake() {
    block_on(async {
        for deadline in [true, false] {
            let (tx, mut events) = mpsc::channel(4);
            let (client, server) = duplex(1024);
            let handle =
                Sockets::new(limits()).spawn(1, local(Some(client)), tx);
            let mut peer = accept_async(server).await.unwrap();
            assert_eq!(
                events.recv().await,
                Some(ConnectionEvent::Opened { connection: 1 })
            );
            let start = Instant::now();
            let at = start + Duration::from_millis(150);
            assert!(handle.send_until(
                Outgoing::Json(Value::String("x".repeat(8192))),
                deadline.then_some(at)
            ));
            tokio::time::sleep(Duration::from_millis(50)).await;
            if deadline {
                assert_eq!(
                    closed(&mut events, 1).await,
                    Some(SocketError::Deadline)
                );
                assert!(
                    start.elapsed().abs_diff(Duration::from_millis(150))
                        < Duration::from_millis(5)
                );
            } else {
                drop(handle);
            }
            assert!(!matches!(peer.next().await, Some(Ok(Message::Text(_)))));
        }
    });
}

#[test]
fn the_request_limit_applies_to_escaped_frames_before_the_first_write() {
    block_on(async {
        let body = Body::new(
            Default::default(),
            vec![Arc::new(serde_json::json!({"text":"\0".repeat(100)}))],
        );
        let expected = body.to_frame();
        assert!(expected.len() > 600);
        for exact in [false, true] {
            let max_request_bytes = expected.len() - usize::from(!exact);
            let (client, server) = duplex(2048);
            let (tx, mut events) = mpsc::channel(4);
            let handle = Sockets::new(SocketLimits {
                max_request_bytes,
                ..limits()
            })
            .spawn(1, local(Some(client)), tx);
            assert!(handle.send(Outgoing::Request(body.clone())));
            let mut peer = accept_async(server).await.unwrap();
            assert_eq!(
                events.recv().await,
                Some(ConnectionEvent::Opened { connection: 1 })
            );
            if exact {
                assert_eq!(
                    peer.next()
                        .await
                        .unwrap()
                        .unwrap()
                        .into_text()
                        .unwrap()
                        .as_str(),
                    expected
                );
            } else {
                assert_eq!(
                    closed(&mut events, 1).await,
                    Some(SocketError::RequestTooLarge)
                );
                assert!(!matches!(
                    peer.next().await,
                    Some(Ok(Message::Text(_)))
                ));
            }
        }
    });
}

#[test]
fn attempts_distinguish_invalid_upgrades_from_dropped_handshakes() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use crate::{
        event::AssistantEvent,
        retry::{AttemptBudget, Class, Delivery, Recovery},
        ws::io::driver::Transport,
    };

    block_on(async {
        for (reply, expected) in [
            (None, Recovery::RetryLater),
            (Some(""), Recovery::RetryLater),
            (
                Some(
                    "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: invalid-secret\r\n\r\n",
                ),
                Recovery::FixClient,
            ),
        ] {
            let (client, mut server) = duplex(2048);
            let transport = Transport::start_with_sockets(
                Local(Mutex::new(Some(client))),
                Default::default(),
                limits(),
            );
            let lane =
                transport.reserve_lane(Default::default()).await.unwrap();
            let budget = AttemptBudget::default();
            let mut response =
                lane.request_with(Body::default(), "m".into(), 1, &budget);
            let mut buf = [0; 1024];
            let n = server.read(&mut buf).await.unwrap();
            assert!(buf[..n].starts_with(b"GET "));
            assert!(buf[..n].ends_with(b"\r\n\r\n"));
            if let Some(s) = reply {
                server.write_all(s.as_bytes()).await.unwrap();
                server.shutdown().await.unwrap();
            }
            assert!(matches!(
                response.next().await,
                Some(AssistantEvent::Start { .. })
            ));
            let Some(AssistantEvent::Error { class, message, .. }) =
                response.next().await
            else {
                panic!("missing refusal")
            };
            assert_eq!(class, expected.class());
            assert!(!message.contains("invalid-secret"));
            assert!(response.next().await.is_none());
            assert_eq!(server.read(&mut buf).await.unwrap(), 0);
            let attempts = budget.history();
            assert_eq!(attempts.len(), 1);
            assert_eq!(attempts[0].delivery, Delivery::Rejected);
            assert_eq!(attempts[0].recovery, Some(expected));
            assert_eq!(attempts[0].upgrade_generation, None);
            assert_eq!(
                budget.retry(Class::Retryable, 0.).is_some(),
                expected == Recovery::RetryLater
            );
        }
    });
}

#[test]
fn attempts_reject_local_encoding_failures_before_dispatch() {
    use crate::{
        event::AssistantEvent,
        retry::{AttemptBudget, Class, Delivery},
        ws::io::driver::Transport,
    };
    block_on(async {
        let (client, server) = duplex(2048);
        let transport = Transport::start_with_sockets(
            Local(Mutex::new(Some(client))),
            Default::default(),
            SocketLimits {
                max_request_bytes: 1,
                ..limits()
            },
        );
        let lane = transport.reserve_lane(Default::default()).await.unwrap();
        let budget = AttemptBudget::default();
        let mut response =
            lane.request_with(Body::default(), "m".into(), 1, &budget);
        let mut peer = accept_async(server).await.unwrap();
        assert!(matches!(
            response.next().await,
            Some(AssistantEvent::Start { .. })
        ));
        assert!(matches!(
            response.next().await,
            Some(AssistantEvent::Error {
                class: Class::Fatal,
                ..
            })
        ));
        assert!(response.next().await.is_none());
        assert!(!matches!(peer.next().await, Some(Ok(Message::Text(_)))));
        assert_eq!(budget.history()[0].delivery, Delivery::Rejected);
        assert!(budget.retry(Class::Retryable, 0.).is_none());
    });
}

#[test]
fn a_socket_cannot_consume_a_retry_reservation_before_its_time() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use crate::{
        event::AssistantEvent,
        retry::{AttemptBudget, Class},
        ws::io::driver::Transport,
    };
    block_on(async {
        let (client, mut server) = duplex(2048);
        let transport = Transport::start_with_sockets(
            Local(Mutex::new(Some(client))),
            Default::default(),
            limits(),
        );
        let lane = transport.reserve_lane(Default::default()).await.unwrap();
        let budget = AttemptBudget::default();
        let send =
            || lane.request_with(Body::default(), "m".into(), 1, &budget);
        let mut first = send();
        let mut buf = [0; 1024];
        let n = server.read(&mut buf).await.unwrap();
        assert!(buf[..n].starts_with(b"GET "));
        server.write_all(b"HTTP/1.1 503 Service Unavailable\r\nRetry-After: 10\r\nContent-Length: 0\r\n\r\n").await.unwrap();
        assert!(matches!(
            first.next().await,
            Some(AssistantEvent::Start { .. })
        ));
        assert!(matches!(
            first.next().await,
            Some(AssistantEvent::Error {
                class: Class::Retryable,
                ..
            })
        ));
        let ready = budget.history()[0].retry_at.unwrap();
        tokio::time::sleep(Duration::from_secs(6)).await;
        assert_eq!(
            budget.retry(Class::Retryable, 0.),
            Some(ready - Instant::now())
        );
        let mut early = send();
        assert!(matches!(
            early.next().await,
            Some(AssistantEvent::Start { .. })
        ));
        assert!(
            matches!(early.next().await,Some(AssistantEvent::Error{message,..}) if message.contains("backoff"))
        );
        assert_eq!(transport.stats().await.unwrap().connections_opened, 1);
        assert!(budget.history()[1].transport.is_none());
        tokio::time::sleep_until(ready).await;
        let mut second = send();
        assert!(matches!(
            second.next().await,
            Some(AssistantEvent::Start { .. })
        ));
        // The connector stalls on the next dial. Only the on-time
        // request may use the dial slot and hit this timeout.
        assert!(
            matches!(second.next().await,Some(AssistantEvent::Error{class:Class::Retryable,message,..}) if message.contains("timed out"))
        );
        assert_eq!(transport.stats().await.unwrap().connections_opened, 2);
    });
}
