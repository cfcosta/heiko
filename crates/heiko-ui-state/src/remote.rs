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
            writer.save_and_send(
                outbox.clone(),
                Some((tx.clone(), vec![up.clone()])),
            );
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

        writer.save_and_send(outbox.clone(), Some((tx, vec![up.clone()])));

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
        writer.save_and_send(
            outbox.clone(),
            Some((tx.clone(), vec![up1.clone()])),
        );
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
        writer.save_and_send(
            outbox.clone(),
            Some((tx, vec![up1.clone(), up2.clone()])),
        );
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
