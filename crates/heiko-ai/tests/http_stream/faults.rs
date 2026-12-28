//! Faults after a verified POST. A fresh connection, an extra stream
//! and an automatic retry are separate ways to duplicate that request.

use bytes::Bytes;
use futures_util::StreamExt;
use h2::{
    Reason,
    server::{Connection, SendResponse},
};
use heiko_ai::{
    event::AssistantEvent,
    http::{Client, Limits, Request},
    llm::EventStream,
    retry::{AttemptBudget, Class, Delivery},
    sse::drive_sse_with_client,
};
use heiko_testing::block_on;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream},
    time::Duration,
};

use super::{END, Peers, START, deadline_turn, pool};

fn post(
    client: &Client<Peers>,
    budget: &AttemptBudget,
    prompt: &'static str,
) -> EventStream {
    drive_sse_with_client(
        client.clone(),
        Default::default(),
        deadline_turn(budget),
        "test",
        move || async move {
            Ok(Request::post_json(
                url::Url::parse("https://example.test/stream").unwrap(),
                &serde_json::json!({"prompt":prompt}),
            ))
        },
    )
}

fn failed(budget: &AttemptBudget, events: &[AssistantEvent], phase: Delivery) {
    assert!(
        matches!(
            events,
            [
                AssistantEvent::Start { .. },
                AssistantEvent::Error {
                    class: Class::Fatal,
                    ..
                }
            ]
        ),
        "{events:?}"
    );
    let history = budget.history();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].delivery, phase);
    assert_eq!(history[0].class, Some(Class::Fatal));
    assert_eq!(budget.retry(Class::Retryable, 0.0), None);
}

type H2 = Connection<DuplexStream, Bytes>;

