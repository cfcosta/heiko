//! Runnable Rune desktop entrypoint for Heiko.
//!
//! Supports both `--demo` (scripted sample workspace, zero host startup) and
//! live host mode wired directly to [`heiko_ui::host::Host::drive`] with
//! zero legacy toolkit dependencies.
//!
//! Headless snapshot example:
//! ```text
//! env -u WAYLAND_DISPLAY -u DISPLAY cargo run --release -p heiko \
//!     --bin heiko-rune -- --demo --snap /tmp/heiko-rune-bin.png
//! ```

#![forbid(unsafe_code)]

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, mpsc as std_mpsc},
    time::{SystemTime, UNIX_EPOCH},
};

mod scripted_demo;

use clap::{Parser, Subcommand};
use heiko_agent::tool::RunId as AgentRunId;
use heiko_ui::{
    accounts::Credentials,
    host::{
        FrontendEffects,
        Host,
        HostChannels,
        HostConfig,
        HostEventsTx,
        HostOut,
        MirrorPublisher,
        dispatch_frontend_effect,
    },
    mirror::Mirrored,
    notify::Notifier,
};
use heiko_ui_kit_rune::assets::{register_fonts, with_heiko_fonts};
#[cfg(test)]
use heiko_ui_plugin::OwnerId;
use heiko_ui_plugin::points::{self, AtApp};
use heiko_ui_rune::{
    ComposerImage,
    DesktopAction,
    RuneShellState,
    ShellAction,
    handle_key,
    view,
};
use heiko_ui_state::{
    catalog::Catalog,
    route::Route,
    setup::SetupStep,
    update::HostUpdate,
    workspace::{HostCommand, WorkspaceEvent},
};
use rune::{App, AppSpec, Env, Runtime, TextEdit, Tx, Waker};
use tokio_util::sync::CancellationToken;

const DESKTOP_SIZE: (f32, f32) = (1440.0, 900.0);
const PHONE_SIZE: (f32, f32) = (390.0, 844.0);
const MIN_WINDOW_SIZE: (f32, f32) = (360.0, 560.0);

#[derive(Debug, PartialEq, Subcommand)]
enum Command {
    /// Run heiko headlessly as a remote server for phones and remote clients
    Serve(ServeArgs),
    /// Test an agent workspace or one app offline without publishing
    Test {
        /// Folder containing agent.luau or app.luau
        path: PathBuf,
    },
}

#[derive(Debug, Default, PartialEq, clap::Args)]
struct ServeArgs {
    /// Bind address (default port: 7443)
    #[arg(long, value_name = "IP[:PORT]", value_parser = heiko_ui::serve::parse_listen)]
    listen: Option<std::net::SocketAddr>,

    /// Default model id
    #[arg(long, value_name = "ID")]
    model: Option<String>,

    /// Open and display a pairing QR code on startup
    #[arg(long)]
    pair: bool,

    /// List paired devices and exit
    #[arg(long)]
    devices: bool,
}

#[derive(Debug, Default, PartialEq, Parser)]
#[command(name = "heiko", version, about = "Heiko desktop app")]
struct Args {
    #[command(subcommand)]
    command: Option<Command>,

    /// Open the demo workspace without starting a live host
    #[arg(long)]
    demo: bool,

    /// Start on the trusted native window layout
    #[arg(long)]
    native_root: bool,

    /// Run a custom Luau demo script (implies --demo)
    #[arg(long, value_name = "PATH")]
    demo_script: Option<PathBuf>,

    /// Open the demo session already finished
    #[arg(long)]
    finished: bool,

    /// Stop the demo script after n updates
    #[arg(long, value_name = "N")]
    steps: Option<usize>,

    /// Open a named demo screen or page:<plugin>/<page>
    #[arg(long, value_name = "SCREEN")]
    open: Option<String>,

    /// Open at phone dimensions (390x844), or centered phone preview with --frame
    #[arg(long)]
    phone: bool,

    /// Lay out at exact logical pixel dimensions
    #[arg(long, value_name = "WxH", value_parser = parse_frame)]
    frame: Option<(f32, f32)>,

    /// Render a headless PNG snapshot via Rune tooling and exit
    #[arg(long, value_name = "PATH")]
    snap: Option<PathBuf>,

    /// Replay clicks and keys from a Rune script before the snapshot
    #[arg(long, value_name = "FILE.json", requires = "snap")]
    script: Option<PathBuf>,

    /// Take the snapshot after this many seconds
    #[arg(long, value_name = "SECONDS", requires = "snap")]
    at: Option<f64>,

    /// Select a named Rune scene (inbox, new_run, run, search, slash)
    #[arg(long, value_name = "NAME")]
    scene: Option<String>,

    /// Default model id for live host mode
    #[arg(long, value_name = "ID")]
    model: Option<String>,

    /// Queue an initial prompt on launch
    #[arg(long, value_name = "TEXT")]
    prompt: Option<String>,

    /// Disable looping motion and use plain fades
    #[arg(long)]
    reduce_motion: bool,
}

impl Args {
    fn normalize(mut self) -> Self {
        if self.demo_script.is_some() {
            self.demo = true;
        }
        self
    }

    fn viewport_size(&self) -> (f32, f32) {
        if let Some(frame) = self.frame {
            frame
        } else if self.phone {
            PHONE_SIZE
        } else {
            DESKTOP_SIZE
        }
    }

    const fn phone_preview(&self) -> bool {
        self.phone && self.frame.is_some()
    }

    const fn uses_rich_demo(&self) -> bool {
        self.demo
            && self.demo_script.is_none()
            && (self.open.is_some() || self.finished || self.steps.is_some())
    }

    fn rune_tooling_args(&self) -> Vec<String> {
        let mut forwarded = Vec::new();
        if let Some(path) = &self.snap {
            forwarded.push("--snap".to_owned());
            forwarded.push(path.display().to_string());
        }
        if let Some(path) = &self.script {
            forwarded.push("--script".to_owned());
            forwarded.push(path.display().to_string());
        }
        if let Some(at) = self.at {
            forwarded.push("--at".to_owned());
            forwarded.push(at.to_string());
        }
        if let Some(scene) = &self.scene {
            forwarded.push("--scene".to_owned());
            forwarded.push(scene.clone());
        }
        forwarded
    }
}

fn parse_frame(raw: &str) -> Result<(f32, f32), String> {
    let Some((w, h)) = raw.split_once('x') else {
        return Err(format!(
            "invalid --frame '{raw}': expected <width>x<height>"
        ));
    };
    let w: f32 = w
        .parse()
        .map_err(|_| format!("invalid --frame width '{w}'"))?;
    let h: f32 = h
        .parse()
        .map_err(|_| format!("invalid --frame height '{h}'"))?;
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return Err(format!(
            "invalid --frame '{raw}': width and height must be positive"
        ));
    }
    Ok((w, h))
}

/// Clicks are handled on Rune's main thread, in order with host updates.
enum DesktopInput {
    Host(HostOut),
    Open(Route),
}

/// Live host connection owned by the desktop Rune process.
struct LiveBridge {
    host: Arc<Host>,
    events_tx: HostEventsTx,
    /// The phone mirror, until the first poll attaches it to the window's
    /// workspace; then what the window publishes to phones (#85).
    mirrored: Option<Mirrored>,
    publisher: MirrorPublisher,
    updates_rx: std_mpsc::Receiver<DesktopInput>,
    notifier: Notifier,
    waker_slot: Arc<Mutex<Option<Waker>>>,
    closed: CancellationToken,
    _instance_lock: Option<std::fs::File>,
}

impl LiveBridge {
    fn start(
        host: Arc<Host>,
        channels: HostChannels,
        instance_lock: Option<std::fs::File>,
    ) -> Self {
        let HostChannels {
            events_tx,
            mut updates_rx,
            mirrored,
            closed,
        } = channels;
        let (std_tx, std_rx) = std_mpsc::channel();
        let waker_slot: Arc<Mutex<Option<Waker>>> = Arc::new(Mutex::new(None));
        let wake_ref = Arc::clone(&waker_slot);
        let stop = closed.clone();
        let deliver = move |input: DesktopInput| {
            std_tx.send(input).ok()?;
            if let Ok(slot) = wake_ref.lock()
                && let Some(waker) = slot.as_ref()
            {
                waker();
            }
            Some(())
        };
        let clicked = deliver.clone();
        let notifier = Notifier::new(host.slots(), move |route| {
            let _ = clicked(DesktopInput::Open(route));
        });

        // Forward async `HostOut` updates onto a non-blocking std channel and
        // wake Rune's event loop whenever a new update arrives.
        host.spawn(async move |_host| {
            loop {
                tokio::select! {
                    biased;
                    () = stop.cancelled() => break,
                    item = updates_rx.recv() => {
                        let Some((out, guard)) = item else {
                            break;
                        };
                        drop(guard);
                        if deliver(DesktopInput::Host(out)).is_none() {
                            break;
                        }
                    }
                }
            }
        });

        Self {
            host,
            events_tx,
            mirrored: Some(mirrored),
            publisher: MirrorPublisher::default(),
            updates_rx: std_rx,
            notifier,
            waker_slot,
            closed,
            _instance_lock: instance_lock,
        }
    }

    fn attach_waker(&self, waker: Waker) {
        if let Ok(mut slot) = self.waker_slot.lock() {
            *slot = Some(waker);
        }
    }

