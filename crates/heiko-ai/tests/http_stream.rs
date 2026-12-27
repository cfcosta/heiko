//! Drive real HTTP framing and inference parsing with a paused clock.

use std::{io, sync::Mutex, time::Duration};

use futures_util::StreamExt;
use heiko_ai::{
    event::AssistantEvent,
    http::{self, Dialer, Request},
    llm::EventStream,
    openrouter::{SseResponsesParser, classify_http_error},
    retry::Class,
    sse::{SseLimits, SseTurn, drive_sse_turn},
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
