//! Absolute deadlines include every network phase and pauses by the reader.

use super::*;

fn expect_deadline(
    events: &[AssistantEvent],
    budget: &AttemptBudget,
    delivery: Delivery,
) {
    assert!(
        matches!(events, [
        AssistantEvent::Start{..},AssistantEvent::Error{class:Class::Fatal,message,..}
    ] if message.contains("deadline")),
        "{events:?}"
    );
    let attempts = budget.history();
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].delivery, delivery);
    assert_eq!(attempts[0].class, Some(Class::Fatal));
    assert_eq!(budget.retry(Class::Retryable, 0.0), None);
}

#[test]
fn an_absolute_deadline_includes_admission_and_preparation() {
    for phase in ["expired", "queue", "credentials"] {
        block_on(async move {
            let (client, mut peers) = pool(http::Limits {
                max_active: 1,
                ..http::Limits::default()
            });
            let hold = if phase == "queue" {
                let (held, _) = tokio::join!(client.open(request()), async {
                    let (_, mut peer) = peers.recv().await.unwrap();
                    head(&mut peer, HEAD).await;
                });
                Some(held.unwrap())
            } else {
                None
            };
            let start = Instant::now();
            let limit = if phase == "expired" {
                Duration::ZERO
            } else {
                Duration::from_secs(2)
            };
            let budget = AttemptBudget::default().with_deadline(start + limit);
            let events = drive_sse_with_client(
                client,
                Default::default(),
                deadline_turn(&budget),
                "test",
                move || async move {
                    assert_eq!(phase, "credentials");
                    sleep(Duration::from_secs(6)).await;
                    panic!("the credential future was left running");
                },
            );
            let events = events.collect::<Vec<_>>().await;
            expect_deadline(&events, &budget, Delivery::Rejected);
            assert!(
                start.elapsed().abs_diff(limit) < Duration::from_millis(10)
            );
            if phase == "queue" {
                assert!(budget.history()[0].queued_for >= limit);
            }
            assert!(peers.try_recv().is_err());
            drop(hold);
        });
    }
}

#[test]
fn an_absolute_deadline_survives_http_phase_changes_and_caller_pauses() {
    for (phase, head_bytes, delivery) in [
        ("headers", b"".as_slice(), Delivery::Ambiguous),
        ("body", HEAD, Delivery::Ambiguous),
        ("progress", HEAD, Delivery::Accepted),
        ("paused", HEAD, Delivery::Accepted),
        (
            "rejection",
            b"HTTP/1.1 503 Busy\r\nContent-Length: 200\r\n\r\n".as_slice(),
            Delivery::Rejected,
        ),
    ] {
        block_on(async move {
            let (client, mut peers) = pool(http::Limits {
                max_active: 1,
                ..http::Limits::default()
            });
            let server = tokio::spawn(async move {
                let (_, mut peer) = peers.recv().await.unwrap();
                head(&mut peer, head_bytes).await;
                if delivery == Delivery::Accepted {
                    peer.write_all(START).await.unwrap();
                }
                let mut b = [0u8; 1];
                assert_eq!(
                    timeout(Duration::from_secs(10), peer.read(&mut b))
                        .await
                        .unwrap()
                        .unwrap(),
                    0
                );
                let (_, mut peer) = peers.recv().await.unwrap();
                head(&mut peer, b"HTTP/1.1 204 No Content\r\n\r\n").await;
            });
            let start = Instant::now();
            let budget = AttemptBudget::default()
                .with_deadline(start + Duration::from_secs(4));
            let mut stream = drive_sse_with_client(
                client.clone(),
                Default::default(),
                deadline_turn(&budget),
                "test",
                || async {
                    sleep(Duration::from_secs(2)).await;
                    Ok(request())
                },
            );
            let mut events = Vec::new();
            if phase == "paused" {
                events.push(stream.next().await.unwrap());
                sleep(Duration::from_secs(3)).await;
            }
            events.extend(stream.collect::<Vec<_>>().await);
            expect_deadline(&events, &budget, delivery);
            let seconds = if phase == "paused" { 5 } else { 4 };
            assert!(
                start.elapsed().abs_diff(Duration::from_secs(seconds))
                    < Duration::from_millis(10),
                "{phase}"
            );
            assert_eq!(client.open(request()).await.unwrap().status, 204);
            server.await.unwrap();
        });
    }
}