    fn poll(&mut self, state: &mut RuneShellState, tx: &mut Tx) -> bool {
        if let Some(mirrored) = self.mirrored.take() {
            // Phones are answered from the window's own replica, as
            // `heiko serve` answers them from its own.
            self.publisher = self.host.attach_mirror(
                mirrored,
                Arc::clone(&state.workspace),
                self.events_tx.clone(),
                self.closed.clone(),
            );
        }
        let mut changed = false;
        while let Ok(input) = self.updates_rx.try_recv() {
            match input {
                DesktopInput::Host(out) => {
                    changed |= apply_host_out(
                        state,
                        &self.publisher,
                        &mut self.notifier,
                        out,
                    );
                }
                DesktopInput::Open(route) => {
                    state.navigate_workspace(route);
                    tx.focus_window("main");
                    changed = true;
                }
            }
        }
        changed |=
            forward_desktop_events(state, |event| self.events_tx.send(event));
        changed
    }

    fn shutdown(&self) {
        self.closed.cancel();
        if let Ok(slot) = self.waker_slot.lock()
            && let Some(waker) = slot.as_ref()
        {
            waker();
        }
    }
}

/// In-memory plugin host driver for `heiko --demo --open <screen>` (and
/// `--finished` / `--steps`), backed by [`heiko_demo::DemoHost`].
struct RichDemoBridge {
    host: Arc<heiko_demo::DemoHost>,
    next_run: usize,
}

impl RichDemoBridge {
    fn new(host: Arc<heiko_demo::DemoHost>) -> Self {
        Self { host, next_run: 1 }
    }

    fn poll(&mut self, state: &mut RuneShellState, now_nanos: u64) -> bool {
        let events = state.take_workspace_events();

        let mut changed = false;
        for event in events {
            match event {
                WorkspaceEvent::Command(HostCommand::PluginFetch {
                    plugin,
                    key,
                    query,
                }) => {
                    let reply = self
                        .host
                        .fetch(&plugin, query)
                        .map(Box::new)
                        .map_err(|e| e.to_string());
                    state.apply_host_update(
                        &HostUpdate::PluginFetched { plugin, key, reply },
                        now_nanos,
                    );
                    changed = true;
                }
                WorkspaceEvent::Command(HostCommand::PluginAct {
                    plugin,
                    action,
                    request,
                    setup_scope,
                }) => {
                    let answer = request.and_then(|request| {
                        heiko_demo::app_change::reply(&plugin, &action).map(
                            |reply| {
                                heiko_demo::app_change::answer(
                                    &plugin, request, reply,
                                )
                            },
                        )
                    });
                    if let Some(updates) = answer {
                        for update in &updates {
                            state.apply_host_update(update, now_nanos);
                        }
                        changed = true;
                        continue;
                    }
                    let error = match self.host.act(&plugin, action) {
                        Ok(reply) => {
                            let error = reply
                                .as_ref()
                                .and_then(HostUpdate::plugin_action_error);
                            if let Some(reply) = reply {
                                state.apply_host_update(
                                    &HostUpdate::PluginReply {
                                        plugin: plugin.clone(),
                                        reply,
                                        request,
                                        setup_scope,
                                    },
                                    now_nanos,
                                );
                            }
                            let catalog =
                                self.host.catalog(heiko_demo::catalog());
                            state.apply_host_update(
                                &HostUpdate::Catalog(Box::new(catalog)),
                                now_nanos,
                            );
                            error
                        }
                        Err(error) => Some(format!("{error:#}")),
                    };
                    if let Some(request) = request {
                        state.apply_host_update(
                            &HostUpdate::PluginActionFinished(heiko_ui_plugin::client_surface::PluginActionFinished{
                                plugin,
                                request,
                                error,
                            }),
                            now_nanos,
                        );
                    } else if let Some(error) = error {
                        state.apply_host_update(
                            &HostUpdate::alert(plugin, error),
                            now_nanos,
                        );
                    }
                    changed = true;
                }
                WorkspaceEvent::Command(HostCommand::PluginSettings {
                    plugin,
                    edit,
                }) => {
                    self.host.save_settings(&plugin, edit);
                    let catalog = self.host.catalog(heiko_demo::catalog());
                    state.apply_host_update(
                        &HostUpdate::Catalog(Box::new(catalog)),
                        now_nanos,
                    );
                    changed = true;
                }
                WorkspaceEvent::Command(HostCommand::Picture {
                    picture,
                    ..
                }) => {
                    state.apply_host_update(
                        &HostUpdate::Picture {
                            picture,
                            data: Some(heiko_demo::upload_bytes()),
                            error: None,
                        },
                        now_nanos,
                    );
                    changed = true;
                }
                WorkspaceEvent::Command(HostCommand::Change { run }) => {
                    let update = state.with_workspace(|ws| {
                        heiko_demo::change_update(ws, &run)
                    });
                    state.apply_host_update(&update, now_nanos);
                    changed = true;
                }
                WorkspaceEvent::Command(HostCommand::NewRun {
                    prompt,
                    model,
                    checkout,
                    issue,
                    request,
                    ..
                }) => {
                    let id = AgentRunId(
                        format!("demo-new-{}", self.next_run).into(),
                    );
                    self.next_run += 1;
                    let title = heiko_ui_state::titles::from_text(&prompt);
                    let mut view = heiko_ui_state::view::RunView::new(
                        id,
                        title,
                        "coder",
                        &model.model,
                    )
                    .started("just now");
                    view.checkout = checkout;
                    view.issue = issue;
                    view.push_user(&prompt);
                    view.status = heiko_ui_state::view::RunStatus::Running;
                    state.apply_host_update(
                        &HostUpdate::started(view, request),
                        now_nanos,
                    );
                    changed = true;
                }
                WorkspaceEvent::Command(HostCommand::Cancel { run }) => {
                    state.apply_host_update(
                        &HostUpdate::Event(
                            heiko_agent::event::RunEvent::RunEnd {
                                run,
                                stop: heiko_agent::event::StopReason::Cancelled,
                                cost: 0.0,
                            },
                        ),
                        now_nanos,
                    );
                    changed = true;
                }
                _ => {}
            }
        }
        changed
    }
}

enum DemoDriver {
    Scripted(scripted_demo::ScriptedDemoHost),
    Rich(RichDemoBridge),
}

impl DemoDriver {
    fn poll(&mut self, state: &mut RuneShellState, now_nanos: u64) -> bool {
        match self {
            Self::Scripted(host) => host.poll(state, now_nanos),
            Self::Rich(host) => host.poll(state, now_nanos),
        }
    }
}

static LIVE_BRIDGE: OnceLock<Mutex<Option<LiveBridge>>> = OnceLock::new();
static DEMO_DRIVER: OnceLock<Mutex<Option<DemoDriver>>> = OnceLock::new();

fn live_bridge_slot() -> &'static Mutex<Option<LiveBridge>> {
    LIVE_BRIDGE.get_or_init(|| Mutex::new(None))
}

fn demo_driver_slot() -> &'static Mutex<Option<DemoDriver>> {
    DEMO_DRIVER.get_or_init(|| Mutex::new(None))
}

fn install_live_bridge(bridge: LiveBridge) {
    if let Ok(mut slot) = live_bridge_slot().lock() {
        *slot = Some(bridge);
    }
}

fn install_demo_driver(driver: DemoDriver) {
    if let Ok(mut slot) = demo_driver_slot().lock() {
        *slot = Some(driver);
    }
}

fn setup_live_bridge(_state: &mut RuneShellState, waker: Waker) {
    if let Ok(slot) = live_bridge_slot().lock()
        && let Some(bridge) = slot.as_ref()
    {
        bridge.attach_waker(waker);
    }
}

fn poll_live_bridge(
    state: &mut RuneShellState,
    _now: f64,
    tx: &mut Tx,
) -> bool {
    let mut changed = false;
    if let Ok(mut slot) = live_bridge_slot().lock()
        && let Some(bridge) = slot.as_mut()
        && bridge.poll(state, tx)
    {
        changed = true;
    }
    if let Ok(mut slot) = demo_driver_slot().lock()
        && let Some(demo) = slot.as_mut()
        && demo.poll(state, now_nanos())
    {
        changed = true;
    }
    changed |= state.poll_documents(tx);
    for text in state.take_clipboard() {
        tx.copy(text);
        changed = true;
    }
    for action in state.take_desktop_actions() {
        execute_desktop_action(&action);
    }
    changed
}

fn shutdown_live_bridge(_state: &mut RuneShellState, _tx: &mut Tx) {
    if let Ok(mut slot) = live_bridge_slot().lock()
        && let Some(bridge) = slot.take()
    {
        bridge.shutdown();
    }
    if let Ok(mut slot) = demo_driver_slot().lock() {
        let _ = slot.take();
    }
}

/// Delivers workspace intents and then processes native desktop actions.
fn forward_desktop_events(
    state: &mut RuneShellState,
    mut send: impl FnMut(WorkspaceEvent),
) -> bool {
    let events = state.take_workspace_events();
    let changed = !events.is_empty();
    for event in events {
        send(event);
    }
    for action in state.take_desktop_actions() {
        execute_desktop_action(&action);
    }
    changed
}

fn now_nanos() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DesktopPlatform {
    Linux,
    MacOs,
    Windows,
}

