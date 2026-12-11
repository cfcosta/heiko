//! Toolkit-free phone remote state machine ([`machine`]) and Tokio channel
//! driver ([`driver`]).

pub mod driver;
pub mod machine;

pub use self::{
    driver::{
        CREDENTIALS_FILE,
        Platform,
        RemoteChannels,
        RemoteEventsTx,
        RemoteHandle,
        drive,
        load,
        store,
        store_async,
    },
    machine::{
        DriverCommand,
        From,
        MachineEvent,
        MachineStep,
        PairedSession,
        PairingState,
        RemoteMachine,
        RemoteOut,
        SessionFailure,
        SessionState,
        TRIES,
        computer_of,
        decode_down,
        failure_message,
        persists_replica,
        reconnect_failure_message,
        retry_backoff,
        to_computer,
        updates,
    },
};

#[cfg(test)]
mod tests {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };

    use heiko_remote::{
        Credentials,
        DotContext,
        Fingerprint,
        ReplicaId,
        outbox::Outbox,
    };

    use super::{driver::OutboxWriter, *};
    use crate::{WorkspaceEvent, pairing::PairRequest};

    /// What a session the phone replaced says, as when it paired with
    /// another computer, is dropped: that it was revoked would forget the
    /// new pairing. So is what a pairing attempt it cancelled or replaced
    /// was about to say.
    #[test]
    fn news_from_a_session_or_pairing_gone_is_dropped() {
        let creds_a = Credentials {
            version: 1,
            host_id: ReplicaId::from_bytes([1; 16]),
            host: "desk-a".into(),
            address: "127.0.0.1:7443".parse().unwrap(),
            fingerprint: Fingerprint([1; 32]),
            device: "d".repeat(22),
            token: "t".repeat(43),
        };
        let creds_b = Credentials {
            host_id: ReplicaId::from_bytes([2; 16]),
            host: "desk-b".into(),
            ..creds_a.clone()
        };
        let (mut machine, _) = RemoteMachine::boot(
            "phone".into(),
            Some(creds_a),
            Outbox::with_replica(ReplicaId::from_bytes([9; 16])),
            None,
        );
        let old_session = From::Session(machine.session_gen());

        // Start a typed pairing attempt (`probe`), then replace it with a QR
        // scan, then cancel the scan.
        machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
            PairRequest::Typed {
                address: "127.0.0.1:7443".parse().unwrap(),
                secret: heiko_remote::PairingSecret::typed("K7QM-2XPA")
                    .unwrap(),
            },
        )));
        let probe = From::Pairing(machine.pairing_gen());
        machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
            PairRequest::Scan,
        )));
        let scan = From::Pairing(machine.pairing_gen());
        assert!(
            machine
                .handle(MachineEvent::ProbeFinished {
                    from: probe,
                    result: Ok(Fingerprint([7; 32])),
                })
                .is_empty(),
            "the replaced attempt"
        );
        machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
            PairRequest::Cancel,
        )));
        assert!(
            machine
                .handle(MachineEvent::ScanFinished {
                    from: scan,
                    result: Ok(None),
                })
                .is_empty(),
            "the cancelled attempt"
        );

        // Now complete pairing with `desk-b` (replacing `old_session`), and
        // confirm a late `Revoked` from `old_session` produces zero effects
        // and leaves `desk-b` paired.
        machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
            PairRequest::Typed {
                address: creds_b.address.clone(),
                secret: heiko_remote::PairingSecret::typed("K7QM-2XPA")
                    .unwrap(),
            },
        )));
        let p2 = From::Pairing(machine.pairing_gen());
        machine.handle(MachineEvent::ProbeFinished {
            from: p2,
            result: Ok(creds_b.fingerprint),
        });
        machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
            PairRequest::Trust(creds_b.fingerprint),
        )));
        let p3 = From::Pairing(machine.pairing_gen());
        machine.handle(MachineEvent::PairFinished {
            from: p3,
            result: Ok(PairedSession {
                credentials: creds_b.clone(),
                conn_id: 42,
                executed: DotContext::new(),
                store_error: None,
            }),
        });
        let stale = machine.handle(MachineEvent::SessionConnectFailed {
            from: old_session,
            failure: SessionFailure::Revoked,
        });
        assert!(stale.is_empty(), "the replaced session");
        assert_eq!(machine.credentials(), Some(&creds_b));
    }

    /// What a reader sees while the phone writes its credentials over and
    /// over is what a kill at that moment leaves: always whole.
    #[test]
    fn credentials_are_never_seen_half_written() {
        let dir = tempfile::tempdir().unwrap();
        let credentials = Credentials {
            version: 1,
            host_id: ReplicaId::from_bytes([3; 16]),
            host: "desk".into(),
            address: "127.0.0.1:7443".parse().unwrap(),
            fingerprint: Fingerprint([7; 32]),
            device: "d".repeat(22),
            token: "t".repeat(43),
        };
        store(dir.path(), Some(&credentials)).unwrap();
        let writing = Arc::new(AtomicBool::new(true));
        let writer = {
            let (dir, writing) = (dir.path().to_owned(), writing.clone());
            let credentials = credentials.clone();
            std::thread::spawn(move || {
                while writing.load(Ordering::SeqCst) {
                    store(&dir, Some(&credentials)).unwrap();
                }
            })
        };
        let torn = (0..2_000)
            .filter(|_| load(dir.path()).as_ref() != Some(&credentials))
            .count();
        writing.store(false, Ordering::SeqCst);
        writer.join().unwrap();
        assert_eq!(torn, 0, "a reader saw credentials half-written");
    }

    /// Regression: `OutboxWriter` must durably persist `outbox.cbor` BEFORE
    /// delivering `Up::Up { id, .. }` to the network sender, preserving exact
    /// pending frame bodies, replica/host identity, and monotonic counters.
    #[test]
    fn outbox_writer_persists_before_transmitting_up_frames() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let mut writer = OutboxWriter::<
            std::sync::mpsc::Sender<heiko_remote::Up>,
        >::start(&runtime, dir.path().to_owned());
        let host_id = ReplicaId::from_bytes([42; 16]);
        let mut outbox = Outbox::load(dir.path());
        let replica = outbox.replica();
        assert!(!outbox.bind_host(host_id));
        let (tx, rx) = std::sync::mpsc::channel();
        let mut expected_pending = Vec::new();

        for i in 1..=5u64 {
            let body =
                heiko_remote::Payload::encode_wire(&(i, format!("frame-{i}")))
                    .unwrap();
            let up = outbox.push(body);
            expected_pending.push(up.clone());
            writer.save_and_send(outbox.clone(), Some((1, tx.clone())));
            let sent = rx
                .recv_timeout(Duration::from_secs(2))
                .expect("timed out waiting for Up");
            assert_eq!(sent, up, "transmitted frame must match pushed frame");

            let mut reloaded = Outbox::load_existing(dir.path())
                .expect("outbox.cbor must exist on disk at transmission time");
            assert_eq!(
                reloaded.replica(),
                replica,
                "reloaded outbox must preserve replica identity"
            );
            assert!(
                !reloaded.bind_host(host_id),
                "reloaded outbox must preserve bound host identity"
            );
            assert_eq!(
                reloaded.pending().collect::<Vec<_>>(),
                expected_pending,
                "reloaded outbox must contain exact pending IDs and frame bodies"
            );
            assert_eq!(reloaded, outbox);

            let next = reloaded
                .push(heiko_remote::Payload::encode_wire(&99u64).unwrap());
            let heiko_remote::Up::Up { id: next_id, .. } = next else {
                panic!("expected Up::Up");
            };
            assert_eq!(
                next_id,
                i + 1,
                "reloaded outbox must advance counter strictly past {i}"
            );
        }
        writer.flush();
    }

    /// Deterministic ordering boundary: while the store future is still
    /// pending, `OutboxWriter` must NOT transmit any `Up` frame; only after
    /// the store commits to disk may the frame be sent.
    #[test]
    fn outbox_writer_blocks_transmission_until_save_commits() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();

        let (save_started_tx, save_started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) =
            tokio::sync::oneshot::channel::<std::io::Result<()>>();
        let release_rx =
            std::sync::Arc::new(tokio::sync::Mutex::new(Some(release_rx)));
        let save_dir = dir.path().to_owned();

        let mut writer = OutboxWriter::<
            std::sync::mpsc::Sender<heiko_remote::Up>,
        >::start_with_store(&runtime, move |latest| {
            let save_started_tx = save_started_tx.clone();
            let release_rx = release_rx.clone();
            let save_dir = save_dir.clone();
            async move {
                let _ = save_started_tx.send(());
                let gate =
                    release_rx.lock().await.take().expect("single save gate");
                let verdict = gate.await.expect("gate dropped");
                verdict?;
                latest.store_async(&save_dir).await
            }
        });

        let host_id = ReplicaId::from_bytes([77; 16]);
        let mut outbox = Outbox::with_replica(ReplicaId::from_bytes([11; 16]));
        assert!(!outbox.bind_host(host_id));
        let body =
            heiko_remote::Payload::encode_wire(&"ordered-payload").unwrap();
        let up = outbox.push(body);
        let (tx, rx) = std::sync::mpsc::channel();

        writer.save_and_send(outbox.clone(), Some((1, tx)));

        // Wait until the worker has entered `store`, then verify nothing has
        // been transmitted or committed yet.
        save_started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("store did not start");
        assert!(
            rx.recv_timeout(Duration::from_millis(50)).is_err(),
            "frame must not be transmitted while save is blocked"
        );
        assert!(
            Outbox::load_existing(dir.path()).is_none(),
            "outbox.cbor must not exist before save completes"
        );

        // Release the save and verify transmission happens with exact disk
        // contents committed.
        release_tx.send(Ok(())).expect("release save");
        let sent = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("frame must transmit once save commits");
        assert_eq!(sent, up);

        let reloaded = Outbox::load_existing(dir.path())
            .expect("outbox.cbor must be committed on disk");
        assert_eq!(reloaded, outbox);
        assert_eq!(reloaded.pending().collect::<Vec<_>>(), vec![up]);

        writer.flush();
    }

    /// Failed first save suppresses transmission; a subsequent successful
    /// save commits the full pending outbox and transmits the eligible frames.
    #[test]
    fn outbox_writer_suppresses_send_on_failed_save_and_sends_after_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();

        let attempts =
            std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (attempt_done_tx, attempt_done_rx) = std::sync::mpsc::channel();
        let save_dir = dir.path().to_owned();

        let mut writer = OutboxWriter::<
            std::sync::mpsc::Sender<heiko_remote::Up>,
        >::start_with_store(&runtime, move |latest| {
            let attempt = attempts.fetch_add(1, Ordering::SeqCst);
            let attempt_done_tx = attempt_done_tx.clone();
            let save_dir = save_dir.clone();
            async move {
                let result = if attempt == 0 {
                    Err(std::io::Error::other("simulated disk full"))
                } else {
                    latest.store_async(&save_dir).await
                };
                let _ = attempt_done_tx.send((attempt, result.is_ok()));
                result
            }
        });

        let host_id = ReplicaId::from_bytes([88; 16]);
        let mut outbox = Outbox::with_replica(ReplicaId::from_bytes([12; 16]));
        let replica = outbox.replica();
        assert!(!outbox.bind_host(host_id));
        let (tx, rx) = std::sync::mpsc::channel();

        // First write fails: no transmission, nothing written to disk.
        let up1 = outbox
            .push(heiko_remote::Payload::encode_wire(&"first-try").unwrap());
        writer.save_and_send(outbox.clone(), Some((1, tx.clone())));
        assert_eq!(
            attempt_done_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("first save attempt did not finish"),
            (0, false)
        );
        assert!(
            rx.recv_timeout(Duration::from_millis(50)).is_err(),
            "failed save must suppress transport send"
        );
        assert!(
            Outbox::load_existing(dir.path()).is_none(),
            "failed save must not leave outbox.cbor on disk"
        );

        // Second write succeeds: commits both pending frames and transmits.
        let up2 = outbox
            .push(heiko_remote::Payload::encode_wire(&"second-try").unwrap());
        writer.save_and_send(outbox.clone(), Some((1, tx)));
        assert_eq!(
            attempt_done_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("second save attempt did not finish"),
            (1, true)
        );
        let sent1 = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("first frame must send after recovery");
        let sent2 = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("second frame must send after recovery");
        assert_eq!(vec![sent1, sent2], vec![up1.clone(), up2.clone()]);

        let mut reloaded = Outbox::load_existing(dir.path())
            .expect("recovered save must commit outbox.cbor");
        assert_eq!(reloaded.replica(), replica);
        assert!(!reloaded.bind_host(host_id));
        assert_eq!(reloaded.pending().collect::<Vec<_>>(), vec![up1, up2]);
        let next = reloaded.push(
            heiko_remote::Payload::encode_wire(&"after-recovery").unwrap(),
        );
        assert!(matches!(next, heiko_remote::Up::Up { id: 3, .. }));

        writer.flush();
    }

    /// Regression for #67: injecting a single outbox write failure on a
    /// connected phone, recovering the disk, and queueing a second edit must
    /// transmit both edits in order on the live connection (without requiring
    /// a reconnect), so a later cumulative ACK can never discard the earlier
    /// edit.
    #[test]
    fn outbox_writer_preserves_earlier_edit_after_write_failure_on_live_connection()
     {
        let dir = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let fail_next = Arc::new(AtomicBool::new(true));
        let fail_flag = Arc::clone(&fail_next);
        let save_dir = dir.path().to_owned();
        let (attempt_tx, attempt_rx) = std::sync::mpsc::channel::<bool>();
        let mut writer = OutboxWriter::<
            std::sync::mpsc::Sender<heiko_remote::Up>,
        >::start_with_store(
            &runtime,
            move |snapshot| {
                let fail_flag = Arc::clone(&fail_flag);
                let save_dir = save_dir.clone();
                let attempt_tx = attempt_tx.clone();
                async move {
                    if fail_flag.swap(false, Ordering::SeqCst) {
                        let _ = attempt_tx.send(false);
                        return Err(std::io::Error::other(
                            "injected disk failure",
                        ));
                    }
                    let res = snapshot.store_async(&save_dir).await;
                    let _ = attempt_tx.send(res.is_ok());
                    res
                }
            },
        );

        let mut outbox = Outbox::load(dir.path());
        let (tx, rx) = std::sync::mpsc::channel();
        let conn_id = 7u64;

        // Edit 1: disk write fails; must NOT be transmitted yet.
        let body1 = heiko_remote::Payload::encode_wire(&"edit-1").unwrap();
        outbox.push(body1.clone());
        writer.save_and_send(outbox.clone(), Some((conn_id, tx.clone())));
        assert!(
            !attempt_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            "first save should fail"
        );
        assert!(
            rx.try_recv().is_err(),
            "edit 1 must not be sent before durable outbox write"
        );

        // Disk recovers. Edit 2 arrives on the same live connection.
        let body2 = heiko_remote::Payload::encode_wire(&"edit-2").unwrap();
        outbox.push(body2.clone());
        writer.save_and_send(outbox.clone(), Some((conn_id, tx.clone())));
        assert!(
            attempt_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            "second save should succeed"
        );

        // Both edits must arrive on the live connection in strict order.
        let first = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("edit 1 must be transmitted once disk recovers");
        let second = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("edit 2 must be transmitted after edit 1");
        assert_eq!(first, heiko_remote::Up::Up { id: 1, body: body1 });
        assert_eq!(second, heiko_remote::Up::Up { id: 2, body: body2 });
        assert!(rx.try_recv().is_err(), "no duplicate frames");

        writer.flush();
    }

    /// Property test for #67: under arbitrary interleaved edits, transient
    /// disk write failures, cumulative host ACKs (only for frames the host
    /// actually received), and connection changes, every pushed edit reaches
    /// the host in strict ascending order without ever being silently pruned
    /// by a later ACK.
    #[hegel::test(test_cases = 200)]
    fn outbox_select_unsent_never_skips_earlier_edit_after_write_failure(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let mut outbox = Outbox::with_replica(ReplicaId::from_bytes([42; 16]));
        let mut sent_through: Option<(u64, u64)> = None;
        let mut conn_id = 1u64;
        let mut host_received: Vec<u64> = Vec::new();
        let mut pushed_ids: Vec<u64> = Vec::new();
        let steps = tc.draw(gs::integers::<usize>().min_value(2).max_value(30));

        for step in 0..steps {
            match tc.draw(gs::integers::<u8>().max_value(3)) {
                // Push edit; disk save either succeeds or fails transiently.
                0 | 1 => {
                    let body =
                        heiko_remote::Payload::encode_wire(&(step as u64))
                            .unwrap();
                    let up = outbox.push(body);
                    let id = up.id().expect("durable Up has id");
                    pushed_ids.push(id);
                    let disk_ok = tc.draw(gs::booleans());
                    if disk_ok {
                        let batch = driver::select_unsent_for_conn(
                            &outbox,
                            conn_id,
                            &mut sent_through,
                        );
                        for frame in batch {
                            let fid = frame.id().expect("durable Up has id");
                            // On a single connection, every newly sent frame
                            // must be strictly greater than anything previously
                            // received by the host (no gaps!).
                            if let Some(&last_host) = host_received.last() {
                                if fid > last_host {
                                    assert_eq!(
                                        fid,
                                        last_host + 1,
                                        "skipped unsent edit between \
                                         {last_host} and {fid}"
                                    );
                                }
                            } else {
                                assert_eq!(
                                    fid, 1,
                                    "first frame reaching host must be 1, got {fid}"
                                );
                            }
                            if !host_received.contains(&fid) {
                                host_received.push(fid);
                            }
                        }
                    }
                }
                // Host cumulatively ACKs up to the highest frame it actually received.
                2 => {
                    if let Some(&ack_id) = host_received.last() {
                        outbox.taken(ack_id);
                    }
                }
                // Reconnect on a fresh connection id.
                _ => {
                    conn_id += 1;
                    sent_through = None;
                }
            }
        }

        // Final recovery save on the live connection must deliver every
        // remaining pushed edit in exact order.
        for frame in
            driver::select_unsent_for_conn(&outbox, conn_id, &mut sent_through)
        {
            let fid = frame.id().expect("durable Up has id");
            if !host_received.contains(&fid) {
                host_received.push(fid);
            }
        }
        assert_eq!(host_received, pushed_ids);
    }

    /// Regression for #64: delivering valid seq N, an outer-valid but
    /// unreadable numbered payload N+1, then a valid payload N+2 must NOT
    /// advance the replay cursor past N (reconnect must resume from N, never
    /// claiming N+1 or N+2 were applied) and must surface an actionable
    /// incompatibility error.
    #[test]
    fn unreadable_numbered_update_does_not_advance_cursor_past_last_valid() {
        let feed = ReplicaId::from_bytes([7; 16]);
        let creds = Credentials {
            version: 1,
            host_id: ReplicaId::from_bytes([1; 16]),
            host: "desk".into(),
            address: "127.0.0.1:7443".parse().unwrap(),
            fingerprint: Fingerprint([2; 32]),
            device: "d".repeat(22),
            token: "t".repeat(43),
        };
        let (mut machine, _) = RemoteMachine::boot(
            "phone".into(),
            Some(creds.clone()),
            Outbox::with_replica(ReplicaId::from_bytes([9; 16])),
            None,
        );
        let session = From::Session(machine.session_gen());
        machine.handle(MachineEvent::SessionConnected {
            from: session,
            conn_id: 1,
            executed: DotContext::new(),
        });

        // Seq 10: valid numbered update.
        let valid_n = heiko_remote::Payload::encode_wire(
            &crate::update::HostUpdate::Snapshot(Box::default()),
        )
        .unwrap();
        let step_n = machine.handle(MachineEvent::SessionDown {
            from: session,
            cursor: Some(heiko_remote::FeedCursor { feed, seq: 10 }),
            down: heiko_remote::Down::Snapshot {
                seq: 10,
                bodies: vec![valid_n],
            },
        });
        assert!(step_n.outs.iter().any(|o| matches!(
            o,
            RemoteOut::Host(crate::update::HostUpdate::Snapshot(_))
        )));
        assert_eq!(
            machine.last_cursor(),
            Some(heiko_remote::FeedCursor { feed, seq: 10 })
        );

        // Seq 11: outer-valid Down::Message with unreadable inner CBOR payload.
        let bad_payload = heiko_remote::Payload::new(vec![0xff, 0xfe, 0xfd]);
        let step_bad = machine.handle(MachineEvent::SessionDown {
            from: session,
            cursor: Some(heiko_remote::FeedCursor { feed, seq: 11 }),
            down: heiko_remote::Down::Message {
                seq: 11,
                body: bad_payload,
            },
        });
        assert_eq!(
            machine.last_cursor(),
            Some(heiko_remote::FeedCursor { feed, seq: 10 }),
            "cursor must not advance past unreadable seq 11"
        );
        assert!(
            step_bad
                .commands
                .iter()
                .any(|c| matches!(c, DriverCommand::AbortSession)),
            "unreadable numbered update must abort the live connection"
        );
        assert!(
            step_bad
                .outs
                .iter()
                .any(|o| matches!(o, RemoteOut::Alert { .. })),
            "unreadable numbered update must surface an actionable alert"
        );
        assert!(
            matches!(machine.session_state(), SessionState::BackingOff { .. }),
            "machine must transition to BackingOff for defined recovery"
        );

        // Seq 12: valid numbered update arriving right after must be ignored
        // and must NOT advance the cursor to 12.
        let valid_n2 = heiko_remote::Payload::encode_wire(
            &crate::update::HostUpdate::Titled {
                run: heiko_agent::tool::RunId("r1".into()),
                title: "after gap".into(),
            },
        )
        .unwrap();
        let step_n2 = machine.handle(MachineEvent::SessionDown {
            from: session,
            cursor: Some(heiko_remote::FeedCursor { feed, seq: 12 }),
            down: heiko_remote::Down::Message {
                seq: 12,
                body: valid_n2,
            },
        });
        assert!(step_n2.is_empty());
        assert_eq!(
            machine.last_cursor(),
            Some(heiko_remote::FeedCursor { feed, seq: 10 }),
            "cursor must remain at seq 10 after seq 12"
        );

        // Reconnect must request resume from seq 10 (never 11 or 12).
        let retry =
            machine.handle(MachineEvent::SessionRetryReady { from: session });
        assert!(
            retry.commands.iter().any(|c| matches!(
                c,
                DriverCommand::ConnectSession { last_seq, .. }
                    if *last_seq == Some(heiko_remote::FeedCursor { feed, seq: 10 })
            )),
            "reconnect must resume from seq 10, got {:?}",
            retry.commands
        );
    }

    /// Regression for #64: a failed or partially unreadable snapshot must NOT
    /// apply partial bodies or set a resume cursor.
    #[test]
    fn incomplete_or_unreadable_snapshot_never_sets_resume_cursor() {
        let feed = ReplicaId::from_bytes([8; 16]);
        let creds = Credentials {
            version: 1,
            host_id: ReplicaId::from_bytes([1; 16]),
            host: "desk".into(),
            address: "127.0.0.1:7443".parse().unwrap(),
            fingerprint: Fingerprint([2; 32]),
            device: "d".repeat(22),
            token: "t".repeat(43),
        };
        let (mut machine, _) = RemoteMachine::boot(
            "phone".into(),
            Some(creds),
            Outbox::with_replica(ReplicaId::from_bytes([9; 16])),
            None,
        );
        let session = From::Session(machine.session_gen());
        machine.handle(MachineEvent::SessionConnected {
            from: session,
            conn_id: 1,
            executed: DotContext::new(),
        });

        let good_body = heiko_remote::Payload::encode_wire(
            &crate::update::HostUpdate::Snapshot(Box::default()),
        )
        .unwrap();
        let bad_body = heiko_remote::Payload::new(vec![0xff, 0x00, 0xaa]);
        let step = machine.handle(MachineEvent::SessionDown {
            from: session,
            cursor: Some(heiko_remote::FeedCursor { feed, seq: 5 }),
            down: heiko_remote::Down::Snapshot {
                seq: 5,
                bodies: vec![good_body, bad_body],
            },
        });
        assert!(
            !step.outs.iter().any(|o| matches!(o, RemoteOut::Host(_))),
            "partial snapshot bodies must not be applied"
        );
        assert_eq!(
            machine.last_cursor(),
            None,
            "failed snapshot must not set a resume cursor"
        );
    }

    /// Property test for #64: across arbitrary sequences of valid and
    /// unreadable numbered frames on a feed, `last_cursor()` is always equal
    /// to the highest contiguous prefix of valid updates applied and never
    /// advances past the first unreadable frame.
    #[hegel::test(test_cases = 150)]
    fn replay_cursor_never_advances_past_unreadable_numbered_frame(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let feed = ReplicaId::from_bytes([11; 16]);
        let creds = Credentials {
            version: 1,
            host_id: ReplicaId::from_bytes([1; 16]),
            host: "desk".into(),
            address: "127.0.0.1:7443".parse().unwrap(),
            fingerprint: Fingerprint([2; 32]),
            device: "d".repeat(22),
            token: "t".repeat(43),
        };
        let (mut machine, _) = RemoteMachine::boot(
            "phone".into(),
            Some(creds),
            Outbox::with_replica(ReplicaId::from_bytes([9; 16])),
            None,
        );
        let session = From::Session(machine.session_gen());
        machine.handle(MachineEvent::SessionConnected {
            from: session,
            conn_id: 1,
            executed: DotContext::new(),
        });

        let flags: Vec<bool> =
            tc.draw(gs::vecs(gs::booleans()).min_size(1).max_size(15));
        let mut expected_cursor: Option<heiko_remote::FeedCursor> = None;
        let mut hit_unreadable = false;

        for (idx, is_valid) in flags.into_iter().enumerate() {
            let seq = (idx as u64) + 1;
            let cursor = heiko_remote::FeedCursor { feed, seq };
            let body = if is_valid {
                heiko_remote::Payload::encode_wire(
                    &crate::update::HostUpdate::Titled {
                        run: heiko_agent::tool::RunId(
                            format!("r-{seq}").into(),
                        ),
                        title: format!("t-{seq}"),
                    },
                )
                .unwrap()
            } else {
                heiko_remote::Payload::new(vec![0xff, 0xfe, seq as u8])
            };
            machine.handle(MachineEvent::SessionDown {
                from: session,
                cursor: Some(cursor),
                down: heiko_remote::Down::Message { seq, body },
            });
            if !hit_unreadable {
                if is_valid {
                    expected_cursor = Some(cursor);
                } else {
                    hit_unreadable = true;
                }
            }
            assert_eq!(
                machine.last_cursor(),
                expected_cursor,
                "cursor diverged at seq {seq} (is_valid={is_valid}, hit_unreadable={hit_unreadable})"
            );
        }
    }

    /// Regression for #66: live incremental run changes (`HostUpdate::Event`
    /// streaming text + terminal `Done`, and `HostUpdate::Titled`) must emit
    /// `RemoteOut::PersistReplica` so an offline restart retains current
    /// transcript and terminal state.
    #[test]
    fn incremental_run_events_and_titles_request_replica_persistence() {
        let feed = ReplicaId::from_bytes([12; 16]);
        let creds = Credentials {
            version: 1,
            host_id: ReplicaId::from_bytes([1; 16]),
            host: "desk".into(),
            address: "127.0.0.1:7443".parse().unwrap(),
            fingerprint: Fingerprint([2; 32]),
            device: "d".repeat(22),
            token: "t".repeat(43),
        };
        let (mut machine, _) = RemoteMachine::boot(
            "phone".into(),
            Some(creds),
            Outbox::with_replica(ReplicaId::from_bytes([9; 16])),
            None,
        );
        let session = From::Session(machine.session_gen());
        machine.handle(MachineEvent::SessionConnected {
            from: session,
            conn_id: 1,
            executed: DotContext::new(),
        });

        let run_id = heiko_agent::tool::RunId("run-live".into());
        let updates = [
            crate::update::HostUpdate::Event(
                heiko_agent::event::RunEvent::TextDelta {
                    run: run_id.clone(),
                    parent: None,
                    delta: "hello streamed".into(),
                },
            ),
            crate::update::HostUpdate::Titled {
                run: run_id.clone(),
                title: "Streamed Title".into(),
            },
            crate::update::HostUpdate::Event(
                heiko_agent::event::RunEvent::RunEnd {
                    run: run_id,
                    parent: None,
                    stop: heiko_agent::event::StopReason::Stop,
                    cost: 0.0,
                },
            ),
        ];

        for (i, update) in updates.into_iter().enumerate() {
            assert!(
                persists_replica(&update),
                "expected persists_replica=true for {update:?}"
            );
            let seq = (i as u64) + 1;
            let body = heiko_remote::Payload::encode_wire(&update).unwrap();
            let step = machine.handle(MachineEvent::SessionDown {
                from: session,
                cursor: Some(heiko_remote::FeedCursor { feed, seq }),
                down: heiko_remote::Down::Message { seq, body },
            });
            assert!(
                step.outs
                    .iter()
                    .any(|o| matches!(o, RemoteOut::PersistReplica)),
                "expected RemoteOut::PersistReplica for {update:?}"
            );
        }
    }

    /// Property test for #66: any `HostUpdate` that mutates `Synced` when
    /// applied must be classified as `persists_replica(&update) == true`.
    #[hegel::test(test_cases = 100)]
    fn any_host_update_mutating_synced_requests_replica_persistence(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;
        use heiko_agent::{
            event::{RunEvent, StopReason},
            tool::RunId,
        };

        let run_id = RunId("run-1".into());
        let mut synced = crate::workspace::Synced::default();
        synced.runs.push(crate::view::RunView::new(
            run_id.clone(),
            "Initial",
            "agent",
            "model",
        ));
        let mut flows = crate::workspace::RunFlows::default();
        let mut hlc =
            heiko_crdt::dot::HlcClock::new(ReplicaId::from_bytes([5; 16]));

        let updates_count =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(10));
        for i in 0..updates_count {
            let update = match tc.draw(gs::integers::<u8>().max_value(7)) {
                0 => crate::update::HostUpdate::Event(RunEvent::TextDelta {
                    run: run_id.clone(),
                    parent: None,
                    delta: format!("tok-{i}"),
                }),
                1 => crate::update::HostUpdate::Event(RunEvent::RunEnd {
                    run: run_id.clone(),
                    parent: None,
                    stop: StopReason::Stop,
                    cost: 0.01,
                }),
                2 => crate::update::HostUpdate::Titled {
                    run: run_id.clone(),
                    title: format!("Title {i}"),
                },
                3 => crate::update::HostUpdate::Reasoned {
                    run: run_id.clone(),
                    secs: i as u64 + 1,
                    answered: true,
                },
                4 => crate::update::HostUpdate::Steered {
                    run: run_id.clone(),
                    text: format!("steer-{i}"),
                },
                5 => crate::update::HostUpdate::BranchKept(run_id.clone()),
                6 => crate::update::HostUpdate::Alert {
                    title: "info".into(),
                    message: "ephemeral".into(),
                },
                _ => crate::update::HostUpdate::RootHeartbeat {
                    generation: 1,
                    root: heiko_crdt::merkle::RootDigest::default(),
                },
            };
            let before = synced.clone();
            synced.apply_update(
                &mut flows,
                &mut hlc,
                1_000 + i as u64,
                &update,
            );
            if synced != before {
                assert!(
                    persists_replica(&update),
                    "update mutated Synced but persists_replica returned false: {update:?}"
                );
            }
        }
    }

    #[hegel::test(test_cases = 100)]
    fn outbox_preserves_monotonic_ids_across_acks_clears_and_reloads(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let dir = tempfile::tempdir().unwrap();
        let mut outbox = Outbox::load(dir.path());
        let replica = outbox.replica();
        let mut highest_id = 0u64;
        let mut expected_pending: Vec<heiko_remote::Up> = Vec::new();
        let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(20));

        for step in 0..steps {
            match tc.draw(gs::integers::<u8>().max_value(3)) {
                0 | 1 => {
                    let body =
                        heiko_remote::Payload::encode_wire(&(step as u64))
                            .unwrap();
                    let up = outbox.push(body);
                    let heiko_remote::Up::Up { id, .. } = &up else {
                        panic!("expected Up::Up");
                    };
                    assert!(
                        *id > highest_id,
                        "Up id must strictly increase ({id} <= {highest_id})"
                    );
                    highest_id = *id;
                    expected_pending.push(up);
                }
                2 => {
                    let ack_id = tc
                        .draw(gs::integers::<u64>().max_value(highest_id + 2));
                    outbox.taken(ack_id);
                    expected_pending.retain(|u| match u {
                        heiko_remote::Up::Up { id, .. } => *id > ack_id,
                        _ => false,
                    });
                }
                _ => {
                    outbox.store(dir.path()).unwrap();
                    outbox = Outbox::load_existing(dir.path())
                        .expect("persisted outbox must reload");
                    assert_eq!(outbox.replica(), replica);
                }
            }
            let actual_pending: Vec<heiko_remote::Up> =
                outbox.pending().collect();
            assert_eq!(actual_pending, expected_pending);
        }
    }

    #[hegel::test(test_cases = 60)]
    fn multi_phone_outbox_and_crdt_converge_under_drops_duplicates_and_reordering(
        tc: hegel::TestCase,
    ) {
        use std::collections::BTreeMap;

        use hegel::generators as gs;
        use heiko_crdt::{
            HlcClock,
            JoinSemilattice,
            NibblePrefix,
            dot::{Dot, DotContext, ReplicaId},
            sync::{Domain, reconcile_merkle_reply},
        };
        use heiko_remote::outbox::Outbox;

        use crate::{class_a::ClassAState, class_b::ClassBMerkle};

        let phone_count =
            tc.draw(gs::integers::<usize>().min_value(2).max_value(3));
        let host_id = ReplicaId::random();
        let mut host_crdt = ClassAState::new();
        let mut host_executed = DotContext::new();
        let mut host_class_b = ClassBMerkle::default();
        let mut execution_counts: BTreeMap<(ReplicaId, u64), usize> =
            BTreeMap::new();

        struct PhoneSim {
            outbox: Outbox,
            clock: HlcClock,
            crdt: ClassAState,
            class_b: ClassBMerkle,
            pushed_ids: Vec<u64>,
        }

        let mut phones: Vec<PhoneSim> = (0..phone_count)
            .map(|_| {
                let replica = ReplicaId::random();
                let mut outbox = Outbox::with_replica(replica);
                outbox.bind_host(host_id);
                PhoneSim {
                    outbox,
                    clock: HlcClock::new(replica),
                    crdt: ClassAState::new(),
                    class_b: ClassBMerkle::default(),
                    pushed_ids: Vec::new(),
                }
            })
            .collect();

        let mut up_bag: Vec<(ReplicaId, u64, Vec<u8>)> = Vec::new();
        let mut ack_bag: Vec<(usize, DotContext)> = Vec::new();
        let mut crdt_bag: Vec<(Option<usize>, ClassAState)> = Vec::new();

        let steps = tc.draw(gs::integers::<usize>().min_value(5).max_value(25));
        for step in 0..steps {
            match tc.draw(gs::integers::<u8>().max_value(4)) {
                0 | 1 => {
                    let p = tc.draw(
                        gs::integers::<usize>().max_value(phone_count - 1),
                    );
                    let key = format!("k{}", step % 4);
                    let val = serde_json::json!(format!("p{p}-s{step}"));
                    let replica = phones[p].outbox.replica();
                    let ts = phones[p].clock.tick(1_000 + step as u64);
                    phones[p].crdt.set_ui(
                        "heiko-goal",
                        &key,
                        Some(val),
                        replica,
                        ts,
                    );
                    let body = heiko_remote::Payload::encode_wire(&(
                        p as u64,
                        step as u64,
                    ))
                    .unwrap();
                    let heiko_remote::Up::Up { id, body } =
                        phones[p].outbox.push(body)
                    else {
                        panic!("expected Up::Up");
                    };
                    phones[p].pushed_ids.push(id);
                    let copies = tc.draw(gs::integers::<usize>().max_value(2));
                    for _ in 0..copies {
                        up_bag.push((replica, id, body.as_ref().to_vec()));
                    }
                    if tc.draw(gs::booleans()) {
                        let snap = phones[p].crdt.clone();
                        crdt_bag.push((None, snap));
                    }
                }
                2 if !up_bag.is_empty() => {
                    let idx = tc.draw(
                        gs::integers::<usize>().max_value(up_bag.len() - 1),
                    );
                    let (replica, id, bytes) = up_bag.remove(idx);
                    let dot = Dot {
                        replica,
                        counter: id,
                    };
                    if !host_executed.contains(dot) {
                        host_executed.insert(dot);
                        *execution_counts.entry((replica, id)).or_insert(0) +=
                            1;
                        let run_key = format!("{replica:?}-{id}");
                        host_class_b.runs.insert(run_key.into_bytes(), bytes);
                    }
                    if let Some(p_idx) = phones
                        .iter()
                        .position(|ph| ph.outbox.replica() == replica)
                        && tc.draw(gs::booleans())
                    {
                        ack_bag.push((p_idx, host_executed.clone()));
                    }
                }
                3 if !ack_bag.is_empty() => {
                    let idx = tc.draw(
                        gs::integers::<usize>().max_value(ack_bag.len() - 1),
                    );
                    let (p_idx, executed) = ack_bag.remove(idx);
                    phones[p_idx].outbox.acknowledge(&executed);
                }
                4 if !crdt_bag.is_empty() => {
                    let idx = tc.draw(
                        gs::integers::<usize>().max_value(crdt_bag.len() - 1),
                    );
                    let (target, delta) = crdt_bag.remove(idx);
                    match target {
                        None => {
                            host_crdt.join(delta);
                            let snap = host_crdt.clone();
                            for p_idx in 0..phone_count {
                                if tc.draw(gs::booleans()) {
                                    crdt_bag.push((Some(p_idx), snap.clone()));
                                }
                            }
                        }
                        Some(p_idx) => {
                            phones[p_idx].crdt.join(delta);
                        }
                    }
                }
                _ => {
                    if !up_bag.is_empty() {
                        up_bag.pop();
                    }
                }
            }

            for (&dot_key, &count) in &execution_counts {
                assert_eq!(
                    count, 1,
                    "command {dot_key:?} executed {count} times under duplicates/reordering"
                );
            }
        }

        for phone in &mut phones {
            let replica = phone.outbox.replica();
            for frame in phone.outbox.pending() {
                if let heiko_remote::Up::Up { id, body } = frame {
                    let dot = Dot {
                        replica,
                        counter: id,
                    };
                    if !host_executed.contains(dot) {
                        host_executed.insert(dot);
                        *execution_counts.entry((replica, id)).or_insert(0) +=
                            1;
                        let run_key = format!("{replica:?}-{id}");
                        host_class_b.runs.insert(
                            run_key.into_bytes(),
                            body.as_ref().to_vec(),
                        );
                    }
                }
            }
            phone.outbox.acknowledge(&host_executed);
            assert!(
                phone.outbox.pending().next().is_none(),
                "phone still had pending outbox entries after ack"
            );
            host_crdt.join(phone.crdt.clone());
        }

        for phone in &phones {
            let replica = phone.outbox.replica();
            for &id in &phone.pushed_ids {
                assert_eq!(
                    execution_counts.get(&(replica, id)),
                    Some(&1),
                    "pushed command ({replica:?}, {id}) not executed exactly once"
                );
            }
        }

        for phone in &mut phones {
            phone.crdt.join(host_crdt.clone());
            assert_eq!(phone.crdt, host_crdt);

            for domain in [Domain::Catalog, Domain::Runs, Domain::Views] {
                let mut probes = vec![NibblePrefix::root()];
                let mut rounds = 0usize;
                while !probes.is_empty() {
                    rounds += 1;
                    assert!(
                        rounds <= 32,
                        "Merkle sync oscillated on {domain:?}"
                    );
                    let answers = host_class_b.answer_probe(domain, &probes);
                    let step = reconcile_merkle_reply(
                        phone.class_b.map_mut(domain),
                        &answers,
                    );
                    if !step.fetch_keys.is_empty() {
                        let (entries, deleted) =
                            host_class_b.answer_fetch(domain, &step.fetch_keys);
                        phone.class_b.apply_put(domain, entries, &deleted);
                    }
                    probes = step.next_probes;
                }
            }
            assert_eq!(
                phone.class_b.catalog.root(),
                host_class_b.catalog.root()
            );
            assert_eq!(phone.class_b.runs.root(), host_class_b.runs.root());
            assert_eq!(phone.class_b.views.root(), host_class_b.views.root());
        }
    }
}