/// Retain the stream without polling it again. The next caller needs the
/// sole permit, even if the first reader was abandoned between polls.
#[test]
fn deadline_releases_idle_http_resources_without_another_poll() {
    for phase in ["paused", "preparing", "headers", "body", "rejection"] {
        block_on(async move {
            let (client, mut peers) = pool(http::Limits {
                max_active: 1,
                max_waiting: 0,
                ..Default::default()
            });
            let (expired, mut closed) = tokio::sync::oneshot::channel();
            let server = tokio::spawn(async move {
                if phase != "preparing" {
                    let (_, mut peer) = peers.recv().await.unwrap();
                    head(
                        &mut peer,
                        match phase {
                            "headers" => b"",
                            "rejection" => b"HTTP/1.1 503 Busy\r\nContent-Length: 9\r\n\r\n",
                            _ => HEAD,
                        },
                    )
                    .await;
                    if phase == "paused" {
                        peer.write_all(START).await.unwrap();
                    }
                    assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
                }
                expired.send(()).unwrap();
                let (_, mut peer) = peers.recv().await.unwrap();
                head(&mut peer, b"HTTP/1.1 204 No Content\r\n\r\n").await;
            });
            let at = Instant::now() + Duration::from_secs(3);
            let budget = AttemptBudget::default().with_deadline(at);
            let mut stream = drive_sse_with_client(
                client.clone(),
                Default::default(),
                deadline_turn(&budget),
                "test",
                move || async move {
                    if phase == "preparing" {
                        std::future::pending().await
                    } else {
                        Ok(request())
                    }
                },
            );
            let mut events = Vec::new();
            if phase == "paused" {
                events.push(stream.next().await.unwrap());
            } else {
                // Drive far enough to admit the request and wait for a
                // header, credential or the first SSE record.
                assert!(
                    timeout(Duration::from_secs(1), stream.next())
                        .await
                        .is_err()
                );
            }
            assert!(budget.wait_for_idle().now_or_never().is_none());
            assert_eq!(
                client.open(request()).await.unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            );
            tokio::time::sleep_until(at + Duration::from_millis(10)).await;
            assert!(
                budget.wait_for_idle().now_or_never().is_some(),
                "{phase} still busy"
            );
            assert_eq!(closed.try_recv(), Ok(()), "{phase} socket still open");
            assert_eq!(client.open(request()).await.unwrap().status, 204);
            server.await.unwrap();
            events.extend(stream.collect::<Vec<_>>().await);
            let delivery = match phase {
                "preparing" | "rejection" => Delivery::Rejected,
                "paused" => Delivery::Accepted,
                _ => Delivery::Ambiguous,
            };
            expect_deadline(&events, &budget, delivery);
            assert!(!budget.history()[0].cancelled);
        });
    }
}