impl DesktopPlatform {
    const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LaunchCommand {
    program: String,
    args: Vec<String>,
}

fn platform_open_command(
    platform: DesktopPlatform,
    target: &str,
) -> LaunchCommand {
    match platform {
        DesktopPlatform::MacOs => LaunchCommand {
            program: "open".to_owned(),
            args: vec![target.to_owned()],
        },
        DesktopPlatform::Windows => LaunchCommand {
            program: "cmd".to_owned(),
            args: vec![
                "/C".to_owned(),
                "start".to_owned(),
                String::new(),
                target.to_owned(),
            ],
        },
        DesktopPlatform::Linux => LaunchCommand {
            program: "xdg-open".to_owned(),
            args: vec![target.to_owned()],
        },
    }
}

fn plan_desktop_action(
    action: &DesktopAction,
    platform: DesktopPlatform,
) -> LaunchCommand {
    match action {
        DesktopAction::OpenUrl(url) => platform_open_command(platform, url),
        DesktopAction::OpenPath(path) => {
            let target = path.to_string_lossy().into_owned();
            platform_open_command(platform, &target)
        }
        DesktopAction::RevealPath(path) => match platform {
            DesktopPlatform::MacOs => LaunchCommand {
                program: "open".to_owned(),
                args: vec![
                    "-R".to_owned(),
                    path.to_string_lossy().into_owned(),
                ],
            },
            DesktopPlatform::Windows => LaunchCommand {
                program: "explorer.exe".to_owned(),
                args: vec![format!("/select,{}", path.display())],
            },
            DesktopPlatform::Linux => {
                let dir = if path.is_dir() {
                    path.as_path()
                } else {
                    path.parent()
                        .filter(|p| !p.as_os_str().is_empty())
                        .unwrap_or(path.as_path())
                };
                LaunchCommand {
                    program: "xdg-open".to_owned(),
                    args: vec![dir.to_string_lossy().into_owned()],
                }
            }
        },
    }
}

impl LaunchCommand {
    fn run(self) -> Result<(), String> {
        // Arguments can include an OAuth URL with login hints. Only the
        // launcher name and the OS error or exit status may be reported.
        let status = std::process::Command::new(&self.program)
            .args(self.args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|err| format!("cannot run {}: {err}", self.program))?;
        if !status.success() {
            return Err(format!("{} failed ({status})", self.program));
        }
        Ok(())
    }
}

fn execute_desktop_action(action: &DesktopAction) {
    let command = plan_desktop_action(action, DesktopPlatform::current());
    // Some desktop launchers wait for the application to exit. Reap the
    // process off the Rune thread so the window remains responsive.
    if let Err(err) = std::thread::Builder::new().spawn(move || {
        if let Err(err) = command.run() {
            eprintln!("heiko: desktop launch failed: {err}");
        }
    }) {
        eprintln!("heiko: cannot start desktop launcher thread: {err}");
    }
}

/// Applies one host output to the window and publishes it to phones
/// through the shared mirror step (#85).
struct DesktopEffects;

impl FrontendEffects for DesktopEffects {
    fn open_url(&mut self, url: String) {
        execute_desktop_action(&DesktopAction::OpenUrl(url));
    }
}

fn apply_host_out(
    state: &mut RuneShellState,
    publisher: &MirrorPublisher,
    notifier: &mut Notifier,
    out: HostOut,
) -> bool {
    let mut effects = DesktopEffects;
    let Some(out) = dispatch_frontend_effect(out, &mut effects) else {
        return false;
    };
    let now = now_nanos();
    match out {
        HostOut::Update(update) => {
            if let HostUpdate::Alert { title, message } = &update {
                eprintln!("heiko: {title}: {message}");
            }
            let derived = state.apply_host_update(&update, now);
            if matches!(
                update,
                HostUpdate::Catalog(_) | HostUpdate::Snapshot(_)
            ) {
                let waiting = heiko_ui_rune::plugins::contributions_by(
                    state,
                    points::WAITING,
                    &AtApp,
                );
                notifier.waiting(&waiting);
            }
            state.with_workspace(|ws| {
                publisher.update(&ws.synced, &update, derived)
            });
            true
        }
        HostOut::Streamed(event) => {
            notifier.event(&event, |run| {
                state.with_workspace(|ws| {
                    if ws.synced.is_closed(run) {
                        return None;
                    }
                    ws.synced
                        .runs
                        .iter()
                        .find(|view| &view.id == run)
                        .map(|view| view.title.clone())
                })
            });
            let derived = state.apply_run_event(&event);
            publisher.event(&event, derived);
            true
        }
        HostOut::OpenUrl(_) => unreachable!(),
    }
}

fn acquire_instance_lock(data_dir: &Path) -> Result<std::fs::File, String> {
    heiko_ai::files::create_private_dir(data_dir).map_err(|error| {
        format!(
            "cannot create data directory {}: {error}",
            data_dir.display()
        )
    })?;
    let lock_path = data_dir.join("heiko.lock");
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true).write(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let file = opts.open(&lock_path).map_err(|error| {
        format!("cannot open lock file {}: {error}", lock_path.display())
    })?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(format!(
            "heiko is already running (lock held on {})",
            lock_path.display()
        )),
        Err(std::fs::TryLockError::Error(error)) => {
            Err(format!("cannot lock {}: {error}", lock_path.display()))
        }
    }
}

fn parse_plugin_page_route(open: &str) -> Option<Route> {
    let rest = open.strip_prefix("page:")?;
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (plugin, page) = path.split_once('/')?;
    let params = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (key.to_owned(), value.to_owned())
        })
        .collect();
    Some(Route::Plugin {
        plugin: plugin.to_owned(),
        page: page.to_owned(),
        params,
    })
}

fn new_configured_shell_state(
    viewport: (f32, f32),
    phone_preview: bool,
) -> RuneShellState {
    let layout_width = if phone_preview {
        PHONE_SIZE.0
    } else {
        viewport.0
    };
    let mut state = RuneShellState::new_workspace(layout_width);
    state.window_size = viewport;
    state.set_phone_preview(phone_preview);
    state
}

fn apply_shell_open(state: &mut RuneShellState, screen: &str) -> bool {
    match screen {
        "search" => {
            state.apply(ShellAction::OpenSearch);
            state.search_input = TextEdit::new("re".to_owned());
            true
        }
        "slash" => {
            state.set_composer_text("/");
            true
        }
        // New run with one launch starting and one the host could not
        // start (issues #101, #102).
        "new_run_launches" => {
            state.navigate_workspace(heiko_ui_state::route::Route::NewRun);
            let now = now_nanos();
            let model = state.active_model_choice();
            let mut requests = Vec::new();
            for prompt in [
                "Honor Retry-After on 429s and add tests",
                "Split the sync seam into its own crate",
            ] {
                let events = state.update_workspace(|ws| {
                    let events = ws.launch_new_run(
                        prompt.to_owned(),
                        Vec::new(),
                        model.clone(),
                        now,
                    );
                    (events.clone(), events)
                });
                requests.extend(events.into_iter().filter_map(|e| match e {
                    WorkspaceEvent::Command(HostCommand::NewRun {
                        request,
                        ..
                    }) => Some(request),
                    _ => None,
                }));
            }
            if let Some(request) = requests.pop() {
                state.apply_host_update(
                    &HostUpdate::LaunchFailed {
                        request,
                        error: "The selected agent was removed while the run was starting."
                            .into(),
                    },
                    now,
                );
            }
            true
        }
        _ => {
            if let Some(route) = parse_plugin_page_route(screen) {
                state.navigate_workspace(route);
                return true;
            }
            if let Some(shell_route) = Route::parse(screen) {
                state.apply(ShellAction::Navigate(shell_route));
                return true;
            }
            false
        }
    }
}

fn activate_default_root(state: &mut RuneShellState, native_root: bool) {
    if native_root
        || state.packaged_root_recovery()
        || !matches!(
            state.selected_root(),
            heiko_ui_rune::shell::root::Choice::Bundled
        )
    {
        return;
    }
    #[cfg(test)]
    {
        install_default_root(state);
    }
    #[cfg(not(test))]
    {
        if let Err(error) = heiko_ui_rune::shell::root::activate(state) {
            eprintln!(
                "heiko: native recovery after a Luau root failure: {error}"
            );
        }
    }
}

fn warm_fetched_trees(
    state: &mut RuneShellState,
    bridge: &mut RichDemoBridge,
    viewport: (f32, f32),
) {
    let now = now_nanos();
    for _ in 0..3 {
        let mut rt =
            Runtime::new(state.clone(), view, viewport, Env::new(true, 1.0));
        register_fonts(&mut rt);
        rt.frame(0.0);
        if !bridge.poll(state, now) {
            break;
        }
    }
}