/// The phone's Outbox (ADR 0081): what waits for the computer, as the
/// interface is told it, against a model of the outbox.
#[cfg(test)]
mod outbox_view_tests {
    use std::collections::BTreeMap;

    use hegel::{TestCase, generators as gs};
    use heiko_agent::tool::RunId;
    use heiko_remote::{
        Credentials,
        DotContext,
        Down,
        Fingerprint,
        ReplicaId,
        outbox::Outbox,
    };

    use super::*;
    use crate::{
        WorkspaceEvent,
        pairing::{PairRequest, PairingUpdate, Waiting},
    };

    fn credentials(host: u8) -> Credentials {
        Credentials {
            version: 1,
            host_id: ReplicaId::from_bytes([host; 16]),
            host: "desk".into(),
            address: "127.0.0.1:7443".parse().unwrap(),
            fingerprint: Fingerprint([2; 32]),
            device: "d".repeat(22),
            token: "t".repeat(43),
        }
    }

    fn boot(outbox: Outbox) -> RemoteMachine {
        RemoteMachine::boot("phone".into(), Some(credentials(1)), outbox, None)
            .0
    }

    fn stop(run: &str) -> MachineEvent {
        MachineEvent::Workspace(WorkspaceEvent::Cancel {
            run: RunId(run.into()),
        })
    }