#[test]
fn deadline_releases_the_only_queue_position_before_admission() {
    block_on(async {
        let (client, mut peers) = pool(http::Limits {
            max_active: 1,
            max_waiting: 1,
            ..Default::default()
        });
        let mut holder = drive_sse_with_client(
            client.clone(),
            Default::default(),
            deadline_turn(&AttemptBudget::default()),
            "test",
            || async { std::future::pending().await },
        );
        assert!(holder.next().now_or_never().is_none());
        let at = Instant::now() + Duration::from_secs(1);
        let budget = AttemptBudget::default().with_deadline(at);
        let mut stream = drive_sse_with_client(
            client.clone(),
            Default::default(),
            deadline_turn(&budget),
            "test",
            || async { panic!("a timed out waiter reached preparation") },
        );
        assert!(stream.next().now_or_never().is_none());
        assert_eq!(
            client.open(request()).await.unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        tokio::time::sleep_until(at + Duration::from_millis(10)).await;
        assert!(budget.wait_for_idle().now_or_never().is_some());
        let mut next = Box::pin(client.open(request()));
        assert!(next.as_mut().now_or_never().is_none());
        assert!(peers.try_recv().is_err());
        drop(holder);
        let (response, _) = tokio::join!(next, async {
            let (_, mut peer) = peers.recv().await.unwrap();
            head(&mut peer, b"HTTP/1.1 204 No Content\r\n\r\n").await;
        });
        assert_eq!(response.unwrap().status, 204);
        expect_deadline(
            &stream.collect::<Vec<_>>().await,
            &budget,
            Delivery::Rejected,
        );
    });
}

#[test]
fn expiry_keeps_decoded_fragments_and_never_overrides_a_terminal() {
    for completed in [false, true] {
        block_on(async move {
            let (client, mut peers) = pool(http::Limits::default());
            let server = tokio::spawn(async move {
                let (_, mut peer) = peers.recv().await.unwrap();
                let bytes = if completed {
                    [HEAD, START, TEXT, CLOSE, END].concat()
                } else {
                    [HEAD, START, TEXT].concat()
                };
                head(&mut peer, &bytes).await;
                peer
            });
            let at = Instant::now() + Duration::from_secs(2);
            let budget = AttemptBudget::default().with_deadline(at);
            let mut stream = drive_sse_with_client(
                client,
                Default::default(),
                deadline_turn(&budget),
                "test",
                || async { Ok(request()) },
            );
            assert!(matches!(
                stream.next().await,
                Some(AssistantEvent::Start { .. })
            ));
            let _peer = server.await.unwrap();
            let before = budget.history();
            assert!(before[0].first_output_after.is_some());
            assert_eq!(before[0].delivery == Delivery::Completed, completed);
            tokio::time::sleep_until(at + Duration::from_millis(10)).await;
            assert!(budget.wait_for_idle().now_or_never().is_some());
            let events = stream.collect::<Vec<_>>().await;
            let [
                AssistantEvent::TextStart { index: 0 },
                AssistantEvent::TextDelta { index: 0, delta },
                tail @ ..,
            ] = events.as_slice()
            else {
                panic!("{events:?}")
            };
            assert_eq!(delta, "hi");
            if completed {
                assert!(matches!(
                    tail,
                    [
                        AssistantEvent::TextEnd { .. },
                        AssistantEvent::Done { .. }
                    ]
                ));
                assert_eq!(budget.history(), before);
            } else {
                assert!(
                    matches!(tail, [AssistantEvent::Error { message, class: Class::Fatal, .. }] if message.contains("deadline"))
                );
                assert_eq!(budget.history()[0].delivery, Delivery::Accepted);
            }
        });
    }
}

#[test]
fn expiry_never_resumes_a_ready_credential_lookup() {
    block_on(async {
        let (client, mut peers) = pool(http::Limits::default());
        let at = Instant::now() + Duration::from_secs(1);
        let budget = AttemptBudget::default().with_deadline(at);
        let (ready, wait) = tokio::sync::oneshot::channel();
        let mut stream = drive_sse_with_client(
            client,
            Default::default(),
            deadline_turn(&budget),
            "test",
            || async {
                wait.await.unwrap();
                panic!("the timer polled credentials after the deadline");
            },
        );
        assert!(stream.next().now_or_never().is_none());
        ready.send(()).unwrap();
        // Make the operation ready but never poll its response. The
        // alarm must only drive the timeout branch of the existing race.
        tokio::time::sleep_until(at + Duration::from_millis(10)).await;
        assert!(budget.wait_for_idle().now_or_never().is_some());
        assert!(peers.try_recv().is_err());
        expect_deadline(
            &stream.collect::<Vec<_>>().await,
            &budget,
            Delivery::Rejected,
        );
    });
}