fn build_rich_demo_state(
    args: &Args,
) -> anyhow::Result<(RuneShellState, RichDemoBridge)> {
    let viewport = args.viewport_size();
    let phone_preview = args.phone_preview();
    let mut state = new_configured_shell_state(viewport, phone_preview);
    let now = now_nanos();

    let mut main_run = heiko_demo::retry_after();
    if let Some(steps) = args.steps {
        for (_, update) in heiko_demo::script().into_iter().take(steps) {
            main_run.update(update);
        }
    } else if args.finished {
        for (_, update) in heiko_demo::script() {
            main_run.update(update);
        }
    } else {
        for (_, update) in heiko_demo::script() {
            let stop_after_turn_two = matches!(
                &update,
                heiko_ui_state::view::RunUpdate::Event(
                    heiko_agent::event::RunEvent::TurnEnd { turn: 2, .. }
                )
            );
            main_run.update(update);
            if stop_after_turn_two {
                break;
            }
        }
    }

    let base_catalog = heiko_demo::catalog();
    let demo_host = Arc::new(heiko_demo::DemoHost::new(&base_catalog)?);
    let full_catalog = demo_host.catalog(base_catalog);

    state.apply_host_update(&HostUpdate::History(heiko_demo::history()), now);
    state.apply_host_update(&HostUpdate::Run(Box::new(main_run)), now);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(full_catalog)), now);
    state.apply_host_update(
        &HostUpdate::Review {
            run: AgentRunId(Arc::from("mutants-triage")),
            review: Box::new(heiko_demo::mutants_pull_request()),
        },
        now,
    );
    state.update_workspace(|ws| {
        heiko_demo::github_sign_in(ws, &demo_host, heiko_demo::signed_in());
        heiko_demo::chatgpt_data(
            ws,
            &demo_host,
            heiko_demo::chatgpt(heiko_demo::connected()),
        );
        ((), Vec::new())
    });

    if state.is_compact() {
        state.navigate_workspace(Route::board());
    } else {
        state.navigate_workspace(Route::Run(heiko_demo::run_id()));
    }

    if let Some(screen) = args.open.as_deref() {
        open_rich_demo_screen(&mut state, &demo_host, screen)?;
    }

    let mut bridge = RichDemoBridge::new(demo_host);
    if let Some(prompt) = args.prompt.clone() {
        state.set_composer_text(prompt);
        state.apply(ShellAction::SubmitPrompt);
        bridge.poll(&mut state, now);
    }

    bridge.poll(&mut state, now);
    activate_default_root(&mut state, args.native_root);
    warm_fetched_trees(&mut state, &mut bridge, viewport);

    Ok((state, bridge))
}

fn open_rich_demo_screen(
    state: &mut RuneShellState,
    demo_host: &heiko_demo::DemoHost,
    screen: &str,
) -> anyhow::Result<()> {
    match screen {
        "search" => {
            state.navigate_workspace(Route::Run(heiko_demo::run_id()));
            state.apply(ShellAction::OpenSearch);
            state.search_input = TextEdit::new("re".to_owned());
            return Ok(());
        }
        "slash" => {
            state.navigate_workspace(Route::Run(heiko_demo::run_id()));
            state.set_composer_text("/");
            return Ok(());
        }
        _ => {}
    }

    let opened = state.update_workspace(|ws| {
        let ok = heiko_demo::open(screen, ws, demo_host);
        let events = if ok && ws.route() == &Route::from(ws.route().tab()) {
            ws.switch_tab(ws.route().tab())
        } else {
            Vec::new()
        };
        (ok, events)
    });
    if opened {
        state.repo_row_menu = (screen == "repository-open")
            .then(|| heiko_ui_plugin::RepoId("bookshop".to_owned()));
        match screen {
            "log" => state.toggle_card("retry-after", heiko_demo::LOG_CALL),
            "status" => {
                state.toggle_card("retry-after", heiko_demo::STATUS_CALL);
            }
            "show" => state.toggle_card("retry-after", heiko_demo::SHOW_CALL),
            "diff" => state.toggle_card("retry-after", heiko_demo::DIFF_CALL),
            "commit" => {
                state.toggle_card("retry-after", heiko_demo::COMMIT_CALL);
            }
            "skill" => state.toggle_card("retry-after", "call_skill"),
            "outputs" | "outputs-saved" => {
                state.select_inspector_tab("Outputs");
            }
            "uploads" => {
                let bytes = heiko_demo::upload_bytes();
                state.apply_host_update(
                    &HostUpdate::Picture {
                        picture: heiko_demo::upload(),
                        data: Some(bytes.clone()),
                        error: None,
                    },
                    now_nanos(),
                );
                state.apply(ShellAction::AttachComposerImage(
                    ComposerImage::from_bytes(
                        "heiko-demo-dashboard.png",
                        "image/png",
                        &bytes,
                        Some((900, 480)),
                    ),
                ));
            }
            _ => {}
        }
        return Ok(());
    }

    if apply_shell_open(state, screen) {
        return Ok(());
    }

    anyhow::bail!("unknown demo screen '{screen}'");
}

fn build_demo_state(
    args: &Args,
) -> anyhow::Result<(RuneShellState, DemoDriver)> {
    // Scripted hosts supply their own catalog. They still need the same
    // client contributions as the full demo to render that catalog.
    heiko::install();
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    heiko_luau_plugins::pool::set_jobs((cores / 2).max(1));
    let _ = heiko::load_built_in_plugins();
    if args.uses_rich_demo() {
        let (state, bridge) = build_rich_demo_state(args)?;
        return Ok((state, DemoDriver::Rich(bridge)));
    }

    let viewport = args.viewport_size();
    let phone_preview = args.phone_preview();
    let mut state = new_configured_shell_state(viewport, phone_preview);

    let mut host = match args.demo_script.as_deref() {
        Some(path) => scripted_demo::ScriptedDemoHost::from_file(path)?,
        None => scripted_demo::ScriptedDemoHost::default_demo()?,
    };
    host.init(&mut state, now_nanos())?;
    if state.is_compact() {
        state.navigate_workspace(Route::board());
    }
    if let Some(screen) = args.open.as_deref()
        && !apply_shell_open(&mut state, screen)
    {
        anyhow::bail!("unknown screen '{screen}' for scripted demo");
    }
    if let Some(prompt) = args.prompt.clone() {
        state.navigate_workspace(Route::NewRun);
        state.set_composer_text(prompt);
        state.apply(ShellAction::SubmitPrompt);
        host.poll(&mut state, now_nanos());
    }

    state.take_workspace_events();
    Ok((state, DemoDriver::Scripted(host)))
}

fn build_live_state(
    args: &Args,
    catalog: Option<Catalog>,
    signed_in: bool,
) -> RuneShellState {
    let viewport = args.viewport_size();
    let mut state = new_configured_shell_state(viewport, args.phone_preview());
    if let Some(catalog) = catalog {
        state.apply_host_update(
            &HostUpdate::Catalog(Box::new(catalog)),
            now_nanos(),
        );
    }
    if !signed_in {
        state.update_workspace(|ws| {
            let events = ws.start_setup(SetupStep::Welcome);
            ((), events)
        });
    }
    if let Some(screen) = args.open.as_deref() {
        if let Some(route) = parse_plugin_page_route(screen) {
            state.navigate_workspace(route);
        } else if !apply_shell_open(&mut state, screen) {
            eprintln!(
                "heiko: --open {screen} is only available with --demo \
                 (use page:<plugin>/<page> for a live plugin page)"
            );
        }
    }

    state.take_workspace_events();
    if let Some(prompt) = args.prompt.clone() {
        state.navigate_workspace(Route::NewRun);
        state.set_composer_text(prompt);
        state.apply(ShellAction::SubmitPrompt);
    }
    state
}

fn desktop_app_spec(viewport: (f32, f32)) -> AppSpec<RuneShellState> {
    with_heiko_fonts(AppSpec::<RuneShellState> {
        min_size: Some(MIN_WINDOW_SIZE),
        scenes: &[
            ("issues", |s| {
                s.apply(ShellAction::Navigate(Route::board()));
            }),
            ("new_run", |s| {
                s.apply(ShellAction::Navigate(Route::NewRun));
            }),
            ("run", |s| {
                s.apply(ShellAction::Navigate(Route::run_id("run-1")));
            }),
            ("search", |s| {
                s.apply(ShellAction::OpenSearch);
            }),
            ("slash", |s| {
                s.apply(ShellAction::Navigate(Route::NewRun));
                s.set_composer_text("/g");
            }),
        ],
        setup: Some(setup_live_bridge),
        poll: Some(poll_live_bridge),
        on_key: Some(handle_key),
        ..AppSpec::new("Heiko", viewport, RuneShellState::sample, view)
    })
}