    fn connect(machine: &mut RemoteMachine, conn_id: u64) -> MachineStep {
        machine.handle(MachineEvent::SessionConnected {
            from: From::Session(machine.session_gen()),
            conn_id,
            executed: DotContext::new(),
        })
    }

    fn disconnect(machine: &mut RemoteMachine) -> MachineStep {
        machine.handle(MachineEvent::SessionDisconnected {
            from: From::Session(machine.session_gen()),
        })
    }

    fn ack(machine: &mut RemoteMachine, up: u64) -> MachineStep {
        machine.handle(MachineEvent::SessionDown {
            from: From::Session(machine.session_gen()),
            cursor: None,
            down: Down::Ack { up },
        })
    }

    /// The last list of waiting requests `step` tells the interface.
    fn told(step: &MachineStep) -> Option<Vec<Waiting>> {
        step.outs.iter().rev().find_map(|out| match out {
            RemoteOut::Pairing(PairingUpdate::Unsent(list)) => {
                Some(list.clone())
            }
            _ => None,
        })
    }

    struct Model {
        machine: RemoteMachine,
        /// Waiting request numbers, oldest first, with their sends.
        waiting: Vec<(u64, u32)>,
        last: u64,
        conn: u64,
    }

    impl Model {
        fn check(&self, step: &MachineStep) {
            let view: Vec<(u64, u32)> = self
                .machine
                .waiting()
                .iter()
                .map(|w| (w.id, w.sends))
                .collect();
            assert_eq!(view, self.waiting);
            if let Some(list) = told(step) {
                assert_eq!(list, self.machine.waiting(), "told what waits now");
            }
            for waiting in self.machine.waiting() {
                assert_eq!(waiting.what, "Stop the run");
                assert!(waiting.run.is_some());
            }
        }

