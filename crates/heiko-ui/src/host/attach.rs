//! Thin GPUI frontend adapter bridging a desktop [`Workspace`] to
//! [`Host::drive`]'s pure-Tokio event loop (ADR 0028).
//!
//! Every tie between heiko-ui and the toolkit is here: the host driving
//! the window's workspace, its landing forecasts
//! ([`super::forecast::ForecastPlanner`]), the window as phones mirror
//! it ([`Mirrored`]), and its notifications ([`crate::notify::Notifier`]).
//! What they decide is worked out without GPUI where it is kept.

use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    rc::Rc,
    sync::{Arc, Mutex},
};

use gpui::{
    AnyWindowHandle,
    App,
    AppContext as _,
    BorrowAppContext as _,
    Entity,
    Global,
};
use heiko_agent::{event::RunEvent, tool::RunId};
use heiko_ui_plugin::{
    app::{Feed, Sink},
    slots::Fills,
};
use tokio::sync::mpsc;

use super::{
    Host,
    driver::{HostChannels, HostOut, recv_until_closed},
    forecast::{ForecastPlanner, RunShape},
};
use crate::{
    Workspace,
    mirror::{
        Ask,
        HEARTBEAT_INTERVAL,
        Mirror,
        Mirrored,
        PhoneViewSubscriptions,
        to_phones,
        to_phones_owned,
        transient,
    },
    notify::{Notifier, Sighting, Sink as NoticeSink, Slotted},
    phones::PhoneUp,
    route::Route,
    update::HostUpdate,
    workspace::WorkspaceEvent,
};

