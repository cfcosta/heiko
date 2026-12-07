//! The phone's side (decision 0013): in place of a host, a remote pairs
//! with the heiko on a computer, applies what that heiko's host applies, and
//! sends up what the person does here.
//!
//! Architecture (ADR 0028):
//! - [`machine`] (`RemoteMachine`): pure synchronous sans-IO `statig` state
//!   machine owning pairing + session generation numbering (`From`), `TRIES`
//!   consecutive failure tracking, QR vs typed-code fingerprint confirmation,
//!   credential revocation/forget cleanup, durable [`heiko_remote::outbox::Outbox`]
//!   sequencing and `Taken(seq)` pruning, and Class A/Class B BLAKE3 Merkle
//!   anti-entropy sync triggers.
//! - [`driver`] ([`drive`] / [`RemoteChannels`]): pure-Tokio channel driver
//!   with zero GPUI dependency, symmetric to `Host::drive`.
//! - [`connect`]: thin GPUI frontend adapter bridging a [`Workspace`] entity
//!   to [`drive`].

pub mod driver;
pub mod machine;

use gpui::{App, Entity};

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
use crate::workspace::{Workspace, WorkspaceEvent};

/// Connects `workspace` to the computer this phone paired with, or opens
/// pairing if it has none. Thin GPUI adapter over [`drive`].
pub fn connect(
    platform: Platform,
    workspace: &Entity<Workspace>,
    cx: &mut App,
) {
    let RemoteChannels {
        events_tx,
        mut updates_rx,
        blobs,
        handle,
    } = match drive(platform) {
        Ok(channels) => channels,
        Err(error) => {
            workspace.update(cx, |ws, cx| {
                ws.show_alert(
                    "heiko could not start its network",
                    error.to_string(),
                    cx,
                )
            });
            return;
        }
    };

    // The phone draws plugins' views as the computer builds them (ADR 0046).
    workspace.update(cx, |ws, _| {
        ws.draw_remote_views();
        ws.set_blob_cache(blobs);
    });

    // Apply all pre-enqueued cold-start outputs synchronously so the workspace
    // has its restored replica / Class A CRDT, phone name, and initial pairing
    // route immediately upon return.
    while let Ok(out) = updates_rx.try_recv() {
        apply_out(workspace, &events_tx, out, cx);
    }

    {
        let events_tx = events_tx.clone();
        cx.subscribe(
            workspace,
            move |workspace, event: &WorkspaceEvent, cx| {
                events_tx.send(event.clone());
                if event.from_phone() && event.class_a_stamp().is_some() {
                    events_tx
                        .save_replica(workspace.read(cx).persisted_replica());
                }
            },
        )
        .detach();
    }

    // The remote lives as long as its window: once the window is gone,
    // stop background tasks, close live sockets, and flush pending CBOR.
    {
        let handle = handle.clone();
        cx.observe_release(workspace, move |_, _| {
            handle.stop();
        })
        .detach();
    }

    let entity = workspace.downgrade();
    cx.spawn(async move |cx| {
        let _handle = handle;
        while let Some(out) = updates_rx.recv().await {
            let alive = cx.update(|cx| {
                let workspace = entity.upgrade()?;
                apply_out(&workspace, &events_tx, out, cx);
                Some(())
            });
            if alive.is_none() {
                return;
            }
        }
    })
    .detach();
}