        fn connected(&self) -> bool {
            self.machine.active_connection().is_some()
        }
    }

    #[hegel::state_machine]
    impl Model {
        #[rule(weight = 4)]
        fn act(&mut self, tc: TestCase) {
            let run = tc.draw(gs::integers::<u8>().max_value(3));
            let step = self.machine.handle(stop(&format!("run-{run}")));
            self.last += 1;
            let sent = u32::from(self.connected());
            self.waiting.push((self.last, sent));
            assert!(told(&step).is_some(), "a new request is told");
            self.check(&step);
        }

        #[rule(weight = 2)]
        fn connect(&mut self, _tc: TestCase) {
            if !matches!(
                self.machine.session_state(),
                SessionState::Connecting { .. }
            ) {
                return;
            }
            self.conn += 1;
            let step = connect(&mut self.machine, self.conn);
            for (_, sends) in &mut self.waiting {
                *sends += 1;
            }
            self.check(&step);
        }

        #[rule(weight = 2)]
        fn disconnect(&mut self, _tc: TestCase) {
            if !self.connected() {
                return;
            }
            let step = disconnect(&mut self.machine);
            self.check(&step);
        }

        #[rule(weight = 2)]
        fn retry(&mut self, tc: TestCase) {
            let step = if tc.draw(gs::booleans()) {
                self.machine.handle(MachineEvent::SessionRetryReady {
                    from: From::Session(self.machine.session_gen()),
                })
            } else {
                self.machine.handle(MachineEvent::Workspace(
                    WorkspaceEvent::Pair(PairRequest::Retry),
                ))
            };
            self.check(&step);
        }

