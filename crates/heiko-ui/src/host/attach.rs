//! Pure-Tokio frontend adapter bridging a [`HeadlessWorkspace`] to
//! [`Host::drive`]'s event loop (ADR 0028), with zero UI-toolkit coupling.
//!
//! Wires [`Host::drive`], landing forecasts ([`ForecastPlanner`]), phone
//! mirroring ([`Mirrored`]), and notifications ([`Notifier`]) directly on
//! [`HeadlessWorkspace`] and Tokio channels.

use std::{
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::SystemTime,
};

use heiko_agent::{event::RunEvent, tool::RunId};
use heiko_crdt::dot::{ReplicaId, WallNanos};
use heiko_ui_plugin::{
    app::{Feed, Sink},
    slots::Fills,
};
use heiko_ui_state::{
    attention::{Attention, Facts, Status as AttentionStatus},
    class_a::ClassAState,
    class_b::ClassBMerkle,
    view::{Origin, RunView},
    workspace::{Synced, headless::HeadlessWorkspace, is_streaming_delta},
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
        HEARTBEAT_INTERVAL,
        Mirror,
        MirrorReactor,
        MirrorTarget,
        Mirrored,
        PhoneViewSubscriptions,
    },
    notify::{Notifier, Sighting, Sink as NoticeSink, Slotted},
    phones::PhoneUp,
    update::HostUpdate,
    workspace::WorkspaceEvent,
};

pub(crate) fn wall_nanos_at(time: SystemTime) -> WallNanos {
    heiko_ui_state::class_a::wall_nanos_at(time)
}

fn now_wall() -> WallNanos {
    wall_nanos_at(SystemTime::now())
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

/// Side-effects emitted by [`HostOut`] that differ between desktop,
/// `heiko serve`, and headless test frontends.
pub trait FrontendEffects: Send + 'static {
    /// Called after a [`HostUpdate`] or non-delta [`RunEvent`] is applied to
    /// the workspace.
    fn on_state_changed(
        &mut self,
        _host: &Arc<Host>,
        _workspace: &Arc<Mutex<HeadlessWorkspace>>,
    ) {
    }

    /// Handles a plugin's [`HostOut::Steer`] request. Defaults to steering the
    /// live [`HeadlessWorkspace`].
    fn on_steer(
        &mut self,
        _host: &Arc<Host>,
        workspace: &Arc<Mutex<HeadlessWorkspace>>,
        _events_tx: &HostEventsTx,
        run: RunId,
        text: String,
    ) -> anyhow::Result<()> {
        let said = workspace
            .lock()
            .expect("headless workspace lock")
            .steer(run, text);
        if said {
            Ok(())
        } else {
            Err(anyhow::anyhow!("That chat landed or was dropped"))
        }
    }

    fn open_url(&mut self, _url: String) {}

    fn open_terminal(&mut self, _dir: std::path::PathBuf) {}

    fn open_in_editor(
        &mut self,
        _dir: std::path::PathBuf,
        _file: Option<std::path::PathBuf>,
    ) {
    }

    fn conflicts_on_main(
        &mut self,
        _main: RunId,
        _repo: String,
        _files: Vec<String>,
    ) {
    }
}

/// Hydrates a newly created [`HeadlessWorkspace`] with `host`'s initial
/// plugin UI state and Class A CRDT state.
pub fn hydrate_workspace(ws: &mut HeadlessWorkspace, host: &Host, now: u64) {
    ws.apply(&HostUpdate::UiState(host.ui_state()), now);
    let crdt = host.crdt_state();
    if !crdt.is_empty() {
        ws.apply(&HostUpdate::ClassADelta(Box::new(crdt)), now);
    }
}

/// Dispatches a non-state [`HostOut`] side-effect (`OpenUrl`, `OpenTerminal`,
/// `OpenInEditor`, `ConflictsOnMain`) to `effects`.
pub fn dispatch_frontend_effect(
    out: HostOut,
    effects: &mut impl FrontendEffects,
) -> Option<HostOut> {
    match out {
        HostOut::OpenUrl(url) => {
            effects.open_url(url);
            None
        }
        HostOut::OpenTerminal { dir } => {
            effects.open_terminal(dir);
            None
        }
        HostOut::OpenInEditor { dir, file } => {
            effects.open_in_editor(dir, file);
            None
        }
        HostOut::ConflictsOnMain { main, repo, files } => {
            effects.conflicts_on_main(main, repo, files);
            None
        }
        other => Some(other),
    }
}

