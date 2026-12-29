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
        OutboxDurability,
        PairedSession,
        PairingState,
        RemoteMachine,
        RemoteOut,
        SaveId,
        SessionFailure,
        SessionState,
        TRIES,
        computer_of,
        decode_down,
        failure_message,
        newest_pending,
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

    use heiko_remote::{Credentials, DotContext, Fingerprint, outbox::Outbox};

    use super::{driver::OutboxWriter, *};
    use crate::{
        WorkspaceEvent,
        pairing::PairRequest,
        phones::PhoneUp,
        test_support::{
            credentials as test_credentials,
            default_credentials,
            replica,
        },
    };

    /// What a session the phone replaced says, as when it paired with
    /// another computer, is dropped: that it was revoked would forget the
    /// new pairing. So is what a pairing attempt it cancelled or replaced
    /// was about to say.
    #[test]
    fn news_from_a_session_or_pairing_gone_is_dropped() {
        let creds_a = test_credentials(1, "desk-a", 1);
        let creds_b = Credentials {
            host_id: replica(2),
            host: "desk-b".into(),
            ..creds_a.clone()
        };
        let (mut machine, _) = boot_phone(Some(creds_a), phone_outbox(9));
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
        let credentials = test_credentials(3, "desk", 7);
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

    type SaveReports = std::sync::mpsc::Receiver<(SaveId, Result<(), String>)>;

    fn report_channel() -> (driver::SaveReport, SaveReports) {
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        let report: driver::SaveReport = Arc::new(move |save, result| {
            let _ = tx.lock().unwrap().send((save, result));
        });
        (report, rx)
    }

    /// Real-filesystem contract of the writer half of
    /// [`DriverCommand::SaveOutbox`]: it reports a save only once the
    /// snapshot is on disk, reports a failed write as `Err` with nothing
    /// written, and reports a queued burst as its newest save.
    #[test]
    fn outbox_writer_reports_saves_only_once_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let (gate_tx, gate_rx) =
            std::sync::mpsc::channel::<std::io::Result<()>>();
        let gate_rx = Arc::new(std::sync::Mutex::new(gate_rx));
        let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
        let save_dir = dir.path().to_owned();
        let (report, reports) = report_channel();
        let mut writer = OutboxWriter::start_with_store(
            &runtime,
            move |latest| {
                let gate_rx = Arc::clone(&gate_rx);
                let started_tx = started_tx.clone();
                let save_dir = save_dir.clone();
                async move {
                    let _ = started_tx.send(());
                    let verdict = tokio::task::spawn_blocking(move || {
                        gate_rx.lock().unwrap().recv().unwrap()
                    })
                    .await
                    .unwrap();
                    verdict?;
                    latest.store_async(&save_dir).await
                }
            },
            report,
        );

        let mut outbox = phone_outbox(11);
        outbox.push(heiko_remote::Payload::encode(&"one").unwrap());
        writer.save(SaveId(1), outbox.clone());
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(
            reports.recv_timeout(Duration::from_millis(50)).is_err(),
            "no report while the write is still running"
        );
        assert!(Outbox::load_existing(dir.path()).is_none());

        // Queue two saves behind the running one, then let all writes run.
        outbox.push(heiko_remote::Payload::encode(&"two").unwrap());
        writer.save(SaveId(2), outbox.clone());
        outbox.push(heiko_remote::Payload::encode(&"three").unwrap());
        writer.save(SaveId(3), outbox.clone());
        gate_tx
            .send(Err(std::io::Error::other("disk full")))
            .unwrap();
        let (save, result) =
            reports.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(save, SaveId(1));
        assert!(result.is_err(), "a failed write reports Err");
        assert!(Outbox::load_existing(dir.path()).is_none());

        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        gate_tx.send(Ok(())).unwrap();
        let (save, result) =
            reports.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(save, SaveId(3), "a coalesced burst reports its newest");
        assert_eq!(result, Ok(()));
        assert_eq!(Outbox::load_existing(dir.path()), Some(outbox));
        writer.flush();
    }

    fn phone_outbox(byte: u8) -> Outbox {
        Outbox::with_replica(replica(byte))
    }

    fn boot_phone(
        creds: Option<Credentials>,
        outbox: Outbox,
    ) -> (RemoteMachine, MachineStep) {
        RemoteMachine::boot("phone".into(), creds, outbox, None)
    }

    /// A machine booted with credentials and connected on `conn_id`.
    fn connected_machine(conn_id: u64) -> RemoteMachine {
        let (mut machine, _) =
            boot_phone(Some(default_credentials()), phone_outbox(9));
        let from = From::Session(machine.session_gen());
        machine.handle(MachineEvent::SessionConnected {
            from,
            conn_id,
            executed: DotContext::new(),
        });
        machine
    }

    #[test]
    fn local_folders_never_enter_the_phone_outbox() {
        let mut machine = connected_machine(1);
        let step = machine.handle(MachineEvent::Workspace(
            WorkspaceEvent::AddLocalRepo {
                request: crate::RequestId::fresh(),
                folder: "/private".into(),
            },
        ));
        assert!(step.commands.is_empty());
        assert_eq!(saves(&edit(&mut machine, 1)).len(), 1);
    }

    fn edit(machine: &mut RemoteMachine, n: u64) -> MachineStep {
        machine.handle(MachineEvent::SendUp(PhoneUp::Name(format!("edit-{n}"))))
    }

    fn saves(step: &MachineStep) -> Vec<(SaveId, Outbox)> {
        step.commands
            .iter()
            .filter_map(|c| match c {
                DriverCommand::SaveOutbox { save, snapshot } => {
                    Some((*save, snapshot.clone()))
                }
                _ => None,
            })
            .collect()
    }

    fn sent(step: &MachineStep) -> Vec<(u64, u64)> {
        step.commands
            .iter()
            .filter_map(|c| match c {
                DriverCommand::SendUps { conn_id, ups } => Some(
                    ups.iter()
                        .filter_map(heiko_remote::Up::id)
                        .map(|id| (*conn_id, id))
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            })
            .flatten()
            .collect()
    }

    /// Regression for #67 at the #84 seam: the first outbox write fails, the
    /// second succeeds, and both edits leave on the live connection in
    /// order, without a reconnect; nothing leaves before its save.
    #[test]
    fn first_outbox_write_fails_second_succeeds_both_edits_sent_in_order() {
        let mut machine = connected_machine(7);
        let first = edit(&mut machine, 1);
        let [(save1, _)] = saves(&first)[..] else {
            panic!("one save per edit: {first:?}");
        };
        assert!(sent(&first).is_empty(), "nothing leaves before its save");

        let failed = machine.handle(MachineEvent::OutboxSaved {
            save: save1,
            result: Err("disk full".into()),
        });
        assert!(sent(&failed).is_empty(), "a failed save sends nothing");
        assert!(
            failed
                .outs
                .iter()
                .any(|o| matches!(o, RemoteOut::Alert { .. }))
        );
        assert!(
            failed
                .commands
                .iter()
                .any(|c| matches!(c, DriverCommand::WaitSaveRetry { .. }))
        );

        let second = edit(&mut machine, 2);
        let [(save2, ref snapshot)] = saves(&second)[..] else {
            panic!("one save per edit: {second:?}");
        };
        assert_eq!(snapshot.len(), 2, "the snapshot keeps the failed edit");
        let saved = machine.handle(MachineEvent::OutboxSaved {
            save: save2,
            result: Ok(()),
        });
        assert_eq!(sent(&saved), vec![(7, 1), (7, 2)]);

        // A later cumulative ACK prunes both; nothing is sent twice.
        let acked = machine.handle(MachineEvent::SessionDown {
            from: From::Session(machine.session_gen()),
            cursor: None,
            down: heiko_remote::Down::Ack { up: 2 },
        });
        assert!(sent(&acked).is_empty());
        assert!(machine.outbox().is_empty());
    }

    /// A save completion that arrives late, after the connection it was
    /// meant for is gone, sends on the connection live now; one covered by a
    /// newer save, or delivered twice, changes nothing.
    #[test]
    fn delayed_duplicate_and_covered_save_completions_are_inert() {
        let mut machine = connected_machine(3);
        let s1 = saves(&edit(&mut machine, 1))[0].0;
        let s2 = saves(&edit(&mut machine, 2))[0].0;
        // The driver coalesced both and reports the newest.
        let both = machine.handle(MachineEvent::OutboxSaved {
            save: s2,
            result: Ok(()),
        });
        assert_eq!(sent(&both), vec![(3, 1), (3, 2)]);
        for stale in [s1, s2] {
            let again = machine.handle(MachineEvent::OutboxSaved {
                save: stale,
                result: Err("late".into()),
            });
            assert!(again.is_empty(), "stale completion {stale:?}: {again:?}");
        }

        // Reconnect: the pending edits go out again on the new connection,
        // before the acknowledge-pruned snapshot is stored.
        let s3 = saves(&edit(&mut machine, 3))[0].0;
        let from = From::Session(machine.session_gen());
        machine.handle(MachineEvent::SessionDisconnected { from });
        machine.handle(MachineEvent::SessionRetryReady { from });
        let resumed = machine.handle(MachineEvent::SessionConnected {
            from,
            conn_id: 4,
            executed: DotContext::new(),
        });
        assert_eq!(sent(&resumed), vec![(4, 1), (4, 2)]);
        let late = machine.handle(MachineEvent::OutboxSaved {
            save: s3,
            result: Ok(()),
        });
        assert_eq!(sent(&late), vec![(4, 3)]);
    }

    /// A failed save is written again when its retry timer fires, and only
    /// then are its edits sent.
    #[test]
    fn failed_save_retries_on_timer_and_then_sends() {
        let mut machine = connected_machine(1);
        let s1 = saves(&edit(&mut machine, 1))[0].0;
        machine.handle(MachineEvent::OutboxSaved {
            save: s1,
            result: Err("disk full".into()),
        });
        assert_eq!(machine.durability().failures(), 1);
        let retry = machine.handle(MachineEvent::OutboxRetryReady {
            generation: machine.save_retry_generation(),
        });
        let [(s2, _)] = saves(&retry)[..] else {
            panic!("retry writes again: {retry:?}");
        };
        assert!(sent(&retry).is_empty());
        let ok = machine.handle(MachineEvent::OutboxSaved {
            save: s2,
            result: Ok(()),
        });
        assert_eq!(sent(&ok), vec![(1, 1)]);
        assert_eq!(machine.durability().failures(), 0);
        assert!(
            machine
                .handle(MachineEvent::OutboxRetryReady {
                    generation: machine.save_retry_generation()
                })
                .is_empty(),
            "a retry with nothing failed writes nothing"
        );
    }

    #[derive(Debug, Clone, Copy)]
    enum DurableOp {
        Edit,
        Complete { newest: bool, ok: bool },
        Ack,
        Reconnect,
        RetryTimer,
        Restart,
    }

    hegel::pretty_print_as_debug!(DurableOp);

    /// Model of the #84 seam over the production [`RemoteMachine`]: edits,
    /// delayed / coalesced / failed save completions, cumulative host ACKs,
    /// reconnects, retry timers, and a crash that reboots from the last
    /// stored snapshot. Every frame sent is in a stored snapshot; on each
    /// connection the host receives requests without a gap; and every edit
    /// reaches the host once the faults stop.
    #[hegel::test(test_cases = 300)]
    fn outbox_durability_model_never_sends_unstored_or_skips_an_edit(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let ops = tc.draw(
            gs::vecs(gs::sampled_from(vec![
                DurableOp::Edit,
                DurableOp::Edit,
                DurableOp::Complete {
                    newest: false,
                    ok: true,
                },
                DurableOp::Complete {
                    newest: true,
                    ok: true,
                },
                DurableOp::Complete {
                    newest: false,
                    ok: false,
                },
                DurableOp::Ack,
                DurableOp::Reconnect,
                DurableOp::RetryTimer,
                DurableOp::Restart,
            ]))
            .max_size(40),
        );

        struct World {
            machine: RemoteMachine,
            conn: u64,
            queued: std::collections::VecDeque<(SaveId, Outbox)>,
            /// `outbox.cbor` as last committed.
            disk: Outbox,
            /// The newest request any committed snapshot held.
            stored_high: u64,
            /// What the host received, per connection.
            host: std::collections::BTreeMap<u64, Vec<u64>>,
            /// Highest id the host took (it ACKs cumulatively).
            taken: u64,
            pushed: Vec<u64>,
        }

        impl World {
            fn absorb(&mut self, step: MachineStep) {
                for command in step.commands {
                    match command {
                        DriverCommand::SaveOutbox { save, snapshot } => {
                            self.queued.push_back((save, snapshot));
                        }
                        DriverCommand::SendUps { conn_id, ups } => {
                            if conn_id != self.conn {
                                continue;
                            }
                            let got = self.host.entry(conn_id).or_default();
                            for up in ups {
                                let id = up.id().unwrap();
                                assert!(
                                    self.stored_high >= id,
                                    "sent #{id} before a stored snapshot held it"
                                );
                                if let Some(&prev) = got.last() {
                                    assert_eq!(
                                        id,
                                        prev + 1,
                                        "gap on {conn_id}"
                                    );
                                } else {
                                    assert!(
                                        id <= self.taken + 1,
                                        "first frame #{id} on {conn_id} skips \
                                         #{}",
                                        self.taken + 1
                                    );
                                }
                                got.push(id);
                            }
                        }
                        _ => {}
                    }
                }
            }

            fn reconnect(&mut self) {
                let from = From::Session(self.machine.session_gen());
                let step = self
                    .machine
                    .handle(MachineEvent::SessionDisconnected { from });
                self.absorb(step);
                let step = self
                    .machine
                    .handle(MachineEvent::SessionRetryReady { from });
                self.absorb(step);
                self.conn += 1;
                let mut executed = DotContext::new();
                let replica = self.machine.outbox().replica();
                for id in 1..=self.taken {
                    executed.insert(heiko_remote::Dot::new(replica, id));
                }
                let step =
                    self.machine.handle(MachineEvent::SessionConnected {
                        from,
                        conn_id: self.conn,
                        executed,
                    });
                self.absorb(step);
            }

            fn complete(&mut self, newest: bool, ok: bool) {
                let Some(mut next) = self.queued.pop_front() else {
                    return;
                };
                if newest {
                    while let Some(more) = self.queued.pop_front() {
                        next = more;
                    }
                }
                let (save, snapshot) = next;
                if ok {
                    self.stored_high =
                        self.stored_high.max(newest_pending(&snapshot));
                    self.disk = snapshot;
                }
                let result = if ok { Ok(()) } else { Err("disk".into()) };
                let step = self
                    .machine
                    .handle(MachineEvent::OutboxSaved { save, result });
                self.absorb(step);
            }

            fn ack(&mut self) {
                let Some(&top) =
                    self.host.get(&self.conn).and_then(|got| got.last())
                else {
                    return;
                };
                self.taken = self.taken.max(top);
                let from = From::Session(self.machine.session_gen());
                let step = self.machine.handle(MachineEvent::SessionDown {
                    from,
                    cursor: None,
                    down: heiko_remote::Down::Ack { up: self.taken },
                });
                self.absorb(step);
            }
        }

        let mut world = World {
            machine: connected_machine(1),
            conn: 1,
            queued: Default::default(),
            disk: phone_outbox(9),
            stored_high: 0,
            host: Default::default(),
            taken: 0,
            pushed: Vec::new(),
        };
        let mut n = 0;
        for op in ops {
            match op {
                DurableOp::Edit => {
                    n += 1;
                    let step = edit(&mut world.machine, n);
                    world.pushed.push(newest_pending(world.machine.outbox()));
                    world.absorb(step);
                }
                DurableOp::Complete { newest, ok } => {
                    world.complete(newest, ok);
                }
                DurableOp::Ack => world.ack(),
                DurableOp::Reconnect => world.reconnect(),
                DurableOp::RetryTimer => {
                    let step =
                        world.machine.handle(MachineEvent::OutboxRetryReady {
                            generation: world.machine.save_retry_generation(),
                        });
                    world.absorb(step);
                }
                DurableOp::Restart => {
                    // Crash: memory and queued writes are gone; boot again
                    // from the committed bytes only.
                    world.queued.clear();
                    let stored = world.disk.clone();
                    world.pushed.retain(|id| *id <= world.stored_high);
                    let (machine, step) =
                        boot_phone(Some(default_credentials()), stored);
                    world.machine = machine;
                    world.absorb(step);
                    world.conn += 1;
                    let from = From::Session(world.machine.session_gen());
                    let mut executed = DotContext::new();
                    let replica = world.machine.outbox().replica();
                    for id in 1..=world.taken {
                        executed.insert(heiko_remote::Dot::new(replica, id));
                    }
                    let step =
                        world.machine.handle(MachineEvent::SessionConnected {
                            from,
                            conn_id: world.conn,
                            executed,
                        });
                    world.absorb(step);
                }
            }
        }

        // Faults stop: every write succeeds, the host ACKs what it got.
        for _ in 0..4 {
            let step = world.machine.handle(MachineEvent::OutboxRetryReady {
                generation: world.machine.save_retry_generation(),
            });
            world.absorb(step);
            while !world.queued.is_empty() {
                world.complete(false, true);
            }
            world.ack();
        }
        let received: std::collections::BTreeSet<u64> =
            world.host.values().flatten().copied().collect();
        for id in &world.pushed {
            assert!(
                received.contains(id),
                "edit #{id} never reached the host: {:?}",
                world.host
            );
        }
        assert!(world.machine.outbox().is_empty());
    }

    /// Regression for #64: delivering valid seq N, an outer-valid but
    /// unreadable numbered payload N+1, then a valid payload N+2 must NOT
    /// advance the replay cursor past N (reconnect must resume from N, never
    /// claiming N+1 or N+2 were applied) and must surface an actionable
    /// incompatibility error.
    #[test]
    fn unreadable_numbered_update_does_not_advance_cursor_past_last_valid() {
        let feed = replica(7);
        let mut machine = connected_machine(1);
        let session = From::Session(machine.session_gen());

        // Seq 10: valid numbered update.
        let valid_n = heiko_remote::Payload::encode(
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
        let valid_n2 =
            heiko_remote::Payload::encode(&crate::update::HostUpdate::Titled {
                run: heiko_agent::tool::RunId("r1".into()),
                title: "after gap".into(),
            })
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
        let feed = replica(8);
        let mut machine = connected_machine(1);
        let session = From::Session(machine.session_gen());

        let good_body = heiko_remote::Payload::encode(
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

        let feed = replica(11);
        let mut machine = connected_machine(1);
        let session = From::Session(machine.session_gen());

        let flags: Vec<bool> =
            tc.draw(gs::vecs(gs::booleans()).min_size(1).max_size(15));
        let mut expected_cursor: Option<heiko_remote::FeedCursor> = None;
        let mut hit_unreadable = false;

        for (idx, is_valid) in flags.into_iter().enumerate() {
            let seq = (idx as u64) + 1;
            let cursor = heiko_remote::FeedCursor { feed, seq };
            let body = if is_valid {
                heiko_remote::Payload::encode(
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
        let feed = replica(12);
        let mut machine = connected_machine(1);
        let session = From::Session(machine.session_gen());

        let run_id = heiko_agent::tool::RunId("run-live".into());
        let updates = [
            crate::update::HostUpdate::Event(
                heiko_agent::event::RunEvent::TextDelta {
                    run: run_id.clone(),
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
            let body = heiko_remote::Payload::encode(&update).unwrap();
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
        let mut hlc = heiko_crdt::dot::HlcClock::new(replica(5));

        let updates_count =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(10));
        for i in 0..updates_count {
            let update = match tc.draw(gs::integers::<u8>().max_value(7)) {
                0 => crate::update::HostUpdate::Event(RunEvent::TextDelta {
                    run: run_id.clone(),
                    delta: format!("tok-{i}"),
                }),
                1 => crate::update::HostUpdate::Event(RunEvent::RunEnd {
                    run: run_id.clone(),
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
                    request: crate::RequestId::fresh(),
                },
                5 => crate::update::HostUpdate::Titled {
                    run: run_id.clone(),
                    title: format!("chat-{i}"),
                },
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
            synced.apply_update(&mut hlc, 1_000 + i as u64, &update);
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
                        heiko_remote::Payload::encode(&(step as u64)).unwrap();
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

        fn record_host_exec(
            host_executed: &mut DotContext,
            execution_counts: &mut BTreeMap<(ReplicaId, u64), usize>,
            host_class_b: &mut ClassBMerkle,
            replica: ReplicaId,
            id: u64,
            bytes: Vec<u8>,
        ) {
            let dot = Dot {
                replica,
                counter: id,
            };
            if !host_executed.contains(dot) {
                host_executed.insert(dot);
                *execution_counts.entry((replica, id)).or_insert(0) += 1;
                let run_key = format!("{replica:?}-{id}");
                host_class_b.runs.insert(run_key.into_bytes(), bytes);
            }
        }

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
                    let ts = phones[p].clock.tick(
                        heiko_crdt::WallNanos::from_nanos(1_000 + step as u64),
                    );
                    phones[p].crdt.set_ui(
                        "heiko-goal",
                        &key,
                        Some(val),
                        replica,
                        ts,
                    );
                    let body =
                        heiko_remote::Payload::encode(&(p as u64, step as u64))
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
                    record_host_exec(
                        &mut host_executed,
                        &mut execution_counts,
                        &mut host_class_b,
                        replica,
                        id,
                        bytes,
                    );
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
                    record_host_exec(
                        &mut host_executed,
                        &mut execution_counts,
                        &mut host_class_b,
                        replica,
                        id,
                        body.as_ref().to_vec(),
                    );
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

            for domain in [Domain::Catalog, Domain::Runs] {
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
        }
    }
}

/// The phone's Outbox (ADR 0081): what waits for the computer, as the
/// interface is told it, against a model of the outbox.
#[cfg(test)]
mod outbox_view_tests {
    use hegel::{TestCase, generators as gs};
    use heiko_remote::{DotContext, Down, outbox::Outbox};

    use super::*;
    use crate::{
        HostCommand,
        WorkspaceEvent,
        pairing::{PairRequest, PairingUpdate, Waiting},
        test_support::{default_credentials, replica, run_id},
    };

    /// Handles `event` as the phone does with a disk that stores every
    /// save: each save the step asks for completes, and what that sends
    /// joins the step.
    fn handle(machine: &mut RemoteMachine, event: MachineEvent) -> MachineStep {
        let mut step = machine.handle(event);
        let mut next = 0;
        while next < step.commands.len() {
            if let DriverCommand::SaveOutbox { save, .. } = step.commands[next]
            {
                let saved = machine.handle(MachineEvent::OutboxSaved {
                    save,
                    result: Ok(()),
                });
                step.outs.extend(saved.outs);
                step.commands.extend(saved.commands);
            }
            next += 1;
        }
        step
    }

    fn boot(outbox: Outbox) -> RemoteMachine {
        RemoteMachine::boot(
            "phone".into(),
            Some(default_credentials()),
            outbox,
            None,
        )
        .0
    }

    fn stop(run: &str) -> MachineEvent {
        MachineEvent::Workspace(WorkspaceEvent::Command(HostCommand::Cancel {
            run: run_id(run),
        }))
    }

    fn connect(machine: &mut RemoteMachine, conn_id: u64) -> MachineStep {
        let from = From::Session(machine.session_gen());
        handle(
            machine,
            MachineEvent::SessionConnected {
                from,
                conn_id,
                executed: DotContext::new(),
            },
        )
    }

    fn disconnect(machine: &mut RemoteMachine) -> MachineStep {
        let from = From::Session(machine.session_gen());
        handle(machine, MachineEvent::SessionDisconnected { from })
    }

    fn ack(machine: &mut RemoteMachine, up: u64) -> MachineStep {
        let from = From::Session(machine.session_gen());
        handle(
            machine,
            MachineEvent::SessionDown {
                from,
                cursor: None,
                down: Down::Ack { up },
            },
        )
    }

    #[test]
    fn a_new_baseline_releases_only_acknowledged_actions_without_a_receipt() {
        use heiko_remote::{FeedCursor, Payload};
        use heiko_ui_client::operation::OperationId;

        use crate::update::HostUpdate;

        let mut machine = boot(Outbox::with_replica(replica(9)));
        connect(&mut machine, 1);
        let lost = OperationId::new();
        let replayed = OperationId::new();
        let waiting = OperationId::new();
        for request in [replayed, lost, waiting] {
            handle(
                &mut machine,
                MachineEvent::Workspace(WorkspaceEvent::Command(
                    HostCommand::PluginAct {
                        plugin: "tracker".into(),
                        action: serde_json::json!({"edit":1}),
                        setup_scope: None,
                        request: Some(request),
                    },
                )),
            );
        }
        let uncertain = |step: MachineStep| {
            step.outs
                .into_iter()
                .filter_map(|out| match out {
                    RemoteOut::Unconfirmed { plugin, request } => {
                        Some((plugin, request))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        // The second acknowledgement was lost. The host identifies that
        // operation as executed at handshake. No retry, even before replay.
        assert!(uncertain(ack(&mut machine, 1)).is_empty());
        disconnect(&mut machine);
        let from = From::Session(machine.session_gen());
        handle(&mut machine, MachineEvent::SessionRetryReady { from });
        let from = From::Session(machine.session_gen());
        let mut executed = DotContext::new();
        for id in [1, 2] {
            executed
                .insert(heiko_remote::Dot::new(machine.outbox().replica(), id));
        }
        let connected = handle(
            &mut machine,
            MachineEvent::SessionConnected {
                from,
                conn_id: 2,
                executed,
            },
        );
        assert!(uncertain(connected).is_empty());
        let mut receive = |seq, down| {
            uncertain(handle(
                &mut machine,
                MachineEvent::SessionDown {
                    from,
                    cursor: Some(FeedCursor {
                        feed: replica(7),
                        seq,
                    }),
                    down,
                },
            ))
        };
        for (seq, plugin, request) in
            [(1, "other", lost), (2, "tracker", replayed)]
        {
            let receipt = HostUpdate::plugin_action_finished(
                plugin.into(),
                request,
                None,
            );
            assert!(
                receive(
                    seq,
                    Down::Message {
                        seq,
                        body: Payload::encode(&receipt).unwrap()
                    }
                )
                .is_empty()
            );
        }
        let snapshot = |seq| Down::Snapshot {
            seq,
            bodies: vec![
                Payload::encode(&HostUpdate::Snapshot(Box::default())).unwrap(),
            ],
        };
        assert_eq!(receive(5, snapshot(5)), [("tracker".to_owned(), lost)]);
        assert!(receive(6, snapshot(6)).is_empty());
        assert_eq!(
            machine
                .outbox()
                .entries()
                .map(|(id, _)| id)
                .collect::<Vec<_>>(),
            [3]
        );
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
            let step = handle(&mut self.machine, stop(&format!("run-{run}")));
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
            let from = From::Session(self.machine.session_gen());
            let step = if tc.draw(gs::booleans()) {
                handle(
                    &mut self.machine,
                    MachineEvent::SessionRetryReady { from },
                )
            } else {
                handle(
                    &mut self.machine,
                    MachineEvent::Workspace(WorkspaceEvent::Pair(
                        PairRequest::Retry,
                    )),
                )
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
            let step = handle(
                &mut self.machine,
                MachineEvent::Workspace(WorkspaceEvent::Pair(
                    PairRequest::Discard(id),
                )),
            );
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
        let machine = boot(Outbox::with_replica(replica(9)));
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
        let mut machine = boot(Outbox::with_replica(replica(9)));
        handle(&mut machine, stop("a"));
        handle(&mut machine, stop("b"));
        for conn in 1..=3 {
            connect(&mut machine, conn);
            disconnect(&mut machine);
            let from = From::Session(machine.session_gen());
            handle(&mut machine, MachineEvent::SessionRetryReady { from });
        }
        let sends: Vec<(u64, u32)> =
            machine.waiting().iter().map(|w| (w.id, w.sends)).collect();
        assert_eq!(sends, [(1, 3), (2, 3)]);

        let step = handle(
            &mut machine,
            MachineEvent::Workspace(WorkspaceEvent::Pair(
                PairRequest::Discard(1),
            )),
        );
        assert_eq!(told(&step).unwrap().len(), 1);
        let step = connect(&mut machine, 4);
        let sent: Vec<u64> = step
            .commands
            .iter()
            .filter_map(|c| match c {
                DriverCommand::SendUps { ups: frames, .. } => {
                    Some(frames.iter().map(|frame| frame.id().unwrap_or(0)))
                }
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(sent, [2], "the discarded request is never sent again");
        ack(&mut machine, 2);
        assert!(machine.waiting().is_empty());
    }

    #[test]
    fn a_missing_outbox_cannot_restore_another_computers_drafts() {
        use crate::{
            class_b::PersistedReplica,
            workspace::headless::HeadlessWorkspace,
        };
        let computer = default_credentials();
        let host = Some(computer.host_id);
        let dir = tempfile::tempdir().unwrap();
        let workspace = HeadlessWorkspace::new(replica(2));
        for saved_host in [Some(replica(5)), None, host] {
            workspace
                .persisted_replica(saved_host)
                .store(dir.path())
                .unwrap();
            let saved = PersistedReplica::load(dir.path())
                .expect("read the offline workspace");
            let (_, step) = RemoteMachine::boot(
                "phone".into(),
                Some(computer.clone()),
                Outbox::with_replica(replica(4)),
                Some(saved),
            );
            let matches = saved_host == host;
            assert_eq!(
                step.outs
                    .iter()
                    .any(|out| matches!(out, RemoteOut::RestoreReplica(_))),
                matches
            );
            assert_eq!(
                step.outs.contains(&RemoteOut::ResetWorkspace),
                !matches
            );
            assert_eq!(
                step.commands
                    .iter()
                    .any(|cmd| matches!(cmd, DriverCommand::DeleteReplica)),
                !matches
            );
        }
    }

    /// Requests made for another computer are dropped when the phone
    /// pairs with a new one, and the person is told how many.
    #[test]
    fn requests_for_another_computer_are_dropped_with_an_alert() {
        let mut outbox = Outbox::with_replica(replica(9));
        outbox.bind_host(replica(5));
        outbox.push(heiko_remote::Payload::encode(&"x").unwrap());
        outbox.push(heiko_remote::Payload::encode(&"y").unwrap());
        let (machine, step) = RemoteMachine::boot(
            "phone".into(),
            Some(default_credentials()),
            outbox,
            None,
        );
        assert!(machine.waiting().is_empty());
        assert!(
            matches!(step.outs.first(), Some(RemoteOut::ResetWorkspace)),
            "reset must precede the discarded work alert"
        );
        assert!(step.outs.iter().any(|out| matches!(
            out,
            RemoteOut::Alert { title, .. } if title == "2 requests were not sent"
        )));
    }
}