        #[rule(weight = 3)]
        fn take(&mut self, tc: TestCase) {
            if !self.connected() || self.waiting.is_empty() {
                return;
            }
            let at = tc.draw(
                gs::integers::<usize>().max_value(self.waiting.len() - 1),
            );
            let up = self.waiting[at].0;
            let step = ack(&mut self.machine, up);
            self.waiting.retain(|(id, _)| *id > up);
            self.check(&step);
        }

        #[rule(weight = 2)]
        fn discard(&mut self, tc: TestCase) {
            let id = tc.draw(gs::integers::<u64>().max_value(self.last + 1));
            let was = self.waiting.iter().any(|(waiting, _)| *waiting == id);
            let step = self.machine.handle(MachineEvent::Workspace(
                WorkspaceEvent::Pair(PairRequest::Discard(id)),
            ));
            let saved = step
                .commands
                .iter()
                .any(|c| matches!(c, DriverCommand::SaveOutbox { .. }));
            assert_eq!(saved, was, "only a waiting request is saved away");
            self.waiting.retain(|(waiting, _)| *waiting != id);
            assert!(told(&step).is_some());
            self.check(&step);
        }
    }

    #[hegel::test(test_cases = 150)]
    fn the_outbox_view_matches_what_waits_and_how_often_it_was_sent(
        tc: TestCase,
    ) {
        let machine =
            boot(Outbox::with_replica(ReplicaId::from_bytes([9; 16])));
        hegel::stateful::machine(Model {
            machine,
            waiting: Vec::new(),
            last: 0,
            conn: 0,
        })
        .steps(30)
        .run(tc);
    }

