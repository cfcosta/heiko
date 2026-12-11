//! Pure-Tokio frontend adapter bridging a [`HeadlessWorkspace`] to
//! [`Host::drive`]'s event loop (ADR 0028), with zero UI-toolkit coupling.
//!
//! Wires [`Host::drive`], landing forecasts ([`ForecastPlanner`]), phone
//! mirroring ([`Mirrored`]), and notifications ([`Notifier`]) directly on
//! [`HeadlessWorkspace`] and Tokio channels.

use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use heiko_agent::{event::RunEvent, tool::RunId};
use heiko_crdt::dot::{DotContext, ReplicaId};
use heiko_ui_plugin::{
    app::{Feed, Sink},
    slots::Fills,
    wire::Built,
};
use heiko_ui_state::{
    attention::{Attention, Facts, Status as AttentionStatus},
    class_b::ClassBMerkle,
    view::{Origin, RunView},
    workspace::{Synced, headless::HeadlessWorkspace},
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{
    Host,
    driver::{HostChannels, HostEventsTx, HostOut, recv_until_closed},
    forecast::{ForecastPlanner, RunShape},
};
use crate::{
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
    update::HostUpdate,
    workspace::WorkspaceEvent,
};

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn is_streaming_delta(event: &RunEvent) -> bool {
    matches!(
        event,
        RunEvent::TextDelta { .. }
            | RunEvent::ThinkingDelta { .. }
            | RunEvent::ToolCallDelta { .. }
    )
}

/// Handle returned by [`Host::attach_headless`], owning the live [`Host`],
/// its replicated [`HeadlessWorkspace`], and the channel for sending
/// [`WorkspaceEvent`]s into the host driver.
pub struct HeadlessHost {
    pub host: Arc<Host>,
    pub workspace: Arc<Mutex<HeadlessWorkspace>>,
    pub events_tx: HostEventsTx,
    pub closed: CancellationToken,
}

impl HeadlessHost {
    /// Emits a [`WorkspaceEvent`] into the host driver.
    pub fn emit(&self, event: WorkspaceEvent) {
        self.events_tx.send(event);
    }

    /// Reads the current workspace state under the lock.
    pub fn read<R>(&self, f: impl FnOnce(&HeadlessWorkspace) -> R) -> R {
        let ws = self.workspace.lock().expect("headless workspace lock");
        f(&ws)
    }

    /// Mutates the workspace state under the lock and forwards any emitted
    /// [`WorkspaceEvent`]s to the host.
    pub fn update<R>(
        &self,
        f: impl FnOnce(&mut HeadlessWorkspace) -> (R, Vec<WorkspaceEvent>),
    ) -> R {
        let (out, events) = {
            let mut ws =
                self.workspace.lock().expect("headless workspace lock");
            f(&mut ws)
        };
        for event in events {
            self.events_tx.send(event);
        }
        out
    }

    /// Stops all background driver loops.
    pub fn close(&self) {
        self.closed.cancel();
    }
}

impl Drop for HeadlessHost {
    fn drop(&mut self) {
        self.closed.cancel();
    }
}

impl Host {
    /// Wires the host to a pure-Tokio [`HeadlessWorkspace`]: its events drive
    /// [`Host::drive`], and the host's [`HostOut`] updates drive the workspace.
    pub fn attach_headless(
        self,
        events: mpsc::UnboundedReceiver<RunEvent>,
    ) -> HeadlessHost {
        let (
            host,
            HostChannels {
                events_tx,
                mut updates_rx,
                mirrored,
                closed,
            },
        ) = self.drive(events);

        let workspace =
            Arc::new(Mutex::new(HeadlessWorkspace::new(ReplicaId::random())));
        {
            let mut ws = workspace.lock().expect("headless workspace lock");
            let now = now_ms();
            ws.apply(&HostUpdate::UiState(host.ui_state()), now);
            let crdt = host.crdt_state();
            if !crdt.is_empty() {
                ws.apply(&HostUpdate::ClassADelta(Box::new(crdt)), now);
            }
        }

        let mirror_sink: Arc<Mutex<Option<Sink>>> = Arc::default();
        if let Some(mirrored) = mirrored {
            mirrored.attach_headless(
                Arc::clone(&workspace),
                events_tx.clone(),
                Arc::clone(&mirror_sink),
                host.runtime.handle(),
                closed.clone(),
            );
        }

        let planner = Arc::new(Mutex::new(ForecastPlanner::default()));
        let shape_version = Arc::new(std::sync::atomic::AtomicU64::new(0));

        {
            let host_bg = Arc::clone(&host);
            let ws_bg = Arc::clone(&workspace);
            let sink_bg = Arc::clone(&mirror_sink);
            let planner_bg = Arc::clone(&planner);
            let version_bg = Arc::clone(&shape_version);
            let closed_bg = closed.clone();
            host.runtime.spawn(async move {
                let mut next_out: Option<(HostOut, Option<super::Job>)> = None;
                loop {
                    let (item, _guard) = match next_out.take() {
                        Some(item) => item,
                        None => {
                            match recv_until_closed(&mut updates_rx, &closed_bg)
                                .await
                            {
                                Some(item) => item,
                                None => break,
                            }
                        }
                    };
                    match item {
                        HostOut::Streamed(ev) if is_streaming_delta(&ev) => {
                            let mut batch = Vec::with_capacity(8);
                            let mut guards = Vec::with_capacity(8);
                            batch.push(ev);
                            while batch.len() < 32 {
                                match updates_rx.try_recv() {
                                    Ok((HostOut::Streamed(more), g))
                                        if is_streaming_delta(&more) =>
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
                            let now = now_ms();
                            {
                                let mut ws = ws_bg
                                    .lock()
                                    .expect("headless workspace lock");
                                for ev in &batch {
                                    ws.apply_streamed(ev, now);
                                }
                            }
                            if let Some(sink) =
                                sink_bg.lock().expect("mirror sink").clone()
                            {
                                for ev in batch {
                                    let update = HostUpdate::Event(ev);
                                    if let Some(body) = to_phones(&update) {
                                        sink(Feed {
                                            body,
                                            transient: transient(&update),
                                            target: None,
                                        });
                                    }
                                }
                            }
                            drop(guards);
                        }
                        HostOut::Streamed(ev) => {
                            let now = now_ms();
                            {
                                let mut ws = ws_bg
                                    .lock()
                                    .expect("headless workspace lock");
                                ws.apply_streamed(&ev, now);
                            }
                            let update = HostUpdate::Event(ev);
                            if let Some(sink) =
                                sink_bg.lock().expect("mirror sink").clone()
                                && let Some(body) = to_phones(&update)
                            {
                                sink(Feed {
                                    body,
                                    transient: transient(&update),
                                    target: None,
                                });
                            }
                            schedule_forecasts(
                                &host_bg,
                                &ws_bg,
                                &planner_bg,
                                &version_bg,
                            );
                        }
                        HostOut::Update(update) => {
                            let now = now_ms();
                            {
                                let mut ws = ws_bg
                                    .lock()
                                    .expect("headless workspace lock");
                                ws.apply(&update, now);
                            }
                            if let Some(sink) =
                                sink_bg.lock().expect("mirror sink").clone()
                                && let Some(body) = to_phones(&update)
                            {
                                sink(Feed {
                                    body,
                                    transient: transient(&update),
                                    target: None,
                                });
                            }
                            schedule_forecasts(
                                &host_bg,
                                &ws_bg,
                                &planner_bg,
                                &version_bg,
                            );
                        }
                        HostOut::Steer { run, text, done } => {
                            let said = {
                                let mut ws = ws_bg
                                    .lock()
                                    .expect("headless workspace lock");
                                ws.steer(run, text)
                            };
                            let _ = done.send(if said {
                                Ok(())
                            } else {
                                Err(anyhow::anyhow!(
                                    "That chat landed or was dropped"
                                ))
                            });
                        }
                        HostOut::OpenUrl(_)
                        | HostOut::OpenTerminal { .. }
                        | HostOut::OpenInEditor { .. } => {}
                        HostOut::ConflictsOnMain { main, repo, files } => {
                            if let Some(hook) = host_bg.conflicts_hook.clone() {
                                hook(&main, &repo, &files);
                            }
                        }
                    }
                }
            });
        }

        HeadlessHost {
            host,
            workspace,
            events_tx,
            closed,
        }
    }
}

fn schedule_forecasts(
    host: &Arc<Host>,
    workspace: &Arc<Mutex<HeadlessWorkspace>>,
    planner: &Arc<Mutex<ForecastPlanner>>,
    shape_version: &Arc<std::sync::atomic::AtomicU64>,
) {
    let version = shape_version.fetch_add(1, Ordering::Relaxed) + 1;
    let jobs = {
        let ws = workspace.lock().expect("headless workspace lock");
        let repos: Vec<String> = ws
            .synced
            .catalog
            .repos
            .iter()
            .map(|repo| repo.name.clone())
            .collect();
        planner.lock().expect("forecast planner").plan(
            version,
            &repos,
            || run_shapes(&ws.synced),
            |repo| finished_forks(&ws.synced, repo),
        )
    };
    for job in jobs {
        host.ask_forecast(&job.repo, job.generation);
        if job.forks.is_empty() {
            continue;
        }
        let counted = host.job();
        let worker = Arc::clone(host);
        let planner = Arc::clone(planner);
        let workspace = Arc::clone(workspace);
        host.runtime.spawn(async move {
            let _counted = counted;
            let found = worker
                .forecast_forks(&job.repo, job.generation, job.forks)
                .await;
            if !planner
                .lock()
                .expect("forecast planner")
                .finish(&job.repo, job.generation)
            {
                return;
            }
            let now = now_ms();
            let mut ws = workspace.lock().expect("headless workspace lock");
            for update in found.into_updates() {
                ws.apply(&update, now);
            }
        });
    }
}

fn repo_of(synced: &Synced, run: &RunView) -> String {
    run.repos
        .first()
        .map(|r| r.0.clone())
        .or_else(|| synced.catalog.repos.first().map(|r| r.name.clone()))
        .unwrap_or_default()
}

fn run_shapes(synced: &Synced) -> Vec<RunShape> {
    synced
        .runs
        .iter()
        .map(|run| RunShape {
            repo: repo_of(synced, run),
            run: run.id.clone(),
            live: run.status.is_live(),
            closed: synced.closed.contains(&run.id),
            turn: run.turn,
        })
        .collect()
}

fn finished_forks(synced: &Synced, repo: &str) -> Vec<RunId> {
    synced
        .runs
        .iter()
        .filter(|run| {
            repo_of(synced, run) == repo
                && !run.status.is_live()
                && !synced.closed.contains(&run.id)
                && matches!(run.origin, Origin::Fork { .. })
        })
        .map(|run| run.id.clone())
        .collect()
}

impl Mirrored {
    /// Answers what the mirror is asked from `workspace` on pure Tokio.
    pub fn attach_headless(
        self,
        workspace: Arc<Mutex<HeadlessWorkspace>>,
        events_tx: HostEventsTx,
        sink: Arc<Mutex<Option<Sink>>>,
        runtime: &tokio::runtime::Handle,
        closed: CancellationToken,
    ) {
        let Self { mut asked } = self;
        let send = {
            let sink = Arc::clone(&sink);
            move |feed: Feed| {
                let target = sink.lock().expect("mirror sink").clone();
                if let Some(target) = target {
                    target(feed);
                }
            }
        };
        let phones: Arc<Mutex<PhoneViewSubscriptions>> = Arc::default();
        let heartbeat_cancel: Arc<Mutex<Option<CancellationToken>>> =
            Arc::default();
        let rt = runtime.clone();

        runtime.spawn(async move {
            loop {
                let ask = tokio::select! {
                    biased;
                    () = closed.cancelled() => break,
                    ask = asked.recv() => match ask {
                        Some(ask) => ask,
                        None => break,
                    },
                };
                match ask {
                    Ask::Mirrored(next) => {
                        let on = next.is_some();
                        *sink.lock().expect("mirror sink") = next;
                        if !on {
                            phones.lock().expect("phone views").forget_all();
                            if let Some(tok) = heartbeat_cancel
                                .lock()
                                .expect("heartbeat")
                                .take()
                            {
                                tok.cancel();
                            }
                        } else {
                            let tok = closed.child_token();
                            if let Some(prev) = heartbeat_cancel
                                .lock()
                                .expect("heartbeat")
                                .replace(tok.clone())
                            {
                                prev.cancel();
                            }
                            let ws_hb = Arc::clone(&workspace);
                            let phones_hb = Arc::clone(&phones);
                            let send_hb = send.clone();
                            rt.spawn(async move {
                                let mut interval =
                                    tokio::time::interval(HEARTBEAT_INTERVAL);
                                interval.tick().await;
                                loop {
                                    tokio::select! {
                                        biased;
                                        () = tok.cancelled() => break,
                                        _ = interval.tick() => {}
                                    }
                                    let targets: BTreeSet<String> = phones_hb
                                        .lock()
                                        .expect("phone views")
                                        .heartbeat_targets();
                                    let ws = ws_hb
                                        .lock()
                                        .expect("headless workspace lock");
                                    let phones_guard =
                                        phones_hb.lock().expect("phone views");
                                    let views_by_device = targets
                                        .into_iter()
                                        .map(|device| {
                                            let views =
                                                phones_guard.views_for(&device);
                                            (device, views)
                                        })
                                        .collect();
                                    let roots =
                                        ClassBMerkle::root_digests_for_devices(
                                            ws.synced.clone(),
                                            &ws.synced.crdt,
                                            &DotContext::new(),
                                            views_by_device,
                                        );
                                    for (device, root) in roots {
                                        if let Some(body) = to_phones_owned(
                                            HostUpdate::RootHeartbeat(root),
                                        ) {
                                            send_hb(Feed {
                                                body,
                                                transient: true,
                                                target: Some(device),
                                            });
                                        }
                                    }
                                }
                            });
                        }
                    }
                    Ask::Snapshot(reply) => {
                        let bytes = {
                            let ws = workspace
                                .lock()
                                .expect("headless workspace lock");
                            crate::mirror::snapshot(&ws.synced)
                        };
                        reply(bytes);
                    }
                    Ask::Seen(device) => {
                        phones.lock().expect("phone views").see(&device);
                    }
                    Ask::Event {
                        device,
                        event,
                        commit,
                    } => {
                        phones.lock().expect("phone views").see(&device);
                        events_tx.send_with_commit(event, commit);
                    }
                    Ask::Views { device, keys } => {
                        let answers = phones.lock().expect("phone views").ask(
                            &device,
                            keys,
                            |_| Built::Nothing,
                        );
                        if let Some(body) = to_phones(&answers) {
                            send(Feed {
                                body,
                                transient: true,
                                target: Some(device),
                            });
                        }
                    }
                    Ask::DropViews { device, keys } => {
                        phones
                            .lock()
                            .expect("phone views")
                            .drop_views(&device, &keys);
                    }
                    Ask::MerkleProbe {
                        device,
                        domain,
                        prefixes,
                    } => {
                        phones.lock().expect("phone views").see(&device);
                        let answer = {
                            let mut ws = workspace
                                .lock()
                                .expect("headless workspace lock");
                            let phones_guard =
                                phones.lock().expect("phone views");
                            answer_phone(
                                &mut ws,
                                &phones_guard,
                                &device,
                                PhoneUp::MerkleProbe { domain, prefixes },
                                |ev| events_tx.send(ev),
                            )
                        };
                        if let Some(body) = answer.and_then(to_phones_owned) {
                            send(Feed {
                                body,
                                transient: true,
                                target: Some(device),
                            });
                        }
                    }
                    Ask::MerkleFetch {
                        device,
                        domain,
                        keys,
                    } => {
                        phones.lock().expect("phone views").see(&device);
                        let answer = {
                            let mut ws = workspace
                                .lock()
                                .expect("headless workspace lock");
                            let phones_guard =
                                phones.lock().expect("phone views");
                            answer_phone(
                                &mut ws,
                                &phones_guard,
                                &device,
                                PhoneUp::MerkleFetch { domain, keys },
                                |ev| events_tx.send(ev),
                            )
                        };
                        if let Some(body) = answer.and_then(to_phones_owned) {
                            send(Feed {
                                body,
                                transient: true,
                                target: Some(device),
                            });
                        }
                    }
                    Ask::SyncClassA {
                        device,
                        state,
                        commit,
                    } => {
                        phones.lock().expect("phone views").see(&device);
                        let mut commit = commit;
                        let answer = {
                            let mut ws = workspace
                                .lock()
                                .expect("headless workspace lock");
                            let phones_guard =
                                phones.lock().expect("phone views");
                            answer_phone(
                                &mut ws,
                                &phones_guard,
                                &device,
                                PhoneUp::SyncClassA(state),
                                |ev| {
                                    events_tx
                                        .send_with_commit(ev, commit.take())
                                },
                            )
                        };
                        if let Some(body) = answer.and_then(to_phones_owned) {
                            send(Feed {
                                body,
                                transient: true,
                                target: Some(device),
                            });
                        }
                    }
                    Ask::Left(device) => {
                        phones.lock().expect("phone views").leave(&device);
                    }
                }
            }
        });
    }
}

/// A mirror of `workspace`, for a window or test without a host of its own.
pub fn app(
    workspace: Arc<Mutex<HeadlessWorkspace>>,
    events_tx: HostEventsTx,
    runtime: &tokio::runtime::Handle,
    closed: CancellationToken,
) -> Arc<dyn heiko_ui_plugin::app::App> {
    let (mirror, mirrored) = Mirror::new();
    mirrored.attach_headless(
        workspace,
        events_tx,
        Arc::default(),
        runtime,
        closed,
    );
    mirror
}

/// Answers a phone's anti-entropy ask (ADR 0072 §6) from `ws` and `phones`.
pub fn answer_phone(
    ws: &mut HeadlessWorkspace,
    phones: &PhoneViewSubscriptions,
    device: &str,
    up: PhoneUp,
    emit: impl FnOnce(WorkspaceEvent),
) -> Option<HostUpdate> {
    match up {
        PhoneUp::MerkleProbe { domain, prefixes } => {
            let views = phones.views_for(device);
            let answers = ClassBMerkle::from_synced(&ws.synced, &views)
                .answer_probe(domain, &prefixes);
            Some(HostUpdate::MerkleReply { domain, answers })
        }
        PhoneUp::MerkleFetch { domain, keys } => {
            let views = phones.views_for(device);
            let (entries, deleted) =
                ClassBMerkle::from_synced(&ws.synced, &views)
                    .answer_fetch(domain, &keys);
            Some(HostUpdate::MerklePut {
                domain,
                entries,
                deleted,
            })
        }
        PhoneUp::SyncClassA(state) => {
            emit(WorkspaceEvent::SyncClassA(state.clone()));
            ws.apply(&HostUpdate::ClassADelta(state), now_ms());
            Some(HostUpdate::ClassADelta(Box::new(ws.synced.crdt.clone())))
        }
        PhoneUp::Event(_) | PhoneUp::Name(_) => None,
    }
}

/// Toolkit-free notification coordinator for desktop frontends.
pub struct NotificationHub {
    notifier: Mutex<Notifier>,
    sink: Mutex<Box<dyn NoticeSink + Send>>,
    focused: AtomicBool,
}

impl NotificationHub {
    /// Creates a new notification hub wired to `slots` (`heiko.notify`),
    /// returning the hub and a channel of run ids clicked by the user.
    pub fn new(
        slots: Arc<Mutex<Fills>>,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<RunId>) {
        let (clicked, clicks) = mpsc::unbounded_channel();
        let hub = Arc::new(Self {
            notifier: Mutex::new(Notifier::default()),
            sink: Mutex::new(Box::new(Slotted::new(slots, clicked))),
            focused: AtomicBool::new(true),
        });
        (hub, clicks)
    }

    pub fn set_focused(&self, focused: bool) {
        self.focused.store(focused, Ordering::Relaxed);
    }

    pub fn observe(&self, synced: &Synced) {
        let quiet = self.focused.load(Ordering::Relaxed);
        let sightings = sightings(synced);
        let mut notifier = self.notifier.lock().expect("notifier");
        let mut sink = self.sink.lock().expect("notice sink");
        notifier.observe(&sightings, quiet, sink.as_mut());
    }

    pub fn conflicts_left(&self, main: &RunId, repo: &str, files: &[String]) {
        let quiet = self.focused.load(Ordering::Relaxed);
        let mut notifier = self.notifier.lock().expect("notifier");
        let mut sink = self.sink.lock().expect("notice sink");
        notifier.conflicts_left(main, repo, files.len(), quiet, sink.as_mut());
    }
}

/// Creates a toolkit-free [`NotificationHub`] for `slots`.
pub fn follow(
    slots: Arc<Mutex<Fills>>,
) -> (Arc<NotificationHub>, mpsc::UnboundedReceiver<RunId>) {
    NotificationHub::new(slots)
}

/// Reports conflicts left on `main` to `hub`.
pub fn conflicts_on_main(
    hub: &NotificationHub,
    main: &RunId,
    repo: &str,
    files: &[String],
) {
    hub.conflicts_left(main, repo, files);
}

fn sightings(synced: &Synced) -> Vec<Sighting> {
    synced
        .runs
        .iter()
        .filter(|run| !synced.closed.contains(&run.id))
        .map(|run| Sighting {
            run: run.id.clone(),
            title: run.title.clone(),
            repo: repo_of(synced, run),
            target: "main".to_owned(),
            attention: Attention::of(&Facts {
                status: AttentionStatus::of(&run.status),
                turn: run.turn,
                asks: None,
                forecast: run.forecast.clone(),
                ending: run.ending.clone(),
                queued: None,
                main_conflicts: run
                    .main_conflicts
                    .as_ref()
                    .map(|c| c.files.clone()),
            }),
        })
        .collect()
}