fn apply_out(
    workspace: &Entity<Workspace>,
    events_tx: &RemoteEventsTx,
    out: RemoteOut,
    cx: &mut App,
) {
    match out {
        RemoteOut::PhoneName(name) => {
            workspace.update(cx, |ws, cx| ws.set_phone_name(name, cx));
        }
        RemoteOut::RestoreReplica(replica) => {
            workspace.update(cx, |ws, cx| ws.restore_replica(*replica, cx));
        }
        RemoteOut::RestoreClassA(class_a) => {
            workspace.update(cx, |ws, cx| ws.restore_class_a(*class_a, cx));
        }
        RemoteOut::ResetCrdt => {
            workspace.update(cx, |ws, _| ws.reset_crdt());
        }
        RemoteOut::StartPairing(step) => {
            workspace.update(cx, |ws, cx| ws.start_pairing(step, cx));
        }
        RemoteOut::Pairing(update) => {
            workspace.update(cx, |ws, cx| ws.update_pairing(update, cx));
        }
        RemoteOut::NavigateBack => {
            workspace.update(cx, |ws, cx| ws.back(cx));
        }
        RemoteOut::Host(update) => {
            workspace.update(cx, |ws, cx| ws.apply(update, cx));
        }
        RemoteOut::RootHeartbeat(host_root) => {
            for ask in workspace.read(cx).heartbeat_asks(&host_root) {
                events_tx.send_up(ask);
            }
        }
        RemoteOut::MerkleReply { domain, answers } => {
            let (asks, changed) = workspace.update(cx, |ws, cx| {
                ws.take_merkle_reply(domain, &answers, cx)
            });
            if changed {
                events_tx.save_replica(workspace.read(cx).persisted_replica());
            }
            for ask in asks {
                events_tx.send_up(ask);
            }
        }
        RemoteOut::MerklePut {
            domain,
            entries,
            deleted,
        } => {
            workspace.update(cx, |ws, cx| {
                ws.take_merkle_put(domain, entries, &deleted, cx);
            });
        }
        RemoteOut::PersistReplica => {
            events_tx.save_replica(workspace.read(cx).persisted_replica());
        }
        RemoteOut::Alert { title, message } => {
            workspace.update(cx, |ws, cx| ws.show_alert(title, message, cx));
        }
    }
}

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
    use crate::pairing::PairRequest;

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
    /// delivering `Up::Up { id, .. }` to the network sender, so a crash right
    /// after transmission can never reuse `id` on an offline restart.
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
        let mut outbox = Outbox::load(dir.path());
        let (tx, rx) = std::sync::mpsc::channel();
        let sender = tx;

        for i in 1..=5u64 {
            let body = heiko_remote::Payload::encode_wire(&i).unwrap();
            let up = outbox.push(body);
            writer.save_and_send(
                outbox.clone(),
                Some((sender.clone(), vec![up])),
            );
            let sent = rx
                .recv_timeout(Duration::from_secs(2))
                .expect("timed out waiting for Up");
            let heiko_remote::Up::Up { id, .. } = sent else {
                panic!("expected Up::Up");
            };
            assert_eq!(id, i);
            let mut reloaded = Outbox::load(dir.path());
            let next = reloaded
                .push(heiko_remote::Payload::encode_wire(&99u64).unwrap());
            let heiko_remote::Up::Up { id: next_id, .. } = next else {
                panic!("expected Up::Up");
            };
            assert!(
                next_id > id,
                "reloaded outbox reused counter {next_id} <= {id}"
            );
        }
        writer.flush();
    }

    #[hegel::test(test_cases = 100)]
    fn outbox_preserves_monotonic_ids_across_acks_clears_and_reloads(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let dir = tempfile::tempdir().unwrap();
        let mut outbox = Outbox::load(dir.path());
        let mut highest_id = 0u64;
        let mut expected_pending: Vec<u64> = Vec::new();
        let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(20));

        for step in 0..steps {
            match tc.draw(gs::integers::<u8>().max_value(3)) {
                0 | 1 => {
                    let body =
                        heiko_remote::Payload::encode_wire(&(step as u64))
                            .unwrap();
                    let up = outbox.push(body);
                    let heiko_remote::Up::Up { id, .. } = up else {
                        panic!("expected Up::Up");
                    };
                    assert!(
                        id > highest_id,
                        "Up id must strictly increase ({id} <= {highest_id})"
                    );
                    highest_id = id;
                    expected_pending.push(id);
                }
                2 => {
                    let ack_id = tc
                        .draw(gs::integers::<u64>().max_value(highest_id + 2));
                    outbox.taken(ack_id);
                    expected_pending.retain(|id| *id > ack_id);
                }
                _ => {
                    outbox.store(dir.path()).unwrap();
                    outbox = Outbox::load(dir.path());
                }
            }
            let actual_pending: Vec<u64> = outbox
                .pending()
                .map(|u| match u {
                    heiko_remote::Up::Up { id, .. } => id,
                    other => panic!("unexpected pending frame {other:?}"),
                })
                .collect();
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