fn run_serve(args: ServeArgs) {
    let credentials = match Credentials::try_default_dir() {
        Ok(creds) => creds,
        Err(error) => {
            eprintln!("heiko serve: {error}");
            std::process::exit(1);
        }
    };
    if args.devices {
        match heiko_ui::serve::list_paired_devices(&credentials.dir) {
            Ok(devices) if devices.is_empty() => {
                println!("No paired devices.");
            }
            Ok(devices) => {
                for device in devices {
                    let seen = device.last_seen.as_deref().unwrap_or("never");
                    println!(
                        "{}\t{}\tpaired={}\tlast_seen={}",
                        device.id, device.name, device.paired_at, seen
                    );
                }
            }
            Err(error) => {
                eprintln!("heiko serve: {error:#}");
                std::process::exit(1);
            }
        }
        return;
    }

    let data_dir = match HostConfig::try_data_dir() {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("heiko serve: {error}");
            std::process::exit(1);
        }
    };
    let _ = heiko_ai::files::create_private_dir(&credentials.dir);

    let _instance_lock = match acquire_instance_lock(&data_dir) {
        Ok(lock) => lock,
        Err(error) => {
            eprintln!("heiko serve: {error}");
            std::process::exit(1);
        }
    };

    heiko::install();
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    heiko_luau_plugins::pool::set_jobs((cores / 2).max(1));
    if let Err(error) = heiko::load_built_in_plugins() {
        eprintln!("heiko serve: could not load built-in plugins: {error:#}");
        std::process::exit(1);
    }

    let home = std::env::var_os("HOME").map(PathBuf::from);
    let settings = HostConfig::settings_in(&credentials.dir);
    let config = HostConfig {
        model: args.model,
        credentials,
        store: data_dir.join("runs.db"),
        repos: data_dir.join("repos"),
        settings,
        repository_list: data_dir.join("repositories.json"),
        home: home.clone(),
        services: heiko::app_services(home.as_deref()),
    };

    let (host, wiring) = match Host::new(config) {
        Ok(pair) => pair,
        Err(error) => {
            eprintln!("heiko serve: could not start host: {error:#}");
            std::process::exit(1);
        }
    };
    let serve_config = heiko_ui::serve::ServeConfig {
        listen: args.listen,
        pair: args.pair,
    };
    if let Err(error) =
        heiko_ui::serve::run_serve_blocking(host, wiring, serve_config)
    {
        eprintln!("heiko serve: {error:#}");
        std::process::exit(1);
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "the offline CLI owns its runtime before any host starts (ADR 0028)"
)]
#[tokio::main(flavor = "current_thread")]
async fn run_test(path: &Path) -> anyhow::Result<()> {
    use heiko_agents::registry::{WorkspaceTest, test_workspace};
    use heiko_luau_plugins::LuauPackageRuntime;

    for result in test_workspace(path, &LuauPackageRuntime).await? {
        match result {
            WorkspaceTest::App {
                entry,
                pages,
                tests,
            } => {
                println!(
                    "ok  {}  (pages: {pages}, tests: {tests})",
                    entry.display()
                );
            }
            WorkspaceTest::Program { triggers, tests } => {
                println!(
                    "ok  agent.luau  (triggers: {triggers}, tests: {tests})"
                );
            }
        }
    }
    Ok(())
}

fn main() {
    let args = Args::parse().normalize();
    match args.command {
        Some(Command::Serve(serve_args)) => return run_serve(serve_args),
        Some(Command::Test { path }) => {
            if let Err(error) = run_test(&path) {
                eprintln!("heiko test: {error:#}");
                std::process::exit(1);
            }
            return;
        }
        None => {}
    }

    let viewport = args.viewport_size();
    let rune_args = args.rune_tooling_args();

    let mut initial_state = if args.demo {
        match build_demo_state(&args) {
            Ok((state, driver)) => {
                install_demo_driver(driver);
                state
            }
            Err(error) => {
                eprintln!("heiko --demo: {error:#}");
                std::process::exit(1);
            }
        }
    } else {
        let data_dir = match HostConfig::try_data_dir() {
            Ok(dir) => dir,
            Err(error) => {
                eprintln!("heiko-rune: {error}");
                std::process::exit(1);
            }
        };
        let credentials = match Credentials::try_default_dir() {
            Ok(creds) => creds,
            Err(error) => {
                eprintln!("heiko-rune: {error}");
                std::process::exit(1);
            }
        };
        let _ = heiko_ai::files::create_private_dir(&credentials.dir);

        let instance_lock = if args.snap.is_none() && args.frame.is_none() {
            match acquire_instance_lock(&data_dir) {
                Ok(lock) => Some(lock),
                Err(error) => {
                    eprintln!("heiko-rune: {error}");
                    std::process::exit(1);
                }
            }
        } else {
            None
        };

        heiko::install();
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        heiko_luau_plugins::pool::set_jobs((cores / 2).max(1));

        let home = std::env::var_os("HOME").map(PathBuf::from);
        let config = HostConfig {
            model: args.model.clone(),
            credentials: credentials.clone(),
            store: data_dir.join("runs.db"),
            repos: data_dir.join("repos"),
            settings: HostConfig::settings_in(&credentials.dir),
            repository_list: data_dir.join("repositories.json"),
            home: home.clone(),
            services: heiko::app_services(home.as_deref()),
        };

        match heiko::load_built_in_plugins().and_then(|()| Host::new(config)) {
            Ok((host, wiring)) => {
                let catalog = host.catalog_now();
                let mut state =
                    build_live_state(&args, Some(catalog), host.signed_in());
                if let Some(directory) = host
                    .host_cx()
                    .services
                    .get::<Arc<dyn heiko_ui_plugin::agents::Directory>>()
                    .cloned()
                {
                    state.set_agent_folder_resolver(Arc::new(move |agent| {
                        directory.workspace(agent)
                    }));
                }
                let (host, channels) = host.drive(wiring);
                install_live_bridge(LiveBridge::start(
                    host,
                    channels,
                    instance_lock,
                ));
                state
            }
            Err(error) => {
                eprintln!("heiko-rune: cannot start agents: {error:#}");
                build_live_state(&args, None, false)
            }
        }
    };

    activate_default_root(&mut initial_state, args.native_root);

    let spec = desktop_app_spec(viewport);
    let chrome = rune::Chrome {
        full_size_content: true,
        // Vertically center macOS's 14pt traffic lights inside our 44pt top bar.
        traffic_lights: Some((16.0, 15.0)),
        drag_regions: true,
    };
    App::new(spec)
        .chrome(chrome)
        .init(move || initial_state)
        .args(rune_args)
        .on_window_focus(|event| {
            if let Ok(mut slot) = live_bridge_slot().lock()
                && let Some(bridge) = slot.as_mut()
            {
                bridge.notifier.set_focused(event.focused());
            }
        })
        .on_quit(shutdown_live_bridge)
        .run();
}

#[cfg(test)]
pub(crate) fn install_default_root(state: &mut RuneShellState) {
    use heiko_ui_rune::shell::root;

    state
        .install_embedded_luau_root(root::embedded_client_modules())
        .expect("install embedded default Luau root");
}

#[cfg(test)]
mod tests {
    use heiko_ui_data::probe::{ProbeRect, runs_out_rect};
    use heiko_ui_rune::{RuneScreenRunner, ShellLayout};
    use heiko_ui_state::models::ModelChoice;

    use super::*;

    #[cfg(unix)]
    #[test]
    fn desktop_launcher_reports_failure_without_disclosing_authorization_url() {
        let url = "https://example.invalid/?id_token_hint=secret&state=nonce";
        let mut command = platform_open_command(DesktopPlatform::Linux, url);
        assert_eq!(command.args, [url]);
        command.program = "/dev/null/missing-opener".into();
        let error = command.clone().run().unwrap_err();
        assert!(error.contains("cannot run"));
        assert!(!error.contains("secret"));

        command.program = "false".into();
        let error = command.run().unwrap_err();
        assert!(error.contains("false failed"));
        assert!(!error.contains("secret"));
    }

    fn parse_cli(args: &[&str]) -> Result<Args, clap::Error> {
        Args::try_parse_from(
            std::iter::once("heiko").chain(args.iter().copied()),
        )
        .map(Args::normalize)
    }

    #[test]
    fn shell_observation_lifetime_desktop_live_state_retains_no_action_history()
    {
        use heiko_ui_state::{catalog::OwnerCatalog, view::RunView};
        let catalog = Catalog {
            owners: Some(OwnerCatalog::new([(OwnerId::Personal, "Workspace")])),
            ..Catalog::default()
        };
        let mut state = build_live_state(&Args::default(), Some(catalog), true);
        install_default_root(&mut state);
        for id in ["a", "b"] {
            let run =
                RunView::new(AgentRunId(id.into()), id, "coder", "fixture");
            state.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
        }
        state.take_workspace_events();
        let mut submissions = 0;
        for step in 0..2048 {
            let id = if step % 2 == 0 { "b" } else { "a" };
            state.apply(ShellAction::Navigate(Route::run_id(id)));
            if step % 32 == 0 {
                let prompt = if step % 64 == 0 {
                    format!("ordinary {step}")
                } else {
                    format!("/plan synthetic {step}")
                };
                state.set_composer_text(prompt.clone());
                state.apply(ShellAction::SubmitPrompt);
                assert!(
                    state.observed_events().is_empty(),
                    "idle after submit"
                );
                submissions += 1;
                let mut sent = Vec::new();
                forward_desktop_events(&mut state, |event| sent.push(event));
                assert_eq!(sent.iter().filter(|event| matches!(event,
                    WorkspaceEvent::Command(HostCommand::Say { run, text, .. }) if run.0.as_ref() == id && text == &prompt
                )).count(), 1);
            }
            state.take_workspace_events();
            state.take_desktop_actions();

            assert!(state.observed_events().is_empty(), "step {step}");
        }
        assert_eq!(submissions, 64);
        assert!(state.take_events().is_empty());
    }