    /// A request the computer keeps refusing shows how often it went, and
    /// discarding it lets the ones behind it through.
    #[test]
    fn a_refused_request_is_counted_and_discarding_it_frees_the_rest() {
        let mut machine =
            boot(Outbox::with_replica(ReplicaId::from_bytes([9; 16])));
        machine.handle(stop("a"));
        machine.handle(stop("b"));
        for conn in 1..=3 {
            connect(&mut machine, conn);
            disconnect(&mut machine);
            machine.handle(MachineEvent::SessionRetryReady {
                from: From::Session(machine.session_gen()),
            });
        }
        let sends: Vec<(u64, u32)> =
            machine.waiting().iter().map(|w| (w.id, w.sends)).collect();
        assert_eq!(sends, [(1, 3), (2, 3)]);

        let step = machine.handle(MachineEvent::Workspace(
            WorkspaceEvent::Pair(PairRequest::Discard(1)),
        ));
        assert_eq!(told(&step).unwrap().len(), 1);
        let step = connect(&mut machine, 4);
        let sent: Vec<u64> = step
            .commands
            .iter()
            .filter_map(|c| match c {
                DriverCommand::SaveOutbox {
                    then_send: Some((_, frames)),
                    ..
                } => Some(frames.iter().map(|f| match f {
                    heiko_remote::Up::Up { id, .. } => *id,
                    heiko_remote::Up::Ephemeral { .. } => 0,
                })),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(sent, [2], "the discarded request is never sent again");
        ack(&mut machine, 2);
        assert!(machine.waiting().is_empty());
    }

    /// Requests made for another computer are dropped when the phone
    /// pairs with a new one, and the person is told how many.
    #[test]
    fn requests_for_another_computer_are_dropped_with_an_alert() {
        let mut outbox = Outbox::with_replica(ReplicaId::from_bytes([9; 16]));
        outbox.bind_host(ReplicaId::from_bytes([5; 16]));
        outbox.push(heiko_remote::Payload::encode_wire(&"x").unwrap());
        outbox.push(heiko_remote::Payload::encode_wire(&"y").unwrap());
        let (machine, step) = RemoteMachine::boot(
            "phone".into(),
            Some(credentials(1)),
            outbox,
            None,
        );
        assert!(machine.waiting().is_empty());
        assert!(step.outs.iter().any(|out| matches!(
            out,
            RemoteOut::Alert { title, .. } if title == "2 requests were not sent"
        )));
    }

    /// What a request asks, in words.
    #[test]
    fn waiting_requests_say_what_they_ask() {
        let mut machine =
            boot(Outbox::with_replica(ReplicaId::from_bytes([9; 16])));
        machine.handle(MachineEvent::Workspace(WorkspaceEvent::CloseRun {
            run: RunId("r".into()),
            class_a: None,
        }));
        machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
            PairRequest::Name("Pixel".into()),
        )));
        let what: BTreeMap<u64, String> = machine
            .waiting()
            .into_iter()
            .map(|w| (w.id, w.what))
            .collect();
        assert_eq!(what[&1], "Close the run");
        assert_eq!(what[&2], "Name this phone “Pixel”");
    }
}
