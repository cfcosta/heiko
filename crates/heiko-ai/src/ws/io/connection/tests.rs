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
