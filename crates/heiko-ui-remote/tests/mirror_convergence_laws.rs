//! Host ↔ Phone mirror convergence laws (Law #3):
//!
//! Under arbitrary interleavings of:
//! - Host Class B updates (`Run`, `Event`, `TurnEnd`, `RunEnd`)
//! - Concurrent Host & Phone Class A edits (UI toggles, collaborative
//!   drafts, closed runs, hidden repos)
//! - Disconnects where Phone keeps editing offline
//! - Duplicate and out-of-order delta delivery on reconnect
//! - Host reconnect `Snapshot` arriving before Phone's outbox flushes
//!
//! Both `Workspace` instances converge to the exact same `Synced` state
//! (both `crdt` and projected `ui_state`/`closed`/`runs`), and offline
//! Phone edits on disjoint keys are never clobbered by a Host `Snapshot`.

use std::sync::{Arc, Once};

use gpui::{TestAppContext, VisualTestContext, px, size};
use hegel::generators as gs;
use heiko_agent::{
    event::{RunEvent, StopReason},
    tool::RunId,
};
use heiko_ai::message::Usage;
use heiko_crdt::{HlcClock, ReplicaId};
use heiko_ui_remote::{
    Workspace,
    catalog::Catalog,
    class_a::ClassAState,
    update::HostUpdate,
    view::RunView,
};
use serde_json::json;

static PLUGINS: Once = Once::new();

fn install_plugins() {
    PLUGINS.call_once(|| {
        if !heiko_ui_remote::plugins::installed() {
            heiko_ui_remote::plugins::install(heiko_plugins::plugins());
        }
    });
}

fn open_workspace(
    cx: &mut TestAppContext,
) -> (gpui::Entity<Workspace>, VisualTestContext) {
    install_plugins();
    cx.update(heiko_ui_kit::init);
    let window = cx.open_window(size(px(1200.), px(800.)), |window, cx| {
        Workspace::new("heiko", Vec::new(), Catalog::default(), window, cx)
    });
    let entity = window.entity(cx).expect("workspace entity");
    let vcx = VisualTestContext::from_window(window.into(), cx);
    (entity, vcx)
}