/// Spawns the shared [`HostChannels`] + [`Mirrored`] driver loop on `host`'s
/// runtime: hydrates a [`HeadlessWorkspace`], attaches phone mirroring and
/// heartbeats, batches streaming deltas, forwards workspace events back to
/// `events_tx`, and delegates frontend-specific side-effects to `effects`.
pub fn drive_host_channels(
    host: Arc<Host>,
    channels: HostChannels,
    mut effects: impl FrontendEffects,
) -> (
    Arc<Mutex<HeadlessWorkspace>>,
    HostEventsTx,
    CancellationToken,
    tokio::task::JoinHandle<()>,
) {
    let HostChannels {
        events_tx,
        mut updates_rx,
        mirrored,
        closed,
    } = channels;

    let workspace =
        Arc::new(Mutex::new(HeadlessWorkspace::new(ReplicaId::random())));
    {
        let mut ws = workspace.lock().expect("headless workspace lock");
        hydrate_workspace(&mut ws, &host, now_wall().as_nanos());
    }

    let publisher = mirrored
        .map(|mirrored| {
            mirrored.attach_headless(
                Arc::clone(&workspace),
                events_tx.clone(),
                host.runtime.handle(),
                closed.clone(),
            )
        })
        .unwrap_or_default();

    let host_bg = Arc::clone(&host);
    let ws_bg = Arc::clone(&workspace);
    let events_bg = events_tx.clone();
    let closed_bg = closed.clone();
    let handle = host.runtime.spawn(async move {
        let mut next_out: Option<(HostOut, Option<super::Job>)> = None;
        loop {
            let (item, _guard) = match next_out.take() {
                Some(item) => item,
                None => {
                    match recv_until_closed(&mut updates_rx, &closed_bg).await {
                        Some(item) => item,
                        None => break,
                    }
                }
            };
            let Some(item) = dispatch_frontend_effect(item, &mut effects)
            else {
                continue;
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
                    let now = now_wall().as_nanos();
                    let closes: Vec<_> = {
                        let mut ws =
                            ws_bg.lock().expect("headless workspace lock");
                        batch
                            .iter()
                            .filter_map(|ev| {
                                publisher.apply_event(&mut ws, ev, now)
                            })
                            .collect()
                    };
                    for close in closes {
                        events_bg.send(close);
                    }
                    drop(guards);
                }
                HostOut::Streamed(ev) => {
                    let now = now_wall().as_nanos();
                    let close = publisher.apply_event(
                        &mut ws_bg.lock().expect("headless workspace lock"),
                        &ev,
                        now,
                    );
                    if let Some(close) = close {
                        events_bg.send(close);
                    }
                    effects.on_state_changed(&host_bg, &ws_bg);
                }
                HostOut::Update(update) => {
                    let now = now_wall().as_nanos();
                    let events = publisher.apply(
                        &mut ws_bg.lock().expect("headless workspace lock"),
                        &update,
                        now,
                    );
                    for event in events {
                        events_bg.send(event);
                    }
                    effects.on_state_changed(&host_bg, &ws_bg);
                }
                HostOut::Steer { run, text, done } => {
                    let _ = done.send(
                        effects
                            .on_steer(&host_bg, &ws_bg, &events_bg, run, text),
                    );
                }
                HostOut::OpenUrl(_)
                | HostOut::OpenTerminal { .. }
                | HostOut::OpenInEditor { .. }
                | HostOut::ConflictsOnMain { .. } => unreachable!(),
            }
        }
    });

    (workspace, events_tx, closed, handle)
}

struct HeadlessEffects {
    planner: Arc<Mutex<ForecastPlanner>>,
    shape_version: Arc<std::sync::atomic::AtomicU64>,
    conflicts_hook: Option<super::lanes::ConflictsHook>,
}

impl FrontendEffects for HeadlessEffects {
    fn on_state_changed(
        &mut self,
        host: &Arc<Host>,
        workspace: &Arc<Mutex<HeadlessWorkspace>>,
    ) {
        schedule_forecasts(host, workspace, &self.planner, &self.shape_version);
    }

    fn conflicts_on_main(
        &mut self,
        main: RunId,
        repo: String,
        files: Vec<String>,
    ) {
        if let Some(hook) = self.conflicts_hook.as_ref() {
            hook(&main, &repo, &files);
        }
    }
}