    #[test]
    fn single_workspace_delivery_slash_submission_target_desktop_keeps_the_clicked_run()
     {
        use heiko_ui_state::{
            catalog::OwnerCatalog,
            models::Effort,
            view::{Item, RunView},
        };
        let mut catalog = Catalog {
            owners: Some(OwnerCatalog::new([(OwnerId::Personal, "Personal")])),
            ..Catalog::default()
        };
        catalog.models.settings.composer =
            ModelChoice::new("before", Effort::default());
        let mut state = build_live_state(&Args::default(), Some(catalog), true);
        install_default_root(&mut state);
        for id in ["a", "b"] {
            let mut run =
                RunView::new(AgentRunId(id.into()), id, "coder", "before");
            run.owner = OwnerId::Personal;
            run.items.push(Item::Text("Waiting for an answer.".into()));
            state.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
        }
        state.select_owner(OwnerId::Personal);
        assert_eq!(state.active_owner(), OwnerId::Personal);
        for (route, prompt, via_key) in [
            (Route::Run(AgentRunId("a".into())), "/plan  switch", true),
            (Route::Run(AgentRunId("a".into())), "ordinary", false),
        ] {
            state.navigate_workspace(route);
            state.apply(ShellAction::ActivateModel("before".into()));
            assert_eq!(
                state.with_workspace(|ws| ws
                    .composer_target()
                    .and_then(|t| t.run())
                    .map(|r| r.id.clone())),
                Some(AgentRunId("a".into()))
            );
            let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
            runner.click("composer-input").unwrap();
            runner.set_composer(prompt);
            let image = heiko_ui_rune::ComposerImage::from_bytes(
                "fixture.png",
                "image/png",
                &heiko_demo::upload_bytes(),
                None,
            );
            if via_key {
                runner
                    .state_mut()
                    .apply(ShellAction::AttachComposerImage(image.clone()));
            }
            runner.state_mut().take_workspace_events();
            if via_key {
                runner.send_key(rune::KeyEvent {
                    key: rune::Key::Enter,
                    mods: rune::Mods::default(),
                });
            } else if runner.click("composer-submit").is_err() {
                let send_key = runner
                    .elements()
                    .into_iter()
                    .find(|el| {
                        !el.exiting
                            && el.role == "button"
                            && el.label.as_deref() == Some("Send")
                    })
                    .and_then(|el| el.key)
                    .expect("visible Send button");
                runner.click(&send_key).unwrap();
            }
            let state_ref = runner.state_mut();
            state_ref.navigate_workspace(Route::Run(AgentRunId("b".into())));
            state_ref.apply(ShellAction::ActivateModel("after".into()));
            let (sender, receiver) = std::sync::mpsc::channel();
            forward_desktop_events(state_ref, |event| {
                sender.send(event).unwrap()
            });
            let observed: Vec<_> = receiver
                .try_iter()
                .filter(|event| {
                    matches!(
                        event,
                        WorkspaceEvent::Command(HostCommand::Say { .. })
                            | WorkspaceEvent::Command(
                                HostCommand::NewRun { .. }
                            )
                    )
                })
                .collect();
            assert!(
                matches!(observed.as_slice(),
                [WorkspaceEvent::Command(HostCommand::Say { run, text, model,  images, .. })]
                    if run.0.as_ref() == "a" && text == prompt && model.model == "before"
                        && images.len() == usize::from(via_key)
                        && images.iter().all(|sent| sent.data == image.data && sent.mime_type == image.mime_type)),
                "{observed:?}"
            );
            forward_desktop_events(state_ref, |event| {
                sender.send(event).unwrap()
            });
            assert!(receiver.try_recv().is_err());
            state = state_ref.clone();
        }
    }

    #[test]
    fn single_workspace_delivery_desktop_keeps_launch_cancel_and_owner_selection()
     {
        let mut runner = RuneScreenRunner::sample((1440.0, 900.0));
        install_default_root(runner.state_mut());
        runner.invalidate();
        runner.settle();
        runner.open(Route::NewRun);
        runner.set_composer("start from heiko");
        runner.click("composer-submit").unwrap();
        let state = runner.state_mut();
        state.select_owner(
            "agent-0199b283-f06a-722b-8c75-476700ee1001"
                .parse()
                .unwrap(),
        );
        assert_eq!(
            state.active_owner().to_string(),
            "agent-0199b283-f06a-722b-8c75-476700ee1001"
        );
        state.apply(ShellAction::Navigate(Route::run_id("run-1")));
        state.apply(ShellAction::StopActiveRun);
        state.apply(ShellAction::StopActiveRun);
        state.apply(ShellAction::GoBack);

        let mut sent = Vec::new();
        assert!(forward_desktop_events(state, |event| sent.push(event)));
        let effects = sent
            .iter()
            .filter(|event| {
                !matches!(
                    event,
                    WorkspaceEvent::Command(
                        HostCommand::Ui { .. } | HostCommand::Change { .. }
                    )
                )
            })
            .collect::<Vec<_>>();
        assert!(
            matches!(
                effects.as_slice(),
                [
                    WorkspaceEvent::Command(HostCommand::NewRun { checkout: None, model, prompt, .. }),
                    WorkspaceEvent::Command(HostCommand::Cancel { run }),
                ] if model.model == "claude-sonnet-4"

                    && prompt == "start from heiko"
                    && run.0.as_ref() == "run-1"
            ),
            "{sent:?}"
        );
        assert!(!forward_desktop_events(state, |_| panic!(
            "second poll emitted a command"
        )));
        assert_eq!(state.with_workspace(|ws| ws.synced.runs.len()), 3);
    }

    #[test]
    fn signed_in_people_can_start_without_a_repository() {
        let args = Args::default();
        for (args, catalog, signed_in, expected) in [
            (&args, Some(Catalog::default()), true, Route::board()),
            (
                &args,
                Some(Catalog::default()),
                false,
                Route::Setup(SetupStep::Welcome),
            ),
            (&args, None, false, Route::Setup(SetupStep::Welcome)),
            (
                &Args {
                    open: Some("models".into()),
                    ..Args::default()
                },
                Some(Catalog::default()),
                true,
                Route::Models,
            ),
        ] {
            let state = build_live_state(args, catalog, signed_in);
            state.with_workspace(|ws| assert_eq!(ws.route(), &expected));
        }
    }

    #[test]
    fn parses_demo_steps_open_phone_frame_snap_and_help_flags() {
        use clap::error::ErrorKind;

        assert_eq!(
            parse_cli(&["--help"]).unwrap_err().kind(),
            ErrorKind::DisplayHelp
        );
        assert_eq!(
            parse_cli(&["-h"]).unwrap_err().kind(),
            ErrorKind::DisplayHelp
        );
        assert_eq!(
            parse_cli(&["--version"]).unwrap_err().kind(),
            ErrorKind::DisplayVersion
        );
        assert_eq!(
            parse_cli(&["-V"]).unwrap_err().kind(),
            ErrorKind::DisplayVersion
        );
        assert_eq!(
            parse_cli(&["serve", "--help"]).unwrap_err().kind(),
            ErrorKind::DisplayHelp
        );
        assert_eq!(
            parse_cli(&[
                "--demo",
                "--open",
                "compare",
                "--finished",
                "--steps",
                "9",
                "--phone",
                "--frame",
                "1440x900",
                "--snap",
                "/tmp/out.png",
                "--script",
                "/tmp/clicks.json",
                "--at",
                "1.5",
            ])
            .unwrap(),
            Args {
                demo: true,
                open: Some("compare".to_owned()),
                finished: true,
                steps: Some(9),
                phone: true,
                frame: Some((1440.0, 900.0)),
                snap: Some(PathBuf::from("/tmp/out.png")),
                script: Some(PathBuf::from("/tmp/clicks.json")),
                at: Some(1.5),
                ..Args::default()
            }
        );
        assert_eq!(
            parse_cli(&["--demo-script", "/tmp/demo.luau"]).unwrap(),
            Args {
                demo: true,
                demo_script: Some(PathBuf::from("/tmp/demo.luau")),
                ..Args::default()
            }
        );
        assert_eq!(
            parse_cli(&[
                "serve",
                "--listen",
                "127.0.0.1:8443",
                "--model",
                "gpt-5",
                "--pair",
                "--devices",
            ])
            .unwrap(),
            Args {
                command: Some(Command::Serve(ServeArgs {
                    listen: Some("127.0.0.1:8443".parse().unwrap()),
                    model: Some("gpt-5".to_owned()),
                    pair: true,
                    devices: true,
                })),
                ..Args::default()
            }
        );
        for bad in [
            &["--steps", "abc"][..],
            &["--steps"],
            &["--frame", "0x900"],
            &["--frame", "bad"],
            &["--unknown-flag"],
            &["test"],
            &["serve", "--unknown-flag"],
            &["serve", "--listen", "127.0.0.1:notaport"],
        ] {
            let err = parse_cli(bad).unwrap_err();
            assert_eq!(err.exit_code(), 2, "{bad:?}: {err}");
        }
    }

    #[test]
    fn renders_desktop_startup_state_headlessly_with_zero_overflow() {
        let args = Args {
            demo: true,
            ..Args::default()
        };
        let (state, _driver) = build_demo_state(&args).expect("demo state");
        assert_eq!(state.layout(), ShellLayout::Desktop);

        // Verify direct `rune::Runtime` rendering with embedded Heiko fonts.
        let mut rt = Runtime::new(
            state.clone(),
            view,
            DESKTOP_SIZE,
            Env::new(true, 1.0),
        );
        register_fonts(&mut rt);
        rt.on_key = Some(handle_key);
        rt.frame(0.0);
        rt.settle_all();
        assert!(!rt.elements().is_empty());

        // Verify zero overflow via `RuneScreenRunner`.
        let runner = RuneScreenRunner::new(state, DESKTOP_SIZE);
        assert_eq!(runner.viewport(), DESKTOP_SIZE);
        assert!(!runner.probed_boxes().is_empty());
        let overflow = runner.overflow_boxes();
        assert!(
            overflow.is_empty(),
            "desktop startup overflow: {overflow:?}"
        );
    }