impl Host {
    /// Wires the host to a desktop GPUI workspace: its events drive
    /// [`Host::drive`], and the host's [`HostOut`] updates drive the
    /// workspace. Loads history first.
    pub fn attach(
        self,
        workspace: &Entity<Workspace>,
        events: mpsc::UnboundedReceiver<RunEvent>,
        cx: &mut App,
    ) -> Arc<Host> {
        let (
            host,
            HostChannels {
                events_tx,
                mut updates_rx,
                mirrored,
                closed,
            },
        ) = self.drive(events);
        let attached = host.clone();

        // Seed plugins' UI state and Class A CRDT state synchronously so the
        // workspace has them immediately upon return (ADR 0045, ADR 0072).
        workspace.update(cx, |ws, cx| {
            ws.apply(HostUpdate::UiState(host.ui_state()), cx);
            let crdt = host.crdt_state();
            if !crdt.is_empty() {
                ws.apply(HostUpdate::ClassADelta(Box::new(crdt)), cx);
            }
        });

        // Finished forks say whether they would land cleanly.
        follow_forecasts(&host, workspace, cx);

        // The window as phones mirror it (heiko-phones carries it).
        if let Some(mirrored) = mirrored {
            mirrored.attach(workspace, cx);
        }

        // Forward every WorkspaceEvent into the pure-Tokio host driver.
        cx.subscribe(workspace, move |_, event: &WorkspaceEvent, _| {
            events_tx.send(event.clone());
        })
        .detach();

        // Cancel background host loops as soon as the workspace is released
        // so closed hosts never leak their Tokio runtime or SQLite threads.
        {
            let closed = closed.clone();
            cx.observe_release(workspace, move |_, _| closed.cancel())
                .detach();
        }

        // Drain HostOut updates on the GPUI thread, coalescing consecutive
        // streaming deltas into a single `workspace.update` pass.
        let workspace = workspace.downgrade();
        cx.spawn(async move |cx| {
            let mut next_out: Option<(HostOut, Option<super::Job>)> = None;
            loop {
                let (item, _guard) = match next_out.take() {
                    Some(item) => item,
                    None => match recv_until_closed(&mut updates_rx, &closed)
                        .await
                    {
                        Some(item) => item,
                        None => break,
                    },
                };
                match item {
                    HostOut::Streamed(ev)
                        if Workspace::is_streaming_delta(&ev) =>
                    {
                        let mut batch = Vec::with_capacity(8);
                        let mut guards = Vec::with_capacity(8);
                        batch.push(ev);
                        while batch.len() < 32 {
                            match updates_rx.try_recv() {
                                Ok((HostOut::Streamed(more), g))
                                    if Workspace::is_streaming_delta(&more) =>
                                {
                                    batch.push(more);
                                    guards.push(g);
                                }
                                Ok(other) => {
                                    next_out = Some(other);
                                    break;
                                }
                                Err(_) => break,
                            }
                        }
                        if workspace
                            .update(cx, |ws, cx| {
                                for ev in batch {
                                    ws.apply_streamed(ev, cx);
                                }
                            })
                            .is_err()
                        {
                            break;
                        }
                        drop(guards);
                    }
                    HostOut::Streamed(ev) => {
                        if workspace
                            .update(cx, |ws, cx| ws.apply_streamed(ev, cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                    HostOut::Update(update) => {
                        if workspace
                            .update(cx, |ws, cx| ws.apply(update, cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                    HostOut::Steer { run, text, done } => {
                        let said = workspace
                            .update(cx, |ws, cx| ws.say(&run, text, cx));
                        let Ok(said) = said else {
                            break;
                        };
                        let _ = done.send(if said {
                            Ok(())
                        } else {
                            Err(anyhow::anyhow!(
                                "That chat landed or was dropped"
                            ))
                        });
                    }
                    HostOut::OpenUrl(url) => {
                        cx.update(|cx| cx.open_url(&url));
                    }
                    HostOut::ConflictsOnMain { main, repo, files } => {
                        if let Some(hook) = host.conflicts_hook.clone() {
                            cx.update(|cx| hook(&main, &repo, &files, cx));
                        }
                    }
                }
            }
            drop(host);
        })
        .detach();

        attached
    }
}

/// Keeps the workspace's landing forecasts current: each time a
/// repository's runs change shape, its finished forks get new ones,
/// worked out on the host's runtime and shown unless overtaken
/// ([`ForecastPlanner`]).
fn follow_forecasts(
    host: &Arc<Host>,
    workspace: &Entity<Workspace>,
    cx: &mut App,
) {
    let planner: Rc<RefCell<ForecastPlanner>> = Rc::default();
    let host = host.clone();
    cx.observe(workspace, move |workspace, cx| {
        let jobs = {
            let ws = workspace.read(cx);
            let repos: Vec<String> = ws
                .catalog()
                .repos
                .iter()
                .map(|repo| repo.name.clone())
                .collect();
            planner.borrow_mut().plan(
                ws.runs_shape_version(),
                &repos,
                || run_shapes(ws),
                |repo| ws.finished_forks(repo),
            )
        };
        for job in jobs {
            host.ask_forecast(&job.repo, job.generation);
            if job.forks.is_empty() {
                continue;
            }
            let counted = host.job();
            let worker = {
                let (worker, repo) = (host.clone(), job.repo.clone());
                let (generation, forks) = (job.generation, job.forks);
                host.runtime.spawn(async move {
                    worker.forecast_forks(&repo, generation, forks).await
                })
            };
            let (planner, workspace) = (planner.clone(), workspace.downgrade());
            cx.spawn(async move |cx| {
                let _counted = counted;
                let Ok(found) = worker.await else {
                    return;
                };
                if !planner.borrow_mut().finish(&job.repo, job.generation) {
                    return;
                }
                let _ = workspace.update(cx, |ws, cx| {
                    for update in found.into_updates() {
                        ws.apply(update, cx);
                    }
                });
            })
            .detach();
        }
    })
    .detach();
}

/// The workspace's runs as forecasts see them.
fn run_shapes(ws: &Workspace) -> Vec<RunShape> {
    ws.runs()
        .iter()
        .map(|run| RunShape {
            repo: ws.repo_of(run).to_owned(),
            run: run.id.clone(),
            live: run.status.is_live(),
            closed: ws.is_closed(&run.id),
            turn: run.turn,
        })
        .collect()
}

impl Mirrored {
    /// Answers what the mirror is asked from `workspace`, and sends what
    /// it applies to the mirror's sink while it has one.
    pub fn attach(self, workspace: &Entity<Workspace>, cx: &mut App) {
        let Self { mut asked } = self;
        let sink: Rc<RefCell<Option<Sink>>> = Rc::default();
        let send = {
            let sink = Rc::clone(&sink);
            move |feed: Feed| {
                let target = sink.borrow().clone();
                if let Some(target) = target {
                    target(feed);
                }
            }
        };
        // Phones' views wait to be built again after what the host
        // applied: one rebuild for a burst of updates.
        let refreshing = Rc::new(Cell::new(false));

        // What the host applies goes to every phone; an answer to a
        // request goes to the phones there now, unnumbered and not kept.
        // After it, the views phones asked for are built again.
        let echo = send.clone();
        let echo_sink = Rc::clone(&sink);
        cx.subscribe(workspace, move |workspace, update: &HostUpdate, cx| {
            if echo_sink.borrow().is_some()
                && let Some(body) = to_phones(update)
            {
                echo(Feed {
                    body,
                    transient: transient(update),
                    target: None,
                });
            }
            if !matches!(update, HostUpdate::Views { .. })
                && !matches!(
                    update,
                    HostUpdate::Event(ev)
                        if Workspace::is_streaming_delta(ev)
                )
            {
                refresh_views(&refreshing, &echo, &workspace, cx);
            }
        })
        .detach();

        // A phone's click, command or key: carried out here, and what is
        // for its window goes back to it.
        cx.subscribe(workspace, |workspace, event: &WorkspaceEvent, cx| {
            if let WorkspaceEvent::PluginCall {
                id,
                plugin,
                origin,
                layout,
                call,
            } = event
            {
                workspace.update(cx, |ws, cx| {
                    ws.answer_call(*id, plugin, origin, *layout, call, cx)
                });
            }
        })
        .detach();

        // Periodic BLAKE3 Merkle root heartbeat while mirrored so any subtle
        // host/phone drift self-heals via `MerkleProbe`/`MerkleFetch` and
        // `SyncClassA`.
        let heartbeat: Rc<RefCell<Option<gpui::Task<()>>>> = Rc::default();
        // The phones heard from. The views they draw are the workspace's,
        // which builds them and answers their Merkle probes.
        let phones: Rc<RefCell<PhoneViewSubscriptions>> = Rc::default();
        let workspace = workspace.downgrade();
        cx.spawn(async move |cx| {
            while let Some(ask) = asked.recv().await {
                let Some(workspace) = workspace.upgrade() else {
                    return;
                };
                cx.update(|cx| {
                    answer(
                        ask, &sink, &send, &heartbeat, &phones, &workspace, cx,
                    )
                });
            }
        })
        .detach();
    }
}

/// A mirror of `workspace`, for a window with no host of its own.
pub fn app(
    workspace: &Entity<Workspace>,
    cx: &mut App,
) -> Arc<dyn heiko_ui_plugin::app::App> {
    let (mirror, mirrored) = Mirror::new();
    mirrored.attach(workspace, cx);
    mirror
}

/// Answers `device`'s anti-entropy ask ([`answer_phone`]) to it alone.
fn answer_device(
    workspace: &Entity<Workspace>,
    phones: &Rc<RefCell<PhoneViewSubscriptions>>,
    send: &(impl Fn(Feed) + Clone + 'static),
    device: String,
    up: PhoneUp,
    cx: &mut App,
) {
    phones.borrow_mut().see(&device);
    let answer =
        workspace.update(cx, |ws, cx| answer_phone(ws, &device, up, cx));
    if let Some(body) = answer.and_then(to_phones_owned) {
        send(Feed {
            body,
            transient: true,
            target: Some(device),
        });
    }
}

fn answer(
    ask: Ask,
    sink: &Rc<RefCell<Option<Sink>>>,
    send: &(impl Fn(Feed) + Clone + 'static),
    heartbeat: &Rc<RefCell<Option<gpui::Task<()>>>>,
    phones: &Rc<RefCell<PhoneViewSubscriptions>>,
    workspace: &Entity<Workspace>,
    cx: &mut App,
) {
    match ask {
        Ask::Mirrored(next) => {
            let on = next.is_some();
            *sink.borrow_mut() = next;
            if !on {
                phones.borrow_mut().forget_all();
            }
            workspace.update(cx, |ws, _| {
                ws.set_mirrored(on);
                if !on {
                    ws.forget_views();
                }
            });
            if on {
                let weak = workspace.downgrade();
                let send = send.clone();
                let phones = Rc::clone(phones);
                let task = cx.spawn(async move |cx| {
                    loop {
                        cx.background_executor()
                            .timer(HEARTBEAT_INTERVAL)
                            .await;
                        let Some(ws) = weak.upgrade() else { return };
                        let mut targets: BTreeSet<String> =
                            phones.borrow().heartbeat_targets();
                        let roots = ws.read_with(cx, |ws, _| {
                            targets.extend(ws.phone_view_devices());
                            let list: Vec<String> =
                                targets.into_iter().collect();
                            ws.root_digests_for_phones(&list)
                        });
                        for (device, root) in roots {
                            if let Some(body) =
                                to_phones_owned(HostUpdate::RootHeartbeat(root))
                            {
                                send(Feed {
                                    body,
                                    transient: true,
                                    target: Some(device),
                                });
                            }
                        }
                    }
                });
                *heartbeat.borrow_mut() = Some(task);
            } else {
                heartbeat.borrow_mut().take();
            }
        }
        Ask::Snapshot(reply) => {
            reply(crate::mirror::snapshot(workspace.read(cx)))
        }
        Ask::Seen(device) => phones.borrow_mut().see(&device),
        Ask::Event { device, event } => {
            phones.borrow_mut().see(&device);
            workspace.update(cx, |_, cx| cx.emit(event));
        }
        Ask::Views { device, keys } => {
            phones.borrow_mut().see(&device);
            let answers =
                workspace.update(cx, |ws, _| ws.ask_views(&device, keys));
            if let Some(body) = to_phones(&answers) {
                send(Feed {
                    body,
                    transient: true,
                    target: Some(device),
                });
            }
        }
        Ask::DropViews { device, keys } => {
            phones.borrow_mut().see(&device);
            workspace.update(cx, |ws, _| ws.drop_views(&device, &keys));
        }
        Ask::MerkleProbe {
            device,
            domain,
            prefixes,
        } => answer_device(
            workspace,
            phones,
            send,
            device,
            PhoneUp::MerkleProbe { domain, prefixes },
            cx,
        ),
        Ask::MerkleFetch {
            device,
            domain,
            keys,
        } => answer_device(
            workspace,
            phones,
            send,
            device,
            PhoneUp::MerkleFetch { domain, keys },
            cx,
        ),
        Ask::SyncClassA { device, state } => answer_device(
            workspace,
            phones,
            send,
            device,
            PhoneUp::SyncClassA(state),
            cx,
        ),
        Ask::Left(device) => {
            phones.borrow_mut().leave(&device);
            workspace.update(cx, |ws, _| ws.forget_phone(&device));
        }
    }
}

/// Builds the views phones asked for again once what the host applies
/// now is in, and sends those that changed.
fn refresh_views(
    refreshing: &Rc<Cell<bool>>,
    send: &(impl Fn(Feed) + Clone + 'static),
    workspace: &Entity<Workspace>,
    cx: &mut App,
) {
    if refreshing.replace(true) {
        return;
    }
    let (refreshing, send, workspace) =
        (refreshing.clone(), send.clone(), workspace.downgrade());
    cx.defer(move |cx| {
        refreshing.set(false);
        let changed = workspace
            .update(cx, |ws, _| ws.refresh_views())
            .ok()
            .flatten();
        if let Some(body) = changed.as_ref().and_then(to_phones) {
            send(Feed {
                body,
                transient: true,
                target: None,
            });
        }
    });
}

/// The computer's answer to a phone's anti-entropy ask (ADR 0072 §6),
/// for that phone alone: a probe's summaries and a fetch's leaves, of
/// what `device` is shown, or, for its whole Class A state, the join of
/// it into the computer's, which the host hears of too. Nothing for any
/// other ask.
pub fn answer_phone(
    ws: &mut Workspace,
    device: &str,
    up: PhoneUp,
    cx: &mut gpui::Context<Workspace>,
) -> Option<HostUpdate> {
    match up {
        PhoneUp::MerkleProbe { domain, prefixes } => {
            let answers = ws
                .class_b_merkle_for(device)
                .answer_probe(domain, &prefixes);
            Some(HostUpdate::MerkleReply { domain, answers })
        }
        PhoneUp::MerkleFetch { domain, keys } => {
            let (entries, deleted) =
                ws.class_b_merkle_for(device).answer_fetch(domain, &keys);
            Some(HostUpdate::MerklePut {
                domain,
                entries,
                deleted,
            })
        }
        PhoneUp::SyncClassA(state) => {
            cx.emit(WorkspaceEvent::SyncClassA(state.clone()));
            ws.apply(HostUpdate::ClassADelta(state), cx);
            Some(HostUpdate::ClassADelta(Box::new(ws.crdt().clone())))
        }
        PhoneUp::Event(_) | PhoneUp::Name(_) => None,
    }
}

/// The app's notifications: the notifier, where its notices go, and
/// the window whose focus keeps them quiet.
struct Notifications {
    notifier: Notifier,
    sink: Box<dyn NoticeSink>,
    window: AnyWindowHandle,
}

impl Global for Notifications {}

impl Notifications {
    fn focused(&self, cx: &App) -> bool {
        cx.active_window() == Some(self.window)
    }
}

/// Notifies from `workspace`'s chats, shown in `window`, while that
/// window is not focused, through what fills `slots`' `heiko.notify`; an
/// opened notice opens its chat there.
pub fn follow(
    workspace: &Entity<Workspace>,
    window: AnyWindowHandle,
    slots: Arc<Mutex<Fills>>,
    cx: &mut App,
) {
    let (clicked, mut clicks) = mpsc::unbounded_channel();
    cx.set_global(Notifications {
        notifier: Notifier::default(),
        sink: Box::new(Slotted::new(slots, clicked)),
        window,
    });
    cx.observe(workspace, |workspace, cx| {
        let sightings = workspace.update(cx, |ws, _| sightings(ws));
        let waiting = workspace.read(cx).waiting();
        cx.update_global::<Notifications, _>(|notifications, cx| {
            let quiet = notifications.focused(cx);
            let Notifications { notifier, sink, .. } = notifications;
            notifier.observe(&sightings, quiet, sink.as_mut());
            notifier.waiting(&waiting, quiet, sink.as_mut());
        });
    })
    .detach();
    let workspace = workspace.downgrade();
    cx.spawn(async move |cx| {
        while let Some(run) = clicks.recv().await {
            let _ = cx
                .update_window(window, |_, window, _| window.activate_window());
            let _ =
                workspace.update(cx, |ws, cx| ws.navigate(Route::Run(run), cx));
        }
    })
    .detach();
}

/// Says that a turn of `main`, `repo`'s main chat, left conflicts in
/// `files`, unless heiko's window is focused or nothing follows the
/// workspace ([`follow`]). The host calls it through its conflicts hook
/// (`Host::on_conflicts_on_main`).
pub fn conflicts_on_main(
    main: &RunId,
    repo: &str,
    files: &[String],
    cx: &mut App,
) {
    if !cx.has_global::<Notifications>() {
        return;
    }
    cx.update_global::<Notifications, _>(|notifications, cx| {
        let quiet = notifications.focused(cx);
        let Notifications { notifier, sink, .. } = notifications;
        notifier.conflicts_left(main, repo, files.len(), quiet, sink.as_mut());
    });
}

/// The chats of `ws` as the notifier sees them: every open one.
fn sightings(ws: &Workspace) -> Vec<Sighting> {
    ws.runs()
        .iter()
        .filter(|run| !ws.is_closed(&run.id))
        .map(|run| Sighting {
            run: run.id.clone(),
            title: run.title.clone(),
            repo: ws.repo_of(run).to_owned(),
            target: heiko_ui_remote::ui::landing::target(ws, run)
                .unwrap_or_else(|| "main".to_owned()),
            attention: ws.attention(run),
        })
        .collect()
}