impl Host {
    /// Answers phones from a window's own `workspace` (the desktop app):
    /// their asks on the host's runtime, and what the window applies
    /// through the returned [`MirrorPublisher`] (#85).
    pub fn attach_mirror(
        &self,
        mirrored: Mirrored,
        workspace: Arc<Mutex<HeadlessWorkspace>>,
        events_tx: HostEventsTx,
        closed: CancellationToken,
    ) -> MirrorPublisher {
        mirrored.attach_headless(
            workspace,
            events_tx,
            self.runtime.handle(),
            closed,
        )
    }

    /// Wires the host to a pure-Tokio [`HeadlessWorkspace`]: its events drive
    /// [`Host::drive`], and the host's [`HostOut`] updates drive the workspace.
    pub fn attach_headless(
        self,
        events: mpsc::UnboundedReceiver<RunEvent>,
    ) -> HeadlessHost {
        let (host, channels) = self.drive(events);
        let effects = HeadlessEffects {
            planner: Arc::new(Mutex::new(ForecastPlanner::default())),
            shape_version: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            conflicts_hook: host.conflicts_hook.clone(),
        };
        let (workspace, events_tx, closed, _handle) =
            drive_host_channels(Arc::clone(&host), channels, effects);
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
            let now = now_wall().as_nanos();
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

struct WorkspaceMirrorTarget<'a> {
    ws: &'a mut HeadlessWorkspace,
    now: WallNanos,
}

impl MirrorTarget for WorkspaceMirrorTarget<'_> {
    fn synced(&self) -> &Synced {
        &self.ws.synced
    }

    fn apply_class_a(&mut self, state: Box<ClassAState>) {
        self.ws
            .apply(&HostUpdate::ClassADelta(state), self.now.as_nanos());
    }
}

/// The window's side of an attached mirror: what it publishes to phones
/// when it applies a host update, through the same [`MirrorReactor`] that
/// answers the phones' asks (#85).
#[derive(Clone, Default)]
pub struct MirrorPublisher {
    reactor: Arc<Mutex<MirrorReactor>>,
    sink: Arc<Mutex<Option<Sink>>>,
}

impl MirrorPublisher {
    fn send(&self, feeds: Vec<Feed>) {
        if feeds.is_empty() {
            return;
        }
        let target = self.sink.lock().expect("mirror sink").clone();
        if let Some(target) = target {
            for feed in feeds {
                target(feed);
            }
        }
    }

    /// Sends phones what the window's applying `update` published:
    /// `derived` is what applying it gave back (`Applied::mirror_updates`).
    pub fn update(
        &self,
        synced: &Synced,
        update: &HostUpdate,
        derived: Vec<HostUpdate>,
    ) {
        let feeds = self
            .reactor
            .lock()
            .expect("mirror reactor")
            .publish_update(synced, update, derived);
        self.send(feeds);
    }

    /// Applies `update` to `ws` and publishes it ([`apply_and_publish`]),
    /// returning the events for the host.
    pub fn apply(
        &self,
        ws: &mut HeadlessWorkspace,
        update: &HostUpdate,
        now: u64,
    ) -> Vec<WorkspaceEvent> {
        let (feeds, events) = apply_and_publish(
            ws,
            &mut self.reactor.lock().expect("mirror reactor"),
            update,
            now,
        );
        self.send(feeds);
        events
    }

    /// Applies streamed `event` to `ws` and publishes it
    /// ([`apply_and_publish_event`]), returning any `close_run` event.
    pub fn apply_event(
        &self,
        ws: &mut HeadlessWorkspace,
        event: &RunEvent,
        now: u64,
    ) -> Option<WorkspaceEvent> {
        let (feeds, close) = apply_and_publish_event(
            ws,
            &self.reactor.lock().expect("mirror reactor"),
            event,
            now,
        );
        self.send(feeds);
        close
    }

    /// [`Self::update`] for a run's streamed `event`.
    pub fn event(&self, event: &RunEvent, derived: Vec<HostUpdate>) {
        let feeds = self
            .reactor
            .lock()
            .expect("mirror reactor")
            .publish_event(event, derived);
        self.send(feeds);
    }
}