async fn read_post(conn: &mut H2, prompt: &str) -> SendResponse<Bytes> {
    let (mut req, response) = conn.accept().await.unwrap().unwrap();
    assert_eq!(req.method(), "POST");
    assert_eq!(req.uri().path(), "/stream");
    let mut body = Vec::new();
    loop {
        tokio::select! {
            next = conn.accept() => panic!("unexpected concurrent request: {next:?}"),
            chunk = req.body_mut().data() => {
                let Some(bytes) = chunk else {break};
                body.extend_from_slice(&bytes.unwrap());
            }
        }
    }
    assert_eq!(body, format!(r#"{{"prompt":"{prompt}"}}"#).as_bytes());
    response
}

fn respond(mut response: SendResponse<Bytes>) -> h2::SendStream<Bytes> {
    response
        .send_response(
            ::http::Response::builder()
                .header("content-type", "text/event-stream")
                .body(())
                .unwrap(),
            false,
        )
        .unwrap()
}

/// Flush frames by driving the connection until the client returns.
/// A hidden retry would arrive as an extra request here.
async fn flush<T>(conn: &mut H2, until: impl Future<Output = T>) -> T {
    tokio::select! {
        next = conn.accept() => panic!("unexpected HTTP/2 request or close: {next:?}"),
        result = until => result,
    }
}

fn h2_limits() -> Limits {
    Limits {
        prefer_http2: true,
        ..Limits::default()
    }
}

#[test]
fn a_stream_reset_cannot_replay_a_post_or_break_its_sibling() {
    for accepted in [false, true] {
        block_on(async move {
            let (client, mut peers) = pool(h2_limits());
            let budget = AttemptBudget::default();
            let mut interrupted = post(&client, &budget, "first");
            let first = tokio::spawn(async move {
                let event = interrupted.next().await.unwrap();
                (event, interrupted)
            });
            let (_, wire) = peers.recv().await.unwrap();
            let mut conn = h2::server::handshake(wire).await.unwrap();
            let mut response = read_post(&mut conn, "first").await;
            let sibling_budget = AttemptBudget::default();
            let sibling = tokio::spawn(
                post(&client, &sibling_budget, "sibling").collect::<Vec<_>>(),
            );
            let healthy = read_post(&mut conn, "sibling").await;
            let (start, tail) = if accepted {
                let mut send = respond(response);
                send.send_data(Bytes::from_static(START), false).unwrap();
                let pair = flush(&mut conn, first).await.unwrap();
                assert_eq!(budget.history()[0].delivery, Delivery::Accepted);
                send.send_reset(Reason::INTERNAL_ERROR);
                pair
            } else {
                response.send_reset(Reason::INTERNAL_ERROR);
                flush(&mut conn, first).await.unwrap()
            };
            respond(healthy)
                .send_data(Bytes::from_static(END), true)
                .unwrap();
            let (tail, done) = flush(&mut conn, async {
                tokio::join!(tail.collect::<Vec<_>>(), sibling)
            })
            .await;
            let events = std::iter::once(start).chain(tail).collect::<Vec<_>>();
            failed(
                &budget,
                &events,
                if accepted {
                    Delivery::Accepted
                } else {
                    Delivery::Ambiguous
                },
            );
            assert!(matches!(
                done.unwrap().last(),
                Some(AssistantEvent::Done { .. })
            ));
            assert_eq!(
                sibling_budget.history()[0].delivery,
                Delivery::Completed
            );
            assert!(peers.try_recv().is_err());
        });
    }
}

#[test]
fn goaway_after_dispatch_fails_only_that_turn_and_the_next_one_redials() {
    block_on(async {
        let (client, mut peers) = pool(h2_limits());
        let budget = AttemptBudget::default();
        let interrupted =
            tokio::spawn(post(&client, &budget, "first").collect::<Vec<_>>());
        let (_, wire) = peers.recv().await.unwrap();
        let mut conn = h2::server::handshake(wire).await.unwrap();
        let _response = read_post(&mut conn, "first").await;
        conn.abrupt_shutdown(Reason::INTERNAL_ERROR);
        assert!(conn.accept().await.is_none_or(|request| request.is_err()));
        failed(&budget, &interrupted.await.unwrap(), Delivery::Ambiguous);
        assert!(peers.try_recv().is_err());

        let next = AttemptBudget::default();
        let work =
            tokio::spawn(post(&client, &next, "other").collect::<Vec<_>>());
        let (_, wire) =
            tokio::time::timeout(Duration::from_secs(2), peers.recv())
                .await
                .unwrap()
                .unwrap();
        let mut fresh = h2::server::handshake(wire).await.unwrap();
        respond(read_post(&mut fresh, "other").await)
            .send_data(Bytes::from_static(END), true)
            .unwrap();
        let done = flush(&mut fresh, work).await.unwrap();
        assert!(matches!(done.last(), Some(AssistantEvent::Done { .. })));
        assert_eq!(next.history()[0].delivery, Delivery::Completed);
        assert!(peers.try_recv().is_err());
    });
}

async fn check_http1(socket: &mut DuplexStream, prompt: &str) {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(socket.read_u8().await.unwrap());
        assert!(head.len() < 4096);
    }
    let expected = format!(r#"{{"prompt":"{prompt}"}}"#);
    let head = String::from_utf8(head).unwrap();
    assert!(head.starts_with("POST /stream HTTP/1.1\r\n"));
    assert!(
        head.to_ascii_lowercase()
            .contains(&format!("content-length: {}\r\n", expected.len()))
    );
    let mut body = vec![0; expected.len()];
    socket.read_exact(&mut body).await.unwrap();
    assert_eq!(body, expected.as_bytes());
}

#[test]
fn silent_close_after_a_reused_http1_post_does_not_open_a_replacement() {
    block_on(async {
        let (client, mut peers) = pool(Limits::default());
        let warm = tokio::spawn(
            post(&client, &AttemptBudget::default(), "warm")
                .collect::<Vec<_>>(),
        );
        let (_, mut wire) = peers.recv().await.unwrap();
        check_http1(&mut wire, "warm").await;
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n",
            END.len()
        );
        wire.write_all(head.as_bytes()).await.unwrap();
        wire.write_all(END).await.unwrap();
        assert!(matches!(
            warm.await.unwrap().last(),
            Some(AssistantEvent::Done { .. })
        ));

        let budget = AttemptBudget::default();
        let task =
            tokio::spawn(post(&client, &budget, "first").collect::<Vec<_>>());
        tokio::time::timeout(
            Duration::from_secs(2),
            check_http1(&mut wire, "first"),
        )
        .await
        .unwrap();
        drop(wire);
        failed(&budget, &task.await.unwrap(), Delivery::Ambiguous);
        assert!(peers.try_recv().is_err());
    });
}

#[test]
fn production_tls_rejects_an_untrusted_loopback_certificate_before_dispatch() {
    use heiko_ai::http::Tls;

    use crate::common::https::Peer;

    heiko_testing::block_on_io(async {
        let peer = Peer::start(true, 4, "{}".into(), "ok".into()).await;
        let request =
            || Request::post_json(peer.url.clone(), &serde_json::json!({}));
        for (idle, h2) in [(0, false), (2, false), (2, true)] {
            let client = Client::new(
                Tls,
                Limits {
                    max_idle_per_host: idle,
                    prefer_http2: h2,
                    ..Default::default()
                },
            );
            let err = client.open(request()).await.unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidData, "{err:?}");
            let budget = AttemptBudget::default();
            let req = request().bearer("test-only");
            let events = drive_sse_with_client(
                client,
                Default::default(),
                deadline_turn(&budget),
                "test",
                || async move { Ok(req) },
            )
            .collect::<Vec<_>>()
            .await;
            failed(&budget, &events, Delivery::Rejected);
            assert_eq!(budget.history()[0].status, None);
            assert_eq!(peer.counts(), (0, 0, 0));
        }
        // Positive control on the same server, using its explicit test root.
        let trusted = Client::new(
            peer.tls.clone(),
            Limits {
                prefer_http2: true,
                ..Default::default()
            },
        );
        let mut response = trusted.open(request()).await.unwrap();
        assert_eq!(response.bytes().await.unwrap().unwrap(), "ok");
        assert_eq!(peer.counts(), (1, 1, 1));
        peer.shutdown().await;
    });
}