#[test]
fn host_and_phone_converge_across_disconnects_and_reordered_deltas() {
    hegel::hegel(|tc| {
        let mut host_app = TestAppContext::single();
        let (host_ws, mut host_cx) = open_workspace(&mut host_app);

        let mut phone_app = TestAppContext::single();
        let (phone_ws, mut phone_cx) = open_workspace(&mut phone_app);

        let host_replica = ReplicaId::from_bytes([1; 16]);
        let phone_replica = ReplicaId::from_bytes([2; 16]);
        let mut host_clock = HlcClock::new(host_replica);
        let mut phone_clock = HlcClock::new(phone_replica);
        let mut host_crdt = ClassAState::new();
        let mut phone_crdt = ClassAState::new();
        let mut time_ns: u64 = 1_000_000;

        let mut connected = true;
        let mut phone_outbox: Vec<ClassAState> = Vec::new();
        let mut next_run: usize = 0;

        // Track an offline phone-only key to verify reconnect Snapshot never clobbers it.
        let mut expected_phone_only: Option<String> = None;

        let steps = tc.draw(gs::integers::<usize>().min_value(3).max_value(18));
        for step in 0..steps {
            time_ns += 1_000;
            let op = tc.draw(gs::integers::<u8>().min_value(0).max_value(6));
            match op {
                // 0: Host starts a new run (Class B).
                0 => {
                    let run_id = RunId(Arc::from(format!("r-{next_run}")));
                    next_run += 1;
                    let mut view = RunView::new(
                        run_id,
                        format!("Run {next_run}"),
                        "heiko",
                        "gpt-5",
                    );
                    view.push_user(format!("hi {step}"));
                    let upd = HostUpdate::Run(Box::new(view));
                    host_ws.update(&mut host_cx, |ws, cx| {
                        ws.apply(upd.clone(), cx)
                    });
                    if connected {
                        phone_ws
                            .update(&mut phone_cx, |ws, cx| ws.apply(upd, cx));
                    }
                }
                // 1: Host streams a turn on the latest run (Class B).
                1 if next_run > 0 => {
                    let run_id =
                        RunId(Arc::from(format!("r-{}", next_run - 1)));
                    let events = [
                        HostUpdate::Event(RunEvent::TurnStart {
                            run: run_id.clone(),
                            turn: (step as u32) + 1,
                        }),
                        HostUpdate::Event(RunEvent::TextDelta {
                            run: run_id.clone(),
                            parent: None,
                            delta: format!("step-{step}"),
                        }),
                        HostUpdate::Event(RunEvent::TurnEnd {
                            run: run_id.clone(),
                            turn: (step as u32) + 1,
                            usage: Usage::default(),
                        }),
                    ];
                    for ev in events {
                        host_ws.update(&mut host_cx, |ws, cx| {
                            ws.apply(ev.clone(), cx)
                        });
                        if connected {
                            phone_ws.update(&mut phone_cx, |ws, cx| {
                                ws.apply(ev, cx)
                            });
                        }
                    }
                }
                // 2: Host edits a shared Class A UI toggle.
                2 => {
                    let key = format!(
                        "panel-{}.open",
                        tc.draw(gs::integers::<u8>().min_value(0).max_value(2))
                    );
                    let val = json!(tc.draw(gs::booleans()));
                    let stamp = host_clock.tick(time_ns);
                    let delta = host_crdt.set_ui(
                        "heiko-todo",
                        key,
                        Some(val),
                        host_replica,
                        stamp,
                    );
                    host_ws.update(&mut host_cx, |ws, cx| {
                        ws.apply(
                            HostUpdate::ClassADelta(Box::new(delta.clone())),
                            cx,
                        )
                    });
                    if connected {
                        phone_ws.update(&mut phone_cx, |ws, cx| {
                            ws.apply(
                                HostUpdate::ClassADelta(Box::new(delta)),
                                cx,
                            )
                        });
                    }
                }
                // 3: Phone edits a shared Class A UI toggle (possibly offline!).
                3 => {
                    let key = format!(
                        "panel-{}.open",
                        tc.draw(gs::integers::<u8>().min_value(0).max_value(2))
                    );
                    let val = json!(tc.draw(gs::booleans()));
                    let stamp = phone_clock.tick(time_ns + 500);
                    let delta = phone_crdt.set_ui(
                        "heiko-todo",
                        key,
                        Some(val),
                        phone_replica,
                        stamp,
                    );
                    phone_ws.update(&mut phone_cx, |ws, cx| {
                        ws.apply(
                            HostUpdate::ClassADelta(Box::new(delta.clone())),
                            cx,
                        )
                    });
                    if connected {
                        host_ws.update(&mut host_cx, |ws, cx| {
                            ws.apply(
                                HostUpdate::ClassADelta(Box::new(delta)),
                                cx,
                            )
                        });
                    } else {
                        phone_outbox.push(delta);
                    }
                }
                // 4: Phone edits a phone-only draft key (even while offline).
                4 => {
                    let text = format!("offline-draft-{step}");
                    let stamp = phone_clock.tick(time_ns + 700);
                    let delta = phone_crdt.set_ui(
                        "heiko-todo",
                        "phone-only.draft",
                        Some(json!(text)),
                        phone_replica,
                        stamp,
                    );
                    expected_phone_only = Some(text);
                    phone_ws.update(&mut phone_cx, |ws, cx| {
                        ws.apply(
                            HostUpdate::ClassADelta(Box::new(delta.clone())),
                            cx,
                        )
                    });
                    if connected {
                        host_ws.update(&mut host_cx, |ws, cx| {
                            ws.apply(
                                HostUpdate::ClassADelta(Box::new(delta)),
                                cx,
                            )
                        });
                    } else {
                        phone_outbox.push(delta);
                    }
                }
                // 5: Toggle disconnect / reconnect (with out-of-order + duplicate flush).
                5 => {
                    connected = !connected;
                    if connected {
                        // Host sends Snapshot first (must preserve phone's offline edits).
                        let snap =
                            host_ws.read_with(&host_cx, |ws, _| ws.snapshot());
                        phone_ws
                            .update(&mut phone_cx, |ws, cx| ws.apply(snap, cx));
                        // Phone flushes outbox in reverse order and duplicates the first delta.
                        if let Some(first) = phone_outbox.first().cloned() {
                            phone_outbox.push(first);
                        }
                        for delta in phone_outbox.drain(..).rev() {
                            host_ws.update(&mut host_cx, |ws, cx| {
                                ws.apply(
                                    HostUpdate::ClassADelta(Box::new(delta)),
                                    cx,
                                )
                            });
                        }
                        // Host broadcasts converged Class A state back to phone.
                        let host_state = host_ws
                            .read_with(&host_cx, |ws, _| ws.crdt().clone());
                        phone_ws.update(&mut phone_cx, |ws, cx| {
                            ws.apply(
                                HostUpdate::ClassADelta(Box::new(host_state)),
                                cx,
                            )
                        });
                    }
                }
                // 6: Host finishes a run + closes it via Class A.
                _ if next_run > 0 => {
                    let run_id =
                        RunId(Arc::from(format!("r-{}", next_run - 1)));
                    let end = HostUpdate::Event(RunEvent::RunEnd {
                        run: run_id.clone(),
                        parent: None,
                        stop: StopReason::Stop,
                        cost: 0.02,
                    });
                    let stamp = host_clock.tick(time_ns);
                    let close_delta = host_crdt.set_closed(
                        &run_id,
                        true,
                        host_replica,
                        stamp,
                    );
                    host_ws.update(&mut host_cx, |ws, cx| {
                        ws.apply(end.clone(), cx);
                        ws.apply(
                            HostUpdate::ClassADelta(Box::new(
                                close_delta.clone(),
                            )),
                            cx,
                        );
                    });
                    if connected {
                        phone_ws.update(&mut phone_cx, |ws, cx| {
                            ws.apply(end, cx);
                            ws.apply(
                                HostUpdate::ClassADelta(Box::new(close_delta)),
                                cx,
                            );
                        });
                    }
                }
                _ => {}
            }
        }

        // Final reconnect & bidirectional reconciliation.
        let snap = host_ws.read_with(&host_cx, |ws, _| ws.snapshot());
        phone_ws.update(&mut phone_cx, |ws, cx| ws.apply(snap, cx));
        for delta in phone_outbox.drain(..).rev() {
            host_ws.update(&mut host_cx, |ws, cx| {
                ws.apply(HostUpdate::ClassADelta(Box::new(delta)), cx)
            });
        }
        let host_crdt_final =
            host_ws.read_with(&host_cx, |ws, _| ws.crdt().clone());
        let phone_crdt_final =
            phone_ws.read_with(&phone_cx, |ws, _| ws.crdt().clone());
        host_ws.update(&mut host_cx, |ws, cx| {
            ws.apply(HostUpdate::ClassADelta(Box::new(phone_crdt_final)), cx)
        });
        phone_ws.update(&mut phone_cx, |ws, cx| {
            ws.apply(HostUpdate::ClassADelta(Box::new(host_crdt_final)), cx)
        });

        host_cx.run_until_parked();
        phone_cx.run_until_parked();

        let host_synced = host_ws.read_with(&host_cx, |ws, _| ws.synced());
        let phone_synced = phone_ws.read_with(&phone_cx, |ws, _| ws.synced());
        assert_eq!(host_synced, phone_synced);

        if let Some(expected) = expected_phone_only {
            assert_eq!(
                host_synced
                    .crdt
                    .draft_value("heiko-todo", "phone-only.draft"),
                Some(Some(expected.as_str()))
            );
        }
    });
}