/// One host update as a window holding a [`HeadlessWorkspace`] applies
/// and publishes it: what phones are sent, and the events for the host.
/// The live adapters and the desktop/headless parity test share it.
pub fn apply_and_publish(
    ws: &mut HeadlessWorkspace,
    reactor: &mut MirrorReactor,
    update: &HostUpdate,
    now: u64,
) -> (Vec<Feed>, Vec<WorkspaceEvent>) {
    let applied = ws.apply(update, now);
    (
        reactor.publish_update(&ws.synced, update, applied.mirror_updates),
        applied.events,
    )
}

/// [`apply_and_publish`] for a run's streamed `event`.
pub fn apply_and_publish_event(
    ws: &mut HeadlessWorkspace,
    reactor: &MirrorReactor,
    event: &RunEvent,
    now: u64,
) -> (Vec<Feed>, Option<WorkspaceEvent>) {
    let applied = ws.apply_streamed(event, now);
    (
        reactor.publish_event(event, applied.mirror_updates),
        applied.close_run,
    )
}

impl Mirrored {
    /// Answers what the mirror is asked from `workspace` on pure Tokio, and
    /// returns where the window publishes what it applies.
    pub fn attach_headless(
        self,
        workspace: Arc<Mutex<HeadlessWorkspace>>,
        events_tx: HostEventsTx,
        runtime: &tokio::runtime::Handle,
        closed: CancellationToken,
    ) -> MirrorPublisher {
        let Self { mut asked } = self;
        let publisher = MirrorPublisher::default();
        let sink = Arc::clone(&publisher.sink);
        let send = {
            let sink = Arc::clone(&sink);
            move |feed: Feed| {
                let target = sink.lock().expect("mirror sink").clone();
                if let Some(target) = target {
                    target(feed);
                }
            }
        };
        let reactor = Arc::clone(&publisher.reactor);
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
                let (next_sink, step) = {
                    let mut ws =
                        workspace.lock().expect("headless workspace lock");
                    let mut reactor_guard =
                        reactor.lock().expect("mirror reactor");
                    let mut target = WorkspaceMirrorTarget {
                        ws: &mut ws,
                        now: now_wall(),
                    };
                    reactor_guard.handle_ask(ask, &mut target)
                };
                if let Some(next) = next_sink {
                    let on = next.is_some();
                    *sink.lock().expect("mirror sink") = next;
                    if !on {
                        if let Some(tok) =
                            heartbeat_cancel.lock().expect("heartbeat").take()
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
                        let reactor_hb = Arc::clone(&reactor);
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
                                let feeds = {
                                    let ws = ws_hb
                                        .lock()
                                        .expect("headless workspace lock");
                                    let mut reactor_guard = reactor_hb
                                        .lock()
                                        .expect("mirror reactor");
                                    reactor_guard.heartbeat_feeds(&ws.synced)
                                };
                                for feed in feeds {
                                    send_hb(feed);
                                }
                            }
                        });
                    }
                }
                if let Some((reply, bytes)) = step.snapshot {
                    reply(bytes);
                }
                for (event, commit) in step.events {
                    events_tx.send_with_commit(event, commit);
                }
                for feed in step.feeds {
                    send(feed);
                }
            }
        });
        publisher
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
    let _ = mirrored.attach_headless(workspace, events_tx, runtime, closed);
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
        PhoneUp::MerkleProbe {
            generation,
            domain,
            target_root,
            prefixes,
        } => {
            let views = phones.views_for(device);
            let merkle = ClassBMerkle::from_synced(&ws.synced, &views);
            let answers = merkle.answer_probe(domain, &prefixes);
            Some(HostUpdate::MerkleReply {
                generation,
                domain,
                target_root,
                answers,
            })
        }
        PhoneUp::MerkleFetch {
            generation,
            domain,
            target_root,
            keys,
        } => {
            let views = phones.views_for(device);
            let (entries, deleted) =
                ClassBMerkle::from_synced(&ws.synced, &views)
                    .answer_fetch(domain, &keys);
            Some(HostUpdate::MerklePut {
                generation,
                domain,
                target_root,
                entries,
                chunks: Vec::new(),
                deleted,
            })
        }
        PhoneUp::SyncClassA(state) => {
            emit(WorkspaceEvent::SyncClassA(state.clone()));
            ws.apply(&HostUpdate::ClassADelta(state), now_wall().as_nanos());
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

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use heiko_agent::{
        event::{RunEvent, StopReason},
        tool::RunId,
    };
    use heiko_crdt::dot::{HlcClock, ReplicaId};
    use heiko_ui_state::{
        update::HostUpdate,
        view::{Origin, RunView},
        workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
    };

    /// #85: the desktop window answers phones from its own replica and
    /// sends them what it applies. Before, it dropped `mirrored`, so a
    /// phone paired to the desktop app got no snapshot and no updates.
    #[test]
    fn window_mirror_answers_snapshots_and_publishes_what_it_applies() {
        use std::sync::{Arc, Mutex, mpsc};

        use heiko_ui_plugin::app::App as _;
        use heiko_ui_state::catalog::{Catalog, Project};

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let ws = Arc::new(Mutex::new(HeadlessWorkspace::new(
            ReplicaId::from_bytes([4; 16]),
        )));
        let (mirror, mirrored) = crate::mirror::Mirror::new();
        let closed = tokio_util::sync::CancellationToken::new();
        let publisher = mirrored.attach_headless(
            Arc::clone(&ws),
            crate::host::HostEventsTx::disconnected(),
            runtime.handle(),
            closed.clone(),
        );

        let (feeds_tx, feeds_rx) = mpsc::channel();
        let feeds_tx = Mutex::new(feeds_tx);
        mirror.mirror(Some(Arc::new(move |feed| {
            let _ = feeds_tx.lock().unwrap().send(feed.body);
        })));
        let (snap_tx, snap_rx) = mpsc::channel();
        let snap_tx = Mutex::new(snap_tx);
        mirror.snapshot(Box::new(move |snapshot| {
            let _ = snap_tx.lock().unwrap().send(snapshot);
        }));
        snap_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("the window's mirror answers a phone's snapshot");

        while feeds_rx.try_recv().is_ok() {}
        let mut catalog = Catalog::default();
        catalog.projects.push(Project::new("heiko", "heiko", []));
        let update = HostUpdate::catalog(catalog);
        let events = publisher.apply(&mut ws.lock().unwrap(), &update, 1);
        assert!(events.is_empty());
        let body = feeds_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("the window publishes what it applied");
        let sent: HostUpdate = heiko_crdt::canonical::decode(&body).unwrap();
        assert_eq!(sent, update);
        closed.cancel();
    }

    #[test]
    fn desktop_host_and_headless_paths_share_nanosecond_hlc_unit() {
        let instant = UNIX_EPOCH + Duration::new(1_760_000_000, 123_456_789);
        let expected_ns = 1_760_000_000_123_456_789u64;

        let desktop = super::wall_nanos_at(instant);
        let host = super::super::crdt::crdt_wall_nanos_at(instant);
        let headless = crate::serve::serve_wall_nanos_at(instant);
        let shared = heiko_ui_state::class_a::wall_nanos_at(instant);

        assert_eq!(desktop.as_nanos(), expected_ns);
        assert_eq!(desktop, host);
        assert_eq!(desktop, headless);
        assert_eq!(desktop, shared);

        // Exercise the attached desktop `HeadlessWorkspace` path that triggers
        // `Replica::stamp_close_run` when a sub-agent run is cancelled, and
        // verify its HLC physical component is in nanoseconds (comparable with
        // host/headless/phone).
        let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([1; 16]));
        let parent = RunId(std::sync::Arc::from("parent"));
        let child = RunId(std::sync::Arc::from("child"));
        let mut child_view = RunView::new(child.clone(), "child", "agent", "m");
        child_view.origin = Origin::SubAgent {
            parent: parent.clone(),
        };
        ws.apply(&HostUpdate::Run(Box::new(child_view)), desktop.as_nanos());
        let applied = ws.apply_streamed(
            &RunEvent::RunEnd {
                run: child.clone(),
                parent: Some(parent),
                stop: StopReason::Cancelled,
                cost: Default::default(),
            },
            desktop.as_nanos(),
        );
        let close_stamp = match applied.close_run {
            Some(WorkspaceEvent::CloseRun {
                run,
                class_a: Some(stamp),
            }) if run == child => stamp.stamp,
            other => panic!("expected stamped CloseRun, got {other:?}"),
        };

        let mut host_clock = HlcClock::new(ReplicaId::from_bytes([2; 16]));
        let host_stamp = host_clock.tick_wall(host);
        assert_eq!(close_stamp.wall_nanos(), host_stamp.wall_nanos());
        assert_eq!(close_stamp.wall_nanos().as_nanos(), expected_ns);
    }
}