    #[test]
    fn renders_phone_startup_state_headlessly_with_zero_overflow() {
        let args = Args {
            demo: true,
            phone: true,
            ..Args::default()
        };
        let (state, _driver) = build_demo_state(&args).expect("demo state");
        assert_eq!(state.layout(), ShellLayout::Phone);

        let mut rt =
            Runtime::new(state.clone(), view, PHONE_SIZE, Env::new(true, 1.0));
        register_fonts(&mut rt);
        rt.on_key = Some(handle_key);
        rt.frame(0.0);
        rt.settle_all();
        assert!(!rt.elements().is_empty());

        let runner = RuneScreenRunner::new(state, PHONE_SIZE);
        assert_eq!(runner.viewport(), PHONE_SIZE);
        assert!(!runner.probed_boxes().is_empty());
        let overflow = runner.overflow_boxes();
        assert!(overflow.is_empty(), "phone startup overflow: {overflow:?}");
    }

    #[test]
    fn wires_demo_open_steps_finished_and_centered_phone_preview() {
        for (screen, finished, steps, expected_route) in [
            ("issues-board", false, None, Route::board().slug()),
            ("pr", true, None, Route::run_id("retry-after").slug()),
            ("log", false, Some(0), Route::run_id("retry-after").slug()),
            (
                "memory",
                false,
                None,
                Route::plugin_page("heiko-luau-plugins", "luau-plugins").slug(),
            ),
        ] {
            let args = Args {
                demo: true,
                open: Some(screen.to_owned()),
                finished,
                steps,
                ..Args::default()
            };
            let (state, _driver) = build_demo_state(&args)
                .unwrap_or_else(|e| panic!("open {screen}: {e:#}"));
            assert_eq!(state.route().slug(), expected_route, "screen {screen}");
            if screen == "memory" {
                assert!(
                    !state.fetched_trees.lock().unwrap().is_empty(),
                    "warm_fetched_trees resolves Node::Fetched on startup"
                );
            }
            let runner = RuneScreenRunner::new(state, DESKTOP_SIZE);
            let overflow = runner.overflow_boxes();
            assert!(
                overflow.is_empty(),
                "demo --open {screen} overflow: {overflow:?}"
            );
        }

        // Centered 390x844 phone preview inside 1440x900 desktop frame
        // (`scripts/readme-screenshots.sh` crops `390x844+525+28`).
        let preview_args = Args {
            demo: true,
            open: Some("issues-board".to_owned()),
            phone: true,
            frame: Some(DESKTOP_SIZE),
            ..Args::default()
        };
        let (preview_state, _driver) =
            build_demo_state(&preview_args).expect("phone preview demo state");
        assert!(preview_state.phone_preview());
        assert_eq!(preview_state.layout(), ShellLayout::Phone);
        assert_eq!(preview_state.screen_origin(), (525.0, 28.0));

        let runner = RuneScreenRunner::new(preview_state, DESKTOP_SIZE);
        let frame_box = runner
            .probed_boxes()
            .into_iter()
            .find(|b| b.id == "phone-preview-frame")
            .expect("phone-preview-frame rendered");
        assert_eq!(
            (
                frame_box.rect.x,
                frame_box.rect.y,
                frame_box.rect.width,
                frame_box.rect.height,
            ),
            (525.0, 28.0, 390.0, 844.0)
        );
        let phone_boxes: Vec<_> = runner
            .probed_boxes()
            .into_iter()
            .filter(|b| b.id != "shell-root")
            .map(|mut b| {
                b.rect.x -= 525.0;
                b
            })
            .collect();
        let refs: Vec<(&str, ProbeRect)> =
            phone_boxes.iter().map(|b| (b.kind, b.rect)).collect();
        let phone_overflow: Vec<_> = phone_boxes
            .iter()
            .filter(|b| {
                runs_out_rect(b.kind, b.rect, refs.iter().copied(), 390.0)
            })
            .collect();
        assert!(
            phone_overflow.is_empty(),
            "phone preview overflow inside 390px frame: {phone_overflow:?}"
        );

        let unknown = Args {
            demo: true,
            open: Some("no-such-screen".to_owned()),
            ..Args::default()
        };
        assert!(build_demo_state(&unknown).is_err());
    }

    #[test]
    fn agent_commands_bind_the_picked_recipient_and_resolve_typed_names_on_submit()
     {
        use heiko_agents::{Act, AgentAction, AgentId, NAME};
        use heiko_ui_state::catalog::OwnerCatalog;
        use serde_json::json;

        heiko::install();
        let milo = AgentId::allocate();
        let bea = AgentId::allocate();
        let catalog = |agents: &[(AgentId, &str)]| {
            let mut catalog = Catalog {
                owners: Some(OwnerCatalog::new(
                    std::iter::once((OwnerId::Personal, "Personal")).chain(
                        agents.iter().map(|(id, name)| (id.scope(), *name)),
                    ),
                )),
                ..Catalog::default()
            };
            let rows: Vec<_> = agents.iter().map(|(id, name)| json!({
                "id":id, "name":name, "purpose":"Follow up",
                "status":{"state":"waiting"},
                "triggers":[{"name":"reminder","kind":{
                    "kind":"command","command":"followup","hint":"<customer>"
                }}],
                "used_today":0, "grant":{"since":0,"tokens":0}, "queued":0
            })).collect();
            catalog
                .plugin_data
                .insert(NAME.into(), json!({"agents": rows}).into());
            catalog
        };
        let first = catalog(&[(milo, "milo"), (bea, "bea")]);
        let mut state = build_live_state(&Args::default(), Some(first), true);
        install_default_root(&mut state);
        state.select_owner(milo.scope());
        state.navigate_workspace(Route::NewRun);
        let mut runner = RuneScreenRunner::new(state, DESKTOP_SIZE);
        let submit = |runner: &mut RuneScreenRunner, text: &str| {
            runner.set_composer(text);
            let state = runner.state_mut();
            state.take_workspace_events();
            state.apply(ShellAction::SubmitPrompt);
            state.take_workspace_events().into_iter().filter_map(|event| match event {
                WorkspaceEvent::Command(HostCommand::PluginAct {plugin, action, ..}) if plugin == NAME =>
                    Some(serde_json::from_value::<Act>(action).unwrap()),
                WorkspaceEvent::Command(HostCommand::Say {..} | HostCommand::NewRun {..}) =>
                    panic!("an agent command must never fall through to the active conversation"),
                _ => None,
            }).collect::<Vec<_>>()
        };
        let expected = |agent| {
            AgentAction::Command {
                command: "followup".into(),
                args: "Acme".into(),
                from: None,
            }
            .for_agent(agent)
        };

        assert!(submit(&mut runner, "/followup Acme").is_empty());
        assert_eq!(submit(&mut runner, "/followup:bea Acme"), [expected(bea)]);
        runner.set_composer("/followup");
        runner.click("slash-followup:milo").unwrap();
        assert_eq!(runner.state().composer_text(), "/followup:milo ");
        assert_eq!(
            submit(&mut runner, "/followup:milo Acme"),
            [expected(milo)]
        );

        runner.set_composer("/followup");
        runner.click("slash-followup:bea").unwrap();
        runner.set_composer("/followup:bea Ac");
        let reused = AgentId::allocate();
        runner.state_mut().apply_host_update(
            &HostUpdate::catalog(catalog(&[
                (milo, "milo"),
                (bea, "lucy"),
                (reused, "bea"),
            ])),
            2,
        );
        assert!(submit(&mut runner, "/followup:bea Acme").is_empty());
        assert_eq!(runner.state().composer_text(), "/followup:bea Acme");
        // Explicitly clearing the choice starts a new typed lookup.
        runner.set_composer("");
        assert_eq!(
            submit(&mut runner, "/followup:bea Acme"),
            [expected(reused)]
        );
        runner.state_mut().select_owner(OwnerId::Personal);
        runner.state_mut().navigate_workspace(Route::NewRun);
        assert_eq!(submit(&mut runner, "/followup:lucy Acme"), [expected(bea)]);
        runner.state_mut().apply_host_update(
            &HostUpdate::catalog(catalog(&[(milo, "milo")])),
            3,
        );
        assert!(submit(&mut runner, "/followup:lucy Acme").is_empty());
        runner.set_composer("/followup");
        assert!(
            runner.elements().iter().all(|el| el.exiting
                || el.key.as_deref() != Some("slash-followup:lucy"))
        );
    }

    #[test]
    fn only_local_agent_settings_can_open_the_workspace_folder() {
        use heiko_ui_plugin::client_surface::canonical_digest;
        use heiko_ui_state::plugins::registry;
        use serde_json::json;

        heiko::install();
        let agent = heiko_agents::AgentId::allocate();
        let mut catalog = Catalog::default();
        let overview: heiko_agents::Overview = serde_json::from_value(json!({
            "agents": [{
                "id":agent, "name":"milo", "purpose":"Plan the week",
                "status":{"state":"waiting"}, "triggers":[],
                "used_today":0, "grant":{"since":0,"tokens":0}, "queued":0
            }]
        }))
        .unwrap();
        catalog.plugin_data.insert(
            heiko_agents::NAME.into(),
            heiko_ui_plugin::PluginValue::typed(overview),
        );
        let mut state = build_live_state(&Args::default(), Some(catalog), true);
        install_default_root(&mut state);
        let link = heiko_ui_plugin::agents::settings_link(agent);
        state.navigate_workspace(Route::Plugin {
            plugin: heiko_agents::NAME.into(),
            page: link.page,
            params: link.params,
        });
        let (tx, rx) = std_mpsc::channel();
        state.set_agent_folder_resolver(Arc::new(move |id| {
            tx.send(id).unwrap();
            Some(PathBuf::from("/workspaces/milo"))
        }));
        let mut runner = RuneScreenRunner::new(state, DESKTOP_SIZE);
        let button = |runner: &RuneScreenRunner| {
            runner
                .elements()
                .into_iter()
                .find(|el| {
                    !el.exiting
                        && el.role == "button"
                        && el.label.as_deref() == Some("Open workspace folder")
                })
                .and_then(|el| el.key)
        };
        assert!(rx.try_recv().is_err(), "rendering must not access disk");
        let key = button(&runner).unwrap();
        runner.click(&key).unwrap();
        assert_eq!(rx.try_recv().unwrap(), agent);
        assert_eq!(
            runner.state_mut().take_desktop_actions(),
            [DesktopAction::OpenPath(PathBuf::from("/workspaces/milo"))]
        );
        let replay = |state: &mut RuneShellState, id| {
            registry().dispatch_client_surface(
                "agent_open_folder",
                &json!({"token":canonical_digest(id)}),
                state,
            );
            assert!(state.take_desktop_actions().is_empty());
            assert!(rx.try_recv().is_err());
        };
        replay(runner.state_mut(), heiko_agents::AgentId::allocate());
        runner.resize(PHONE_SIZE.0, PHONE_SIZE.1);
        assert!(button(&runner).is_none());
        replay(runner.state_mut(), agent);
        runner.state_mut().use_remote_shell();
        runner.resize(DESKTOP_SIZE.0, DESKTOP_SIZE.1);
        assert!(button(&runner).is_none());
        replay(runner.state_mut(), agent);
    }

    #[test]
    fn desktop_notices_follow_live_updates_even_without_a_chat() {
        use heiko_agent::event::{RunEvent, StopReason};
        use heiko_ui_plugin::{
            PluginValue,
            notify::{self, NOTIFY, Notify},
            slots::Fills,
        };

        struct Recorder(std_mpsc::Sender<notify::Notice>);
        impl Notify for Recorder {
            fn show(
                &self,
                notice: notify::Notice,
                opened: Box<dyn FnOnce() + Send>,
            ) {
                self.0.send(notice).unwrap();
                opened();
            }
        }

        heiko::install();
        let (shown, notices) = std_mpsc::channel();
        let (clicked, routes) = std_mpsc::channel();
        let mut slots = Fills::default();
        slots.filling("recorder", &[NOTIFY.name().to_owned()]);
        slots.fill(&NOTIFY, Arc::new(Recorder(shown)) as Arc<dyn Notify>);
        let mut notifier =
            Notifier::new(Arc::new(Mutex::new(slots)), move |route| {
                clicked.send(route).unwrap()
            });
        let mut state = RuneShellState::new_workspace(DESKTOP_SIZE.0);
        let mirror = MirrorPublisher::default();
        let owner = heiko_agents::AgentId::allocate();
        let reminder = heiko_agents::NoticeId::allocate();
        let catalog = |waiting: bool| {
            let mut catalog = Catalog::default();
            let inbox = if waiting {
                vec![
                    serde_json::json!({"id":reminder,"at":900,"text":"Stretch","kind":"note"}),
                ]
            } else {
                vec![]
            };
            let overview: heiko_agents::Overview =
                serde_json::from_value(serde_json::json!({"agents":[{
                    "name":"triage","id":owner,"status":{"state":"waiting"},
                    "purpose":"Review failures","triggers":[],
                    "used_today":0,"daily_cap":1000,"grant":{"since":0,"tokens":0},"queued":0,"notices":inbox
                }]}))
                .unwrap();
            catalog.plugin_data.insert(
                heiko_agents::NAME.into(),
                PluginValue::typed(overview),
            );
            HostOut::Update(HostUpdate::catalog(catalog))
        };
        let mut apply = |out, focused| {
            notifier.set_focused(focused);
            assert!(apply_host_out(&mut state, &mirror, &mut notifier, out));
        };
        apply(catalog(false), true);
        apply(catalog(true), false);
        apply(catalog(true), false);
        assert_eq!(notices.try_recv().unwrap().body, "Stretch");
        assert_eq!(
            routes.try_recv().unwrap(),
            Route::Plugin {
                plugin: heiko_agents::NAME.into(),
                page: "agents".into(),
                params: [("agent".to_owned(), owner.to_string())].into(),
            }
        );
        let run = AgentRunId("fix".into());
        let view = heiko_ui_state::view::RunView::new(
            run.clone(),
            "Fix",
            "coder",
            "test",
        );
        apply(HostOut::Update(HostUpdate::Run(Box::new(view))), false);
        apply(
            HostOut::Streamed(RunEvent::RunEnd {
                run: run.clone(),
                stop: StopReason::Error("private".into()),
                cost: 0.0,
            }),
            false,
        );
        assert_eq!(notices.try_recv().unwrap().title, "Fix failed");
        assert_eq!(routes.try_recv().unwrap(), Route::Run(run));
        assert!(notices.try_recv().is_err());
        assert!(routes.try_recv().is_err());
    }

    #[test]
    fn applies_host_catalog_and_streamed_events_to_shell_state() {
        let mut notifier =
            Notifier::new(Default::default(), |_| panic!("unexpected notice"));
        let mut state = RuneShellState::new_workspace(DESKTOP_SIZE.0);
        let mut catalog = Catalog::default();
        catalog.owners = Some(heiko_ui_state::catalog::OwnerCatalog::new([(
            OwnerId::Personal,
            "Heiko",
        )]));
        assert!(apply_host_out(
            &mut state,
            &MirrorPublisher::default(),
            &mut notifier,
            HostOut::Update(HostUpdate::Catalog(Box::new(catalog))),
        ));
        assert_eq!(
            state.with_workspace(|ws| ws.synced.catalog.owners().count()),
            1
        );
        assert_eq!(
            state.with_workspace(|ws| ws
                .synced
                .catalog
                .owners()
                .next()
                .unwrap()
                .0),
            OwnerId::Personal
        );
        assert_eq!(state.active_owner(), OwnerId::Personal);

        let view = heiko_ui_state::view::RunView::new(
            AgentRunId("run-live".into()),
            "Live run",
            "coder",
            "gpt-5.4",
        );
        assert!(apply_host_out(
            &mut state,
            &MirrorPublisher::default(),
            &mut notifier,
            HostOut::Update(HostUpdate::Run(Box::new(view))),
        ));
        assert!(apply_host_out(
            &mut state,
            &MirrorPublisher::default(),
            &mut notifier,
            HostOut::Streamed(heiko_agent::event::RunEvent::TextDelta {
                run: AgentRunId("run-live".into()),
                delta: "Hello from live host".to_owned(),
            }),
        ));
        assert_eq!(state.with_workspace(|ws| ws.synced.runs[0].items.len()), 1);
    }

    #[test]
    fn demo_open_memory_resolves_fetched_tree_under_luau_root() {
        let args = Args {
            demo: true,
            open: Some("memory".to_owned()),
            ..Args::default()
        };
        let (mut state, _driver) =
            build_demo_state(&args).expect("open memory");
        // Calling activate_default_root again as `main()` does must be a no-op
        // so the Luau root and its scoped fetched-tree mount stay intact.
        activate_default_root(&mut state, args.native_root);

        let runner = RuneScreenRunner::new(state, DESKTOP_SIZE);
        let elements = runner.elements();
        let texts: Vec<&str> = elements
            .iter()
            .filter(|el| !el.exiting)
            .filter_map(|el| el.text.as_deref())
            .collect();
        assert!(
            !texts.contains(&"Drawing…"),
            "memory page should not stay stuck on Drawing…: {texts:?}"
        );
        assert!(
            texts.contains(&"Wake view")
                && texts.iter().any(|t| t.contains("Both 429 rate-limit")),
            "expected warmed memory notes on screen: {texts:?}"
        );
    }

    #[test]
    fn live_prompt_navigates_to_new_run_and_queues_new_run() {
        use heiko_ui_state::catalog::OwnerCatalog;

        let catalog = Catalog {
            owners: Some(OwnerCatalog::new([(OwnerId::Personal, "Workspace")])),
            ..Catalog::default()
        };
        let args = Args {
            prompt: Some("Check status".to_owned()),
            ..Args::default()
        };
        let mut state = build_live_state(&args, Some(catalog), true);
        assert_eq!(state.route(), Route::NewRun);
        let events = state.take_workspace_events();
        assert!(
            events.iter().any(|event| matches!(
                event,
                WorkspaceEvent::Command(HostCommand::NewRun { prompt, .. })
                    if prompt == "Check status"
            )),
            "expected NewRun command for --prompt in live mode: {events:?}"
        );
    }
}
