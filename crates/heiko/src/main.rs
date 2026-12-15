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

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, mpsc as std_mpsc},
    time::{SystemTime, UNIX_EPOCH},
};

mod agent_form;
#[cfg(test)]
mod desktop_submissions_tests;
mod scripted_demo;

use heiko_agent::tool::RunId as AgentRunId;
use heiko_ui::{
    accounts::Credentials,
    host::{
        Admission,
        Host,
        HostChannels,
        HostConfig,
        HostEventsTx,
        HostOut,
        MirrorPublisher,
    },
    mirror::Mirrored,
};
use heiko_ui_client::operation::{
    Outcome as ClientOutcome,
    Status as ClientStatus,
};
use heiko_ui_kit_rune::assets::{register_fonts, with_heiko_fonts};
#[cfg(test)]
use heiko_ui_plugin::ProjectId;
use heiko_ui_plugin::client_services::Error as ClientServiceError;
use heiko_ui_rune::{
    ComposerImage,
    DesktopAction,
    RuneShellState,
    ShellAction,
    ShellLayout,
    ShellRoute,
    handle_key,
    shell::client_page::{
        CommandAuthority,
        CommandKey,
        CommandReport,
        DesktopRead,
        InstalledReadReply,
    },
    view,
};
use heiko_ui_state::{
    catalog::Catalog,
    route::Route,
    setup::SetupStep,
    update::HostUpdate,
    workspace::WorkspaceEvent,
};
use rune::{App, AppSpec, Env, Runtime, TextEdit, Tx, Waker};
use tokio::sync::watch;
use tokio_util::sync::{CancellationToken, DropGuard};

const DESKTOP_SIZE: (f32, f32) = (1440.0, 900.0);
const PHONE_SIZE: (f32, f32) = (390.0, 844.0);
const MIN_WINDOW_SIZE: (f32, f32) = (360.0, 560.0);

const USAGE: &str = "\
usage: heiko [options]
       heiko serve [options]

subcommands:
  serve                 run heiko headlessly as a remote server (no display required)

options:
  -h, --help            show this help message and exit
  -V, --version         print version and exit
  --demo                open the demo workspace without starting a live host
  --native-root         start on the trusted native window layout
  --demo-script <path>  run a custom Luau demo script (implies --demo)
  --finished            open the demo session already finished
  --steps <n>           stop the demo script after n updates
  --open <screen>       open a named demo screen or page:<plugin>/<page>
  --phone               open at phone dimensions (390x844), or centered phone preview with --frame
  --frame <w>x<h>       lay out at exact logical pixel dimensions
  --snap <path>         render a headless PNG snapshot via Rune tooling and exit
  --scene <name>        select a named Rune scene (inbox, new_run, run, search, slash)
  --model <id>          default model id for live host mode
  --prompt <text>       queue an initial prompt on launch
  --reduce-motion       disable looping motion and use plain fades";

const SERVE_USAGE: &str = "\
usage: heiko serve [options]

Run heiko headlessly as a remote server for phones and remote clients.

options:
  -h, --help            show this help message and exit
  --listen <ip[:port]>  bind address (default port: 7443)
  --model <id>          default model id
  --pair                open and display a pairing QR code on startup
  --devices             list paired devices and exit";

#[derive(Debug, Default, PartialEq)]
struct ServeArgs {
    listen: Option<(String, u16)>,
    model: Option<String>,
    pair: bool,
    devices: bool,
}

#[derive(Debug, PartialEq)]
enum CliOutcome {
    Run(Args),
    Serve(ServeArgs),
    ServeHelp,
    Help,
    Version,
}

#[derive(Debug, Default, PartialEq)]
struct Args {
    demo: bool,
    native_root: bool,
    demo_script: Option<PathBuf>,
    finished: bool,
    steps: Option<usize>,
    open: Option<String>,
    phone: bool,
    frame: Option<(f32, f32)>,
    snap: Option<PathBuf>,
    scene: Option<String>,
    model: Option<String>,
    prompt: Option<String>,
    reduce_motion: bool,
}

impl Args {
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

fn parse_serve_args(raw: &[String]) -> Result<CliOutcome, String> {
    let mut parsed = ServeArgs::default();
    let mut i = 0;
    while i < raw.len() {
        let arg = raw[i].as_str();
        let next = |flag: &str, idx: &mut usize| -> Result<String, String> {
            *idx += 1;
            raw.get(*idx)
                .cloned()
                .ok_or_else(|| format!("{flag} requires a value"))
        };
        match arg {
            "-h" | "--help" => return Ok(CliOutcome::ServeHelp),
            "--pair" => parsed.pair = true,
            "--devices" => parsed.devices = true,
            "--model" => parsed.model = Some(next("--model", &mut i)?),
            "--listen" => {
                let val = next("--listen", &mut i)?;
                parsed.listen = Some(heiko_ui::serve::parse_listen(&val)?);
            }
            other => {
                return Err(format!(
                    "unknown argument '{other}' (run `heiko serve --help` for usage)"
                ));
            }
        }
        i += 1;
    }
    Ok(CliOutcome::Serve(parsed))
}

fn parse_args(raw: &[String]) -> Result<CliOutcome, String> {
    if raw.first().map(String::as_str) == Some("serve") {
        return parse_serve_args(&raw[1..]);
    }
    let mut parsed = Args::default();
    let mut i = 0;
    while i < raw.len() {
        let arg = raw[i].as_str();
        let next = |flag: &str, idx: &mut usize| -> Result<String, String> {
            *idx += 1;
            raw.get(*idx)
                .cloned()
                .ok_or_else(|| format!("{flag} requires a value"))
        };
        match arg {
            "-h" | "--help" => return Ok(CliOutcome::Help),
            "-V" | "--version" => return Ok(CliOutcome::Version),
            "--demo" => parsed.demo = true,
            "--luau-root" => {}
            "--native-root" => parsed.native_root = true,
            "--demo-script" => {
                let val = next("--demo-script", &mut i)?;
                parsed.demo = true;
                parsed.demo_script = Some(PathBuf::from(val));
            }
            "--finished" => parsed.finished = true,
            "--steps" => {
                let val = next("--steps", &mut i)?;
                let n = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --steps '{val}'"))?;
                parsed.steps = Some(n);
            }
            "--open" => {
                parsed.open = Some(next("--open", &mut i)?);
            }
            "--phone" => parsed.phone = true,
            "--reduce-motion" => parsed.reduce_motion = true,
            "--frame" => {
                let val = next("--frame", &mut i)?;
                parsed.frame = Some(parse_frame(&val)?);
            }
            "--snap" => {
                let val = next("--snap", &mut i)?;
                parsed.snap = Some(PathBuf::from(val));
            }
            "--scene" => {
                parsed.scene = Some(next("--scene", &mut i)?);
            }
            "--model" => {
                parsed.model = Some(next("--model", &mut i)?);
            }
            "--prompt" => {
                parsed.prompt = Some(next("--prompt", &mut i)?);
            }
            other => {
                return Err(format!(
                    "unknown argument '{other}' (run `heiko --help` for usage)"
                ));
            }
        }
        i += 1;
    }
    Ok(CliOutcome::Run(parsed))
}

struct InstalledReadChanges {
    receiver: watch::Receiver<()>,
    _stop_listener: DropGuard,
}

/// Live host connection owned by the desktop Rune process.
enum ReleaseUpdate {
    Builds(u64, Vec<heiko_ui_plugin::client_services::ReleaseBuild>),
    Preview(Option<heiko_ui_plugin::client_services::PreviewedRelease>),
    Published(
        heiko_ui_rune::shell::PublishId,
        Result<
            heiko_ui_client::release::Notice,
            heiko_ui_plugin::client_services::Error,
        >,
    ),
}

fn send_release_update(
    sender: &std_mpsc::Sender<ReleaseUpdate>,
    waker: &Mutex<Option<Waker>>,
    update: ReleaseUpdate,
) {
    if sender.send(update).is_ok()
        && let Ok(slot) = waker.lock()
        && let Some(wake) = slot.as_ref()
    {
        wake();
    }
}

struct LiveBridge {
    host: Arc<Host>,
    events_tx: HostEventsTx,
    /// The phone mirror, until the first poll attaches it to the window's
    /// workspace; then what the window publishes to phones (#85).
    mirrored: Option<Mirrored>,
    publisher: MirrorPublisher,
    updates_rx: std_mpsc::Receiver<HostOut>,
    waker_slot: Arc<Mutex<Option<Waker>>>,
    closed: CancellationToken,
    agent_forms: agent_form::Driver,
    installed_read: Option<DesktopRead>,
    installed_read_changes: Option<InstalledReadChanges>,
    installed_read_generation: u64,
    installed_reads_tx: std_mpsc::Sender<InstalledReadReply>,
    installed_reads_rx: std_mpsc::Receiver<InstalledReadReply>,
    client_reports_tx: std_mpsc::Sender<(CommandKey, CommandReport)>,
    client_reports_rx: std_mpsc::Receiver<(CommandKey, CommandReport)>,
    release_build_generation: u64,
    releases_tx: std_mpsc::Sender<ReleaseUpdate>,
    releases_rx: std_mpsc::Receiver<ReleaseUpdate>,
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
        let (std_tx, std_rx) = std_mpsc::channel::<HostOut>();
        let waker_slot: Arc<Mutex<Option<Waker>>> = Arc::new(Mutex::new(None));
        let wake_ref = Arc::clone(&waker_slot);
        let stop = closed.clone();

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
                        if std_tx.send(out).is_err() {
                            break;
                        }
                        if let Ok(slot) = wake_ref.lock()
                            && let Some(waker) = slot.as_ref()
                        {
                            waker();
                        }
                    }
                }
            }
        });

        let (installed_reads_tx, installed_reads_rx) = std_mpsc::channel();
        let (client_reports_tx, client_reports_rx) = std_mpsc::channel();
        let (releases_tx, releases_rx) = std_mpsc::channel();
        let preview_tx = releases_tx.clone();
        let preview_wake = Arc::clone(&waker_slot);
        let preview_stop = closed.clone();
        host.spawn(async move |_| {
            use heiko_ui_plugin::client_services::PreviewedRelease;
            let data = heiko_luau_plugins_host::packages::data_dir();
            let mut last = None;
            let mut clock = tokio::time::interval(std::time::Duration::from_secs(1));
            loop {
                tokio::select! {
                    () = preview_stop.cancelled() => break,
                    _ = clock.tick() => {
                        let path = data.clone();
                        let preview = tokio::task::spawn_blocking(move || PreviewedRelease::load(&path))
                            .await.ok().and_then(Result::ok).flatten();
                        if preview != last {
                            last = preview.clone();
                            send_release_update(&preview_tx, &preview_wake, ReleaseUpdate::Preview(preview));
                        }
                    }
                }
            }
        });
        Self {
            host,
            events_tx,
            mirrored,
            publisher: MirrorPublisher::default(),
            updates_rx: std_rx,
            waker_slot,
            closed,
            agent_forms: Default::default(),
            installed_read: None,
            installed_read_changes: None,
            installed_read_generation: 0,
            installed_reads_tx,
            installed_reads_rx,
            client_reports_tx,
            client_reports_rx,
            release_build_generation: 0,
            releases_tx,
            releases_rx,
            _instance_lock: instance_lock,
        }
    }

    fn attach_waker(&self, waker: Waker) {
        if let Ok(mut slot) = self.waker_slot.lock() {
            *slot = Some(waker);
        }
    }

    fn poll(&mut self, state: &mut RuneShellState) -> bool {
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
        let mut catalog_changed = false;
        while let Ok(out) = self.updates_rx.try_recv() {
            catalog_changed |=
                matches!(&out, HostOut::Update(HostUpdate::Catalog(_)));
            changed |= apply_host_out(state, &self.publisher, out);
        }
        if catalog_changed {
            self.release_build_generation =
                self.release_build_generation.wrapping_add(1);
            let generation = self.release_build_generation;
            let sender = self.releases_tx.clone();
            let wake = Arc::clone(&self.waker_slot);
            self.host.spawn(move |host| async move {
                let builds = tokio::task::spawn_blocking(move || {
                    host.approved_client_release_builds()
                })
                .await
                .unwrap_or_default();
                send_release_update(
                    &sender,
                    &wake,
                    ReleaseUpdate::Builds(generation, builds),
                );
            });
            changed |= state.update_installed_presentations(
                self.host.installed_client_presentations(),
            );
        }
        let issue_connection = if state.uses_bundled_issue_form() {
            self.events_tx.bundled_issue_edit()
        } else if let heiko_ui_rune::shell::root::Choice::Installed(id) =
            state.selected_root()
            && let Some(digest) = state.root_archive_digest()
        {
            self.events_tx.installed_issue_edit(&id.package, digest)
        } else {
            None
        }
        .map(|(origin, pin)| {
            heiko_ui_rune::shell::IssueFormConnection { origin, pin }
        });
        changed |= state.connect_issue_form(issue_connection);
        changed |= self.poll_installed_reads(state, catalog_changed);
        changed |= self.poll_client_releases(state);
        changed |= self.poll_client_submissions(state);
        changed |= self.agent_forms.poll(
            state,
            &self.host,
            &self.events_tx,
            &self.waker_slot,
        );
        changed |=
            forward_desktop_events(state, |event| self.events_tx.send(event));
        changed
    }

    fn poll_client_releases(&self, state: &mut RuneShellState) -> bool {
        let mut changed = false;
        if let Some(request) = state.take_release_publication() {
            if self.closed.is_cancelled() {
                changed |= state.resolve_release_publication(
                    request.id,
                    Err(heiko_ui_plugin::client_services::Error::Unavailable),
                );
            } else {
                let sender = self.releases_tx.clone();
                let wake = Arc::clone(&self.waker_slot);
                self.host.spawn(move |host| async move {
                    let result = host
                        .publish_installed_client_release(request.build)
                        .await;
                    send_release_update(
                        &sender,
                        &wake,
                        ReleaseUpdate::Published(request.id, result),
                    );
                });
            }
        }
        while let Ok(update) = self.releases_rx.try_recv() {
            changed |= match update {
                ReleaseUpdate::Builds(generation, builds)
                    if generation == self.release_build_generation =>
                {
                    state.update_release_builds(builds)
                }
                ReleaseUpdate::Builds(..) => false,
                ReleaseUpdate::Preview(preview) => {
                    state.update_last_release_preview(preview)
                }
                ReleaseUpdate::Published(id, result) => {
                    state.resolve_release_publication(id, result)
                }
            };
        }
        changed
    }

    fn poll_client_submissions(&self, state: &mut RuneShellState) -> bool {
        for request in state.take_client_submissions() {
            if self.closed.is_cancelled() {
                break;
            }
            let key = request.key();
            let client = match request.authority {
                CommandAuthority::Installed => {
                    self.events_tx.installed_client(request.origin)
                }
                CommandAuthority::HostPolicy => {
                    self.events_tx.client(request.origin)
                }
            };
            let submission = client.submit(request.operation);
            let reports = self.client_reports_tx.clone();
            let wake = Arc::clone(&self.waker_slot);
            let closed = self.closed.clone();
            self.host.spawn(move |_| async move {
                let send = |report| {
                    if reports.send((key.clone(), report)).is_ok()
                        && let Ok(slot) = wake.lock()
                        && let Some(waker) = slot.as_ref()
                    {
                        waker();
                    }
                };
                let admitted = tokio::select! {
                    result = submission.admitted => result.ok(),
                    () = closed.cancelled() => {
                        send(CommandReport::Unknown);
                        return;
                    }
                };
                match admitted {
                    Some(Ok(Admission::Accepted)) => send(CommandReport::Admitted),
                    Some(Ok(Admission::Refused)) => send(CommandReport::Refused),
                    _ => {}
                }
                let answer = tokio::select! {
                    answer = submission.answer => answer.ok(),
                    () = closed.cancelled() => {
                        send(CommandReport::Unknown);
                        return;
                    }
                };
                if let Some(answer) = answer
                    && answer.id == key.operation
                    && answer.origin == key.origin
                    && answer.project == key.project
                {
                    let definite = match answer.result {
                        Ok(result) => Some(result),
                        Err(ClientServiceError::Denied) => Some(ClientOutcome::Denied),
                        Err(ClientServiceError::Invalid | ClientServiceError::ChangedPayload) => Some(ClientOutcome::Invalid),
                        Err(_) => None,
                    };
                    if let Some(result) = definite {
                        send(CommandReport::Outcome(result));
                        return;
                    }
                }
                send(CommandReport::Unknown);
                let status = tokio::select! {
                    result = client.status(key.project.clone(), key.operation) => result,
                    () = closed.cancelled() => return,
                };
                if status.id == key.operation && status.origin == key.origin && status.project == key.project
                    && let Ok(ClientStatus::Terminal { version: 1, outcome }) = status.result
                {
                    send(CommandReport::Outcome(outcome));
                }
            });
        }
        let mut changed = false;
        while let Ok((key, report)) = self.client_reports_rx.try_recv() {
            changed |= state.report_issue_form_command(&key, &report)
                || state.report_client_command(&key, report);
        }
        changed
    }

    fn poll_installed_reads(
        &mut self,
        state: &mut RuneShellState,
        catalog_changed: bool,
    ) -> bool {
        if self.closed.is_cancelled() {
            self.installed_read_changes = None;
            return false;
        }
        let selection = state.active_desktop_client_read();
        let selected = self.installed_read != selection;
        let watch_changed = (selected || catalog_changed)
            && self.update_installed_read_watch(selection.as_ref());
        let stale =
            self.installed_read_changes.as_mut().is_some_and(|changes| {
                let changed = changes.receiver.has_changed().unwrap_or(false);
                if changed {
                    let _ = changes.receiver.borrow_and_update();
                }
                changed
            });
        if selected || watch_changed || stale {
            self.installed_read = selection.clone();
            self.installed_read_generation =
                self.installed_read_generation.wrapping_add(1);
            if let Some((authority, (mount, origin, call))) = selection {
                let number = self.installed_read_generation;
                let completions = self.installed_reads_tx.clone();
                let waker = self.waker_slot.clone();
                self.host.spawn(move |host| async move {
                    let result = match authority {
                        CommandAuthority::Installed => {
                            host.read_installed_client(origin, call).await
                        }
                        CommandAuthority::HostPolicy => {
                            host.read_cached_client(origin, call).await
                        }
                    };
                    if completions.send((number, mount, result)).is_ok()
                        && let Ok(slot) = waker.lock()
                        && let Some(wake) = slot.as_ref()
                    {
                        wake();
                    }
                });
            }
        }
        let mut changed = false;
        while let Ok((number, mount, state_of_read)) =
            self.installed_reads_rx.try_recv()
        {
            if number == self.installed_read_generation {
                changed |= state.apply_issue_form_read(mount, &state_of_read)
                    || state.apply_desktop_client_read(mount, &state_of_read);
            }
        }
        changed
    }

    fn update_installed_read_watch(
        &mut self,
        selection: Option<&DesktopRead>,
    ) -> bool {
        let next =
            selection.and_then(
                |(authority, (_, origin, read))| match authority {
                    CommandAuthority::Installed => {
                        self.host.watch_installed_client_read(origin, read)
                    }
                    CommandAuthority::HostPolicy => {
                        self.host.watch_cached_client_read(origin, read)
                    }
                },
            );
        match (&self.installed_read_changes, &next) {
            (None, None) => return false,
            (Some(current), Some(next))
                if current.receiver.same_channel(next) =>
            {
                return false;
            }
            _ => {}
        }
        self.installed_read_changes = next.map(|receiver| {
            let mut events = receiver.clone();
            let waker = Arc::clone(&self.waker_slot);
            let stop = CancellationToken::new();
            let guard = stop.clone().drop_guard();
            let closed = self.closed.clone();
            self.host.spawn(move |_| async move {
                loop {
                    tokio::select! {
                        () = stop.cancelled() => break,
                        () = closed.cancelled() => break,
                        event = events.changed() => {
                            if event.is_err() { break; }
                            if let Ok(slot) = waker.lock() && let Some(wake) = slot.as_ref() {
                                wake();
                            }
                        }
                    }
                }
            });
            InstalledReadChanges { receiver, _stop_listener: guard }
        });
        true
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
                WorkspaceEvent::PluginFetch {
                    plugin,
                    key,
                    action,
                } => {
                    let reply = match self.host.act(&plugin, action) {
                        Ok(Some(value)) => value,
                        Ok(None) => serde_json::Value::Null,
                        Err(error) => {
                            serde_json::json!({ "error": error.to_string() })
                        }
                    };
                    state.apply_host_update(
                        &HostUpdate::PluginFetched { plugin, key, reply },
                        now_nanos,
                    );
                    changed = true;
                }
                WorkspaceEvent::PluginAct {
                    plugin,
                    action,
                    asker,
                    request,
                    setup_scope,
                } => {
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
                                        asker,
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
                            &HostUpdate::PluginActionFinished {
                                plugin,
                                request,
                                error,
                            },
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
                WorkspaceEvent::PluginSettings {
                    plugin,
                    project,
                    settings,
                } => {
                    self.host.save_settings(
                        &plugin,
                        project.as_deref(),
                        settings,
                    );
                    let catalog = self.host.catalog(heiko_demo::catalog());
                    state.apply_host_update(
                        &HostUpdate::Catalog(Box::new(catalog)),
                        now_nanos,
                    );
                    changed = true;
                }
                WorkspaceEvent::Picture { picture, .. } => {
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
                WorkspaceEvent::PreviewLanding { run } => {
                    state.apply_host_update(
                        &HostUpdate::LandingPreview {
                            run,
                            preview: Ok(heiko_demo::landing_preview(false)),
                        },
                        now_nanos,
                    );
                    changed = true;
                }
                WorkspaceEvent::Land { run } => {
                    self.host.landed();
                    state.apply_host_update(
                        &HostUpdate::Landed {
                            run,
                            landing: Ok(heiko_demo::landing_preview(false)),
                        },
                        now_nanos,
                    );
                    let catalog = self.host.catalog(heiko_demo::catalog());
                    state.apply_host_update(
                        &HostUpdate::Catalog(Box::new(catalog)),
                        now_nanos,
                    );
                    changed = true;
                }
                WorkspaceEvent::NewRun {
                    prompt,
                    model,
                    project,
                    issue,
                    request,
                    ..
                } => {
                    let id = AgentRunId(
                        format!("demo-new-{}", self.next_run).into(),
                    );
                    self.next_run += 1;
                    let title = heiko_ui_state::titles::placeholder(&prompt);
                    let repo = if project.0.is_empty() {
                        "heiko-agent"
                    } else {
                        project.0.as_str()
                    };
                    let mut view = heiko_ui_state::view::RunView::new(
                        id,
                        title,
                        "coder",
                        &model.model,
                    )
                    .in_project(&project.0, repo)
                    .started("just now");
                    view.issue = issue;
                    view.fork_request = request;
                    view.push_user(&prompt);
                    view.status = heiko_ui_state::view::RunStatus::Running;
                    state.apply_host_update(
                        &HostUpdate::Run(Box::new(view)),
                        now_nanos,
                    );
                    changed = true;
                }
                WorkspaceEvent::Cancel { run } => {
                    state.apply_host_update(
                        &HostUpdate::Event(
                            heiko_agent::event::RunEvent::RunEnd {
                                run,
                                parent: None,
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

fn setup_live_bridge(state: &mut RuneShellState, waker: Waker) {
    state.set_client_consent_waker(waker.clone());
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
    let mut changed = state.poll_client_consent();
    changed |= state.poll_secret_entry(tx);
    if let Ok(mut slot) = live_bridge_slot().lock()
        && let Some(bridge) = slot.as_mut()
        && bridge.poll(state)
    {
        changed = true;
    }
    if let Ok(mut slot) = demo_driver_slot().lock()
        && let Some(demo) = slot.as_mut()
        && demo.poll(state, now_nanos())
    {
        changed = true;
    }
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

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct DesktopEnv {
    visual: Option<String>,
    editor: Option<String>,
    terminal: Option<String>,
}

impl DesktopEnv {
    fn from_process() -> Self {
        let non_empty = |key: &str| {
            std::env::var(key)
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        Self {
            visual: non_empty("VISUAL"),
            editor: non_empty("EDITOR"),
            terminal: non_empty("TERMINAL"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LaunchCommand {
    program: String,
    args: Vec<String>,
    current_dir: Option<PathBuf>,
}

fn split_command_words(raw: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut chars = raw.chars().peekable();
    let mut in_single = false;
    let mut in_double = false;
    let mut active = false;

    while let Some(ch) = chars.next() {
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                current.push(ch);
            }
        } else if in_double {
            if ch == '"' {
                in_double = false;
            } else if ch == '\\'
                && matches!(chars.peek(), Some('"' | '\\' | '$' | '`'))
            {
                if let Some(escaped) = chars.next() {
                    current.push(escaped);
                }
            } else {
                current.push(ch);
            }
        } else if ch.is_whitespace() {
            if active {
                words.push(std::mem::take(&mut current));
                active = false;
            }
        } else if ch == '\'' {
            in_single = true;
            active = true;
        } else if ch == '"' {
            in_double = true;
            active = true;
        } else if ch == '\\' {
            active = true;
            if let Some(escaped) = chars.next() {
                current.push(escaped);
            }
        } else {
            active = true;
            current.push(ch);
        }
    }
    if active {
        words.push(current);
    }
    words
}

fn is_tui_editor(program: &str) -> bool {
    matches!(
        Path::new(program).file_name().and_then(|n| n.to_str()),
        Some("nvim" | "vim" | "vi" | "hx" | "helix" | "nano" | "kak" | "micro")
    )
}

fn platform_open_command(
    platform: DesktopPlatform,
    target: &str,
    current_dir: Option<PathBuf>,
) -> LaunchCommand {
    match platform {
        DesktopPlatform::MacOs => LaunchCommand {
            program: "open".to_owned(),
            args: vec![target.to_owned()],
            current_dir,
        },
        DesktopPlatform::Windows => LaunchCommand {
            program: "cmd".to_owned(),
            args: vec![
                "/C".to_owned(),
                "start".to_owned(),
                String::new(),
                target.to_owned(),
            ],
            current_dir,
        },
        DesktopPlatform::Linux => LaunchCommand {
            program: "xdg-open".to_owned(),
            args: vec![target.to_owned()],
            current_dir,
        },
    }
}

fn plan_desktop_action(
    action: &DesktopAction,
    platform: DesktopPlatform,
    env: &DesktopEnv,
) -> Vec<LaunchCommand> {
    match action {
        DesktopAction::OpenUrl(url) => {
            vec![platform_open_command(platform, url, None)]
        }
        DesktopAction::OpenPath(path) => {
            let target = path.to_string_lossy().into_owned();
            vec![platform_open_command(platform, &target, None)]
        }
        DesktopAction::RevealPath(path) => match platform {
            DesktopPlatform::MacOs => vec![LaunchCommand {
                program: "open".to_owned(),
                args: vec![
                    "-R".to_owned(),
                    path.to_string_lossy().into_owned(),
                ],
                current_dir: None,
            }],
            DesktopPlatform::Windows => vec![LaunchCommand {
                program: "explorer.exe".to_owned(),
                args: vec![format!("/select,{}", path.display())],
                current_dir: None,
            }],
            DesktopPlatform::Linux => {
                let dir = if path.is_dir() {
                    path.as_path()
                } else {
                    path.parent()
                        .filter(|p| !p.as_os_str().is_empty())
                        .unwrap_or(path.as_path())
                };
                vec![LaunchCommand {
                    program: "xdg-open".to_owned(),
                    args: vec![dir.to_string_lossy().into_owned()],
                    current_dir: None,
                }]
            }
        },
        DesktopAction::OpenInEditor { dir, file } => {
            let target =
                file.as_ref().unwrap_or(dir).to_string_lossy().into_owned();
            let cwd = Some(dir.clone());
            let mut candidates = Vec::new();

            if let Some(visual) = env.visual.as_deref() {
                let words = split_command_words(visual);
                if let Some((prog, rest)) = words.split_first() {
                    let mut args = rest.to_vec();
                    args.push(target.clone());
                    candidates.push(LaunchCommand {
                        program: prog.clone(),
                        args,
                        current_dir: cwd.clone(),
                    });
                }
            }

            if let Some(editor) = env.editor.as_deref() {
                let words = split_command_words(editor);
                if let Some((prog, rest)) = words.split_first() {
                    if is_tui_editor(prog) {
                        let mut editor_cmd = Vec::with_capacity(rest.len() + 2);
                        editor_cmd.push(prog.clone());
                        editor_cmd.extend(rest.iter().cloned());
                        editor_cmd.push(target.clone());

                        if let Some(term) = env.terminal.as_deref() {
                            let twords = split_command_words(term);
                            if let Some((tprog, trest)) = twords.split_first() {
                                let mut args = trest.to_vec();
                                args.push("-e".to_owned());
                                args.extend(editor_cmd.iter().cloned());
                                candidates.push(LaunchCommand {
                                    program: tprog.clone(),
                                    args,
                                    current_dir: cwd.clone(),
                                });
                            }
                        }

                        if platform == DesktopPlatform::Linux {
                            for (term, flag) in [
                                ("xdg-terminal-exec", None),
                                ("ghostty", Some("-e")),
                                ("kitty", Some("-e")),
                                ("alacritty", Some("-e")),
                                ("foot", None),
                                ("x-terminal-emulator", Some("-e")),
                            ] {
                                let mut args = Vec::new();
                                if let Some(flag) = flag {
                                    args.push(flag.to_owned());
                                }
                                args.extend(editor_cmd.iter().cloned());
                                candidates.push(LaunchCommand {
                                    program: term.to_owned(),
                                    args,
                                    current_dir: cwd.clone(),
                                });
                            }
                        }
                    } else {
                        let mut args = rest.to_vec();
                        args.push(target.clone());
                        candidates.push(LaunchCommand {
                            program: prog.clone(),
                            args,
                            current_dir: cwd.clone(),
                        });
                    }
                }
            }

            candidates.push(platform_open_command(platform, &target, cwd));
            candidates
        }
        DesktopAction::OpenTerminal { dir } => {
            let cwd = Some(dir.clone());
            let dir_str = dir.to_string_lossy().into_owned();
            let mut candidates = Vec::new();

            if let Some(term) = env.terminal.as_deref() {
                let words = split_command_words(term);
                if let Some((prog, rest)) = words.split_first() {
                    candidates.push(LaunchCommand {
                        program: prog.clone(),
                        args: rest.to_vec(),
                        current_dir: cwd.clone(),
                    });
                }
            }

            match platform {
                DesktopPlatform::Linux => {
                    candidates.extend([
                        LaunchCommand {
                            program: "xdg-terminal-exec".to_owned(),
                            args: Vec::new(),
                            current_dir: cwd.clone(),
                        },
                        LaunchCommand {
                            program: "ghostty".to_owned(),
                            args: vec![format!(
                                "--working-directory={dir_str}"
                            )],
                            current_dir: cwd.clone(),
                        },
                        LaunchCommand {
                            program: "kitty".to_owned(),
                            args: vec![
                                "--directory".to_owned(),
                                dir_str.clone(),
                            ],
                            current_dir: cwd.clone(),
                        },
                        LaunchCommand {
                            program: "alacritty".to_owned(),
                            args: vec![
                                "--working-directory".to_owned(),
                                dir_str.clone(),
                            ],
                            current_dir: cwd.clone(),
                        },
                        LaunchCommand {
                            program: "foot".to_owned(),
                            args: vec![format!(
                                "--working-directory={dir_str}"
                            )],
                            current_dir: cwd.clone(),
                        },
                        LaunchCommand {
                            program: "wezterm".to_owned(),
                            args: vec![
                                "start".to_owned(),
                                "--cwd".to_owned(),
                                dir_str.clone(),
                            ],
                            current_dir: cwd.clone(),
                        },
                        LaunchCommand {
                            program: "gnome-terminal".to_owned(),
                            args: vec![format!(
                                "--working-directory={dir_str}"
                            )],
                            current_dir: cwd.clone(),
                        },
                        LaunchCommand {
                            program: "konsole".to_owned(),
                            args: vec!["--workdir".to_owned(), dir_str.clone()],
                            current_dir: cwd.clone(),
                        },
                        LaunchCommand {
                            program: "xfce4-terminal".to_owned(),
                            args: vec![format!(
                                "--working-directory={dir_str}"
                            )],
                            current_dir: cwd.clone(),
                        },
                        LaunchCommand {
                            program: "x-terminal-emulator".to_owned(),
                            args: Vec::new(),
                            current_dir: cwd,
                        },
                    ]);
                }
                DesktopPlatform::MacOs => {
                    for app in ["Ghostty", "iTerm", "Terminal"] {
                        candidates.push(LaunchCommand {
                            program: "open".to_owned(),
                            args: vec![
                                "-a".to_owned(),
                                app.to_owned(),
                                dir_str.clone(),
                            ],
                            current_dir: cwd.clone(),
                        });
                    }
                }
                DesktopPlatform::Windows => {
                    candidates.push(LaunchCommand {
                        program: "wt.exe".to_owned(),
                        args: vec!["-d".to_owned(), dir_str],
                        current_dir: cwd.clone(),
                    });
                    candidates.push(LaunchCommand {
                        program: "cmd.exe".to_owned(),
                        args: vec![
                            "/C".to_owned(),
                            "start".to_owned(),
                            String::new(),
                            "cmd.exe".to_owned(),
                        ],
                        current_dir: cwd,
                    });
                }
            }
            candidates
        }
    }
}

fn execute_desktop_action(action: &DesktopAction) {
    let env = DesktopEnv::from_process();
    let candidates =
        plan_desktop_action(action, DesktopPlatform::current(), &env);
    let mut last_err: Option<std::io::Error> = None;
    for candidate in &candidates {
        let mut cmd = std::process::Command::new(&candidate.program);
        cmd.args(&candidate.args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if let Some(dir) = &candidate.current_dir
            && dir.is_dir()
        {
            cmd.current_dir(dir);
        }
        match cmd.spawn() {
            Ok(_child) => return,
            Err(err) => {
                last_err = Some(err);
            }
        }
    }
    if let Some(err) = last_err {
        eprintln!("heiko: failed to execute {action:?}: {err}");
    }
}

/// Applies one host output to the window and publishes it to phones
/// through the shared mirror step (#85).
fn apply_host_out(
    state: &mut RuneShellState,
    publisher: &MirrorPublisher,
    out: HostOut,
) -> bool {
    let now = now_nanos();
    match out {
        HostOut::Update(update) => {
            if let HostUpdate::Alert { title, message } = &update {
                eprintln!("heiko: {title}: {message}");
            }
            let derived = state.apply_host_update(&update, now);
            state.with_workspace(|ws| {
                publisher.update(&ws.synced, &update, derived)
            });
            true
        }
        HostOut::Streamed(event) => {
            let derived = state.apply_run_event(&event, now);
            publisher.event(&event, derived);
            true
        }
        HostOut::Steer { run, text, done } => {
            state.update_workspace(|ws| {
                ws.steer(run, text);
                ((), Vec::new())
            });
            let _ = done.send(Ok(()));
            true
        }
        HostOut::OpenUrl(url) => {
            execute_desktop_action(&DesktopAction::OpenUrl(url));
            false
        }
        HostOut::OpenTerminal { dir } => {
            execute_desktop_action(&DesktopAction::OpenTerminal { dir });
            false
        }
        HostOut::OpenInEditor { dir, file } => {
            execute_desktop_action(&DesktopAction::OpenInEditor { dir, file });
            false
        }
        HostOut::ConflictsOnMain { .. } => false,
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
    state.phone_preview = phone_preview;
    if phone_preview {
        state.viewport_width = viewport.0;
        state.layout = ShellLayout::Phone;
    }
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
                    WorkspaceEvent::NewRun { request, .. } => request,
                    _ => None,
                }));
            }
            if let Some(request) = requests.pop() {
                state.apply_host_update(
                    &HostUpdate::LaunchFailed {
                        request,
                        error: "No project heiko-sync: it was removed \
                                while the run was starting."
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
            if let Some(shell_route) = ShellRoute::parse(screen) {
                state.apply(ShellAction::Navigate(shell_route));
                return true;
            }
            false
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
    heiko::install();
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    heiko_luau_plugins_host::pool::set_jobs((cores / 2).max(1));
    let _ = heiko::load_built_in_plugins();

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
        &HostUpdate::PullRequest {
            run: AgentRunId(Arc::from("mutants-triage")),
            pr: Box::new(heiko_demo::mutants_pull_request()),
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
        state.navigate_workspace(Route::Inbox {
            done: false,
            item: None,
        });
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

    state.take_workspace_events();
    #[cfg(test)]
    if !args.native_root {
        install_default_root(&mut state);
    }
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
        let events = if ok && ws.route() == &ws.route().tab().route() {
            ws.switch_tab(ws.route().tab())
        } else {
            Vec::new()
        };
        (ok, events)
    });
    if opened {
        state.repo_row_menu = (screen == "repository-open")
            .then(|| heiko_ui_plugin::RepoId("heiko-plugins".to_owned()));
        match screen {
            "inbox-land" => state.toggle_card("rotation-jitter", "j3"),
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
            "scheduled" => state.inspector_open = true,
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
        state.navigate_workspace(Route::Inbox {
            done: false,
            item: None,
        });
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
    let needs_project = catalog
        .as_ref()
        .is_some_and(|catalog| catalog.listed_projects().next().is_none());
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
    } else if needs_project && args.open.is_none() && args.prompt.is_none() {
        state.update_workspace(|ws| {
            // Skip optional forge sign-in so a project can be created
            // immediately, even without a repository.
            ((), ws.new_project(&[]))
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
        state.set_composer_text(prompt);
        state.apply(ShellAction::SubmitPrompt);
    }
    state
}

fn desktop_app_spec(viewport: (f32, f32)) -> AppSpec<RuneShellState> {
    with_heiko_fonts(AppSpec::<RuneShellState> {
        min_size: Some(MIN_WINDOW_SIZE),
        scenes: &[
            ("inbox", |s| {
                s.apply(ShellAction::Navigate(ShellRoute::Inbox));
            }),
            ("new_run", |s| {
                s.apply(ShellAction::Navigate(ShellRoute::NewRun));
            }),
            ("run", |s| {
                s.apply(ShellAction::Navigate(ShellRoute::Run(
                    "run-1".to_owned(),
                )));
            }),
            ("search", |s| {
                s.apply(ShellAction::OpenSearch);
            }),
            ("slash", |s| {
                s.apply(ShellAction::Navigate(ShellRoute::NewRun));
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
    heiko_luau_plugins_host::pool::set_jobs((cores / 2).max(1));
    if let Err(error) = heiko::load_built_in_plugins() {
        eprintln!("heiko serve: could not load built-in plugins: {error:#}");
        std::process::exit(1);
    }

    let home = std::env::var_os("HOME").map(PathBuf::from);
    let settings = credentials.dir.join("models.json");
    let config = HostConfig {
        model: args.model,
        credentials,
        store: data_dir.join("runs.db"),
        repos: data_dir.join("repos"),
        settings,
        project_list: data_dir.join("projects.json"),
        home: home.clone(),
        services: heiko::app_services(home.as_deref()),
    };

    let (host, events) = match Host::new(config) {
        Ok(pair) => pair,
        Err(error) => {
            eprintln!("heiko serve: could not start host: {error:#}");
            std::process::exit(1);
        }
    };
    let serve_config = heiko_ui::serve::ServeConfig {
        phones_plugin: heiko_phones::NAME.to_owned(),
        listen: args.listen,
        pair: args.pair,
    };
    if let Err(error) =
        heiko_ui::serve::run_serve_blocking(host, events, serve_config)
    {
        eprintln!("heiko serve: {error:#}");
        std::process::exit(1);
    }
}

fn main() {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let args = match parse_args(&raw_args) {
        Ok(CliOutcome::Help) => {
            println!("{USAGE}");
            return;
        }
        Ok(CliOutcome::ServeHelp) => {
            println!("{SERVE_USAGE}");
            return;
        }
        Ok(CliOutcome::Version) => {
            println!("heiko {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Ok(CliOutcome::Serve(serve_args)) => {
            run_serve(serve_args);
            return;
        }
        Ok(CliOutcome::Run(args)) => args,
        Err(error) => {
            eprintln!("heiko: {error}");
            std::process::exit(2);
        }
    };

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
        heiko_luau_plugins_host::pool::set_jobs((cores / 2).max(1));

        let home = std::env::var_os("HOME").map(PathBuf::from);
        let config = HostConfig {
            model: args.model.clone(),
            credentials: credentials.clone(),
            store: data_dir.join("runs.db"),
            repos: data_dir.join("repos"),
            settings: credentials.dir.join("models.json"),
            project_list: data_dir.join("projects.json"),
            home: home.clone(),
            services: heiko::app_services(home.as_deref()),
        };

        match heiko::load_built_in_plugins().and_then(|()| Host::new(config)) {
            Ok((host, events)) => {
                let catalog = host.catalog_now();
                let signed_in = host.signed_in();
                let installed = host.installed_client_presentations();
                let host_id = host.replica_id();
                let (host, channels) = host.drive(events);
                install_live_bridge(LiveBridge::start(
                    host,
                    channels,
                    instance_lock,
                ));
                let mut state =
                    build_live_state(&args, Some(catalog), signed_in);
                state.update_workspace(|ws| {
                    ws.bind_client_release_host(Some(host_id));
                    ws.observe_client_release();
                    ((), Vec::new())
                });
                let approvals =
                    heiko_ui_rune::client_consent::DiskStore::at(&data_dir);
                if let Err(error) =
                    state.configure_client_consent(Arc::new(approvals))
                {
                    eprintln!(
                        "heiko: could not read local client approvals: {error}"
                    );
                }
                if let Err(error) = state
                    .configure_desktop_layouts(&data_dir, host_id.to_string())
                {
                    eprintln!(
                        "heiko: could not read installed desktop layouts: {error}"
                    );
                }
                state.update_installed_presentations(installed);
                state
            }
            Err(error) => {
                eprintln!("heiko-rune: cannot start agents: {error:#}");
                build_live_state(&args, None, false)
            }
        }
    };

    if !args.native_root
        && matches!(
            initial_state.selected_root(),
            heiko_ui_rune::shell::root::Choice::Bundled
        )
        && let Err(error) =
            heiko_ui_rune::shell::packaged_root::activate(&mut initial_state)
    {
        eprintln!("heiko: native recovery after a Luau root failure: {error}");
    }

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
        .on_quit(shutdown_live_bridge)
        .run();
}

#[cfg(test)]
pub(crate) fn install_default_root(state: &mut RuneShellState) {
    use std::{path::PathBuf, sync::OnceLock};

    use heiko_luau_plugins_host::{
        client_bundle::{pack_from_directory, standalone_contracts},
        runtime::{Files, PLUGIN},
    };
    use heiko_ui_client::bundle::Verified;
    use heiko_ui_rune::shell::packaged_root;

    static ARCHIVE: OnceLock<Verified> = OnceLock::new();
    let verified = ARCHIVE.get_or_init(|| {
        if let Ok(verified) = packaged_root::read() {
            return verified;
        }
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../client/default");
        let files =
            Files::read(&folder, PLUGIN).expect("read client/default files");
        let contracts = standalone_contracts(&files)
            .expect("client/default standalone contracts");
        let bundle = pack_from_directory(&folder, &files, &contracts, &[])
            .expect("pack client/default bundle");
        Verified::verify(&bundle.bytes, &bundle.digest)
            .expect("verify client/default bundle")
    });
    state
        .install_default_luau_root(verified)
        .expect("install default Luau root");
}

#[cfg(test)]
mod tests {
    use heiko_ui_data::probe::{ProbeRect, runs_out_rect};
    use heiko_ui_rune::RuneScreenRunner;
    use heiko_ui_state::models::ModelChoice;

    use super::*;

    fn strings(slice: &[&str]) -> Vec<String> {
        slice.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn shell_observation_lifetime_desktop_live_state_retains_no_action_history()
    {
        use heiko_ui_state::{catalog::Project, view::RunView};
        let catalog = Catalog {
            projects: vec![Project::new("workspace", "Workspace", [])],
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
            state.apply(ShellAction::Navigate(ShellRoute::Run(id.into())));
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
                    WorkspaceEvent::Say { run, text, .. } if run.0.as_ref() == id && text == &prompt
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
            catalog::Project,
            models::Effort,
            view::{Item, RunView},
        };
        let mut catalog = Catalog {
            projects: vec![Project::new("project", "Project", [])],
            ..Catalog::default()
        };
        catalog
            .models
            .settings
            .set_default("coder", ModelChoice::new("before", Effort::Medium));
        let mut state = build_live_state(&Args::default(), Some(catalog), true);
        install_default_root(&mut state);
        for id in ["a", "b"] {
            let mut run =
                RunView::new(AgentRunId(id.into()), id, "coder", "before");
            run.project = ProjectId::from("project");
            run.items.push(Item::Text("Waiting for an answer.".into()));
            state.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
        }
        for (route, prompt, via_key) in [
            (
                Route::Inbox {
                    done: false,
                    item: Some("inbox-a".into()),
                },
                "/plan preview",
                false,
            ),
            (Route::Run(AgentRunId("a".into())), "/plan  switch", true),
            (Route::Run(AgentRunId("a".into())), "ordinary", false),
        ] {
            state.navigate_workspace(route);
            state.apply(ShellAction::ActivateModel("before".into()));
            assert_eq!(
                state.with_workspace(|ws| ws.composer_target_run()),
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
                        WorkspaceEvent::Say { .. }
                            | WorkspaceEvent::NewRun { .. }
                    )
                })
                .collect();
            assert!(
                matches!(observed.as_slice(),
                [WorkspaceEvent::Say { run, text, model, request: Some(_), images, .. }]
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
    fn single_workspace_delivery_desktop_keeps_launch_cancel_and_project_selection()
     {
        let mut runner = RuneScreenRunner::sample((1440.0, 900.0));
        install_default_root(runner.state_mut());
        runner.invalidate();
        runner.settle();
        runner.open(ShellRoute::NewRun);
        runner.set_composer("start from heiko");
        runner.click("composer-submit").unwrap();
        let state = runner.state_mut();
        state.apply(ShellAction::SelectProject("docs".into()));
        state.apply(ShellAction::Navigate(ShellRoute::Run("run-1".into())));
        state.apply(ShellAction::StopActiveRun);
        state.apply(ShellAction::StopActiveRun);
        state.apply(ShellAction::GoBack);

        let mut sent = Vec::new();
        assert!(forward_desktop_events(state, |event| sent.push(event)));
        let effects = sent
            .iter()
            .filter(|event| !matches!(event, WorkspaceEvent::Ui { .. }))
            .collect::<Vec<_>>();
        assert!(
            matches!(
                effects.as_slice(),
                [
                    WorkspaceEvent::NewRun { project, model, request: Some(_), prompt, .. },
                    WorkspaceEvent::OpenProjects(projects),
                    WorkspaceEvent::Cancel { run },
                ] if project.as_str() == "heiko"
                    && model.model == "claude-sonnet-4"
                    && prompt == "start from heiko"
                    && projects.iter().any(|project| project.as_str() == "docs")
                    && run.0.as_ref() == "run-1"
            ),
            "{sent:?}"
        );
        assert!(!forward_desktop_events(state, |_| panic!(
            "second poll emitted a command"
        )));
        assert_eq!(state.runs.len(), 3);
    }

    #[test]
    fn live_startup_opens_new_project_when_signed_in_without_projects() {
        let mut state =
            build_live_state(&Args::default(), Some(Catalog::default()), true);
        state.with_workspace(|ws| {
            assert_eq!(ws.route(), &Route::Setup(SetupStep::Repos));
            assert_eq!(ws.adding_into(), None);
        });
        state.update_workspace(|ws| {
            ws.set_project_name("Fresh project");
            ((), ws.clone_selected(&[]))
        });
        assert!(state.take_workspace_events().iter().any(|event| {
            matches!(event, WorkspaceEvent::CreateProject { name, request: None } if name == "Fresh project")
        }));
    }

    #[test]
    fn live_startup_only_opens_new_project_for_the_default_signed_in_route() {
        use heiko_ui_state::catalog::Project;

        let args = Args::default();
        let visible = Catalog {
            projects: vec![Project::new("existing", "Existing project", [])],
            ..Catalog::default()
        };
        let hidden = Catalog {
            projects: vec![Project {
                hidden: true,
                ..Project::new("archived", "Archived project", [])
            }],
            ..Catalog::default()
        };
        for (args, catalog, signed_in, expected) in [
            (&args, Some(visible), true, Route::inbox()),
            (&args, Some(hidden), true, Route::Setup(SetupStep::Repos)),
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
        assert_eq!(parse_args(&strings(&["--help"])), Ok(CliOutcome::Help));
        assert_eq!(parse_args(&strings(&["-h"])), Ok(CliOutcome::Help));
        assert_eq!(
            parse_args(&strings(&["--version"])),
            Ok(CliOutcome::Version)
        );
        assert_eq!(
            parse_args(&strings(&[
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
            ])),
            Ok(CliOutcome::Run(Args {
                demo: true,
                open: Some("compare".to_owned()),
                finished: true,
                steps: Some(9),
                phone: true,
                frame: Some((1440.0, 900.0)),
                snap: Some(PathBuf::from("/tmp/out.png")),
                ..Args::default()
            }))
        );
        assert_eq!(
            parse_args(&strings(&["--demo-script", "/tmp/demo.luau"])),
            Ok(CliOutcome::Run(Args {
                demo: true,
                demo_script: Some(PathBuf::from("/tmp/demo.luau")),
                ..Args::default()
            }))
        );
        assert!(parse_args(&strings(&["--steps", "abc"])).is_err());
        assert!(parse_args(&strings(&["--steps"])).is_err());
        assert!(parse_args(&strings(&["--frame", "0x900"])).is_err());
        assert!(parse_args(&strings(&["--frame", "bad"])).is_err());
        assert!(parse_args(&strings(&["--unknown-flag"])).is_err());
    }

    #[test]
    fn startup_without_opt_in_uses_bundled_default_and_inert_legacy_flag() {
        assert!(!USAGE.contains("--luau-root"));
        assert_eq!(
            parse_args(&strings(&[])),
            Ok(CliOutcome::Run(Args::default()))
        );
        assert_eq!(
            parse_args(&strings(&["--luau-root"])),
            Ok(CliOutcome::Run(Args::default()))
        );
        let native = Args {
            native_root: true,
            ..Args::default()
        };
        assert_eq!(
            parse_args(&strings(&["--native-root"])),
            Ok(CliOutcome::Run(native))
        );
        assert_eq!(
            parse_args(&strings(&["--native-root", "--luau-root"])),
            Ok(CliOutcome::Run(Args {
                native_root: true,
                ..Args::default()
            }))
        );
    }

    #[test]
    fn resolves_viewport_and_phone_preview_for_desktop_phone_and_frame() {
        assert_eq!(Args::default().viewport_size(), DESKTOP_SIZE);
        assert!(!Args::default().phone_preview());
        let phone = Args {
            phone: true,
            ..Args::default()
        };
        assert_eq!(phone.viewport_size(), PHONE_SIZE);
        assert!(!phone.phone_preview());
        let explicit = Args {
            phone: true,
            frame: Some((1280.0, 800.0)),
            ..Args::default()
        };
        assert_eq!(explicit.viewport_size(), (1280.0, 800.0));
        assert!(explicit.phone_preview());
        let with_snap = Args {
            snap: Some(PathBuf::from("/tmp/snap.png")),
            scene: Some("inbox".to_owned()),
            ..Args::default()
        };
        assert_eq!(
            with_snap.rune_tooling_args(),
            vec!["--snap", "/tmp/snap.png", "--scene", "inbox"]
        );
    }

    #[test]
    fn plans_typed_desktop_actions_across_platforms_and_environments() {
        assert_eq!(
            split_command_words("code --reuse-window \"/tmp/my repo\""),
            vec!["code", "--reuse-window", "/tmp/my repo"]
        );

        let empty = DesktopEnv::default();
        let url_plan = plan_desktop_action(
            &DesktopAction::OpenUrl("https://github.com/cfcosta/heiko".into()),
            DesktopPlatform::Linux,
            &empty,
        );
        assert_eq!(
            url_plan,
            vec![LaunchCommand {
                program: "xdg-open".to_owned(),
                args: vec!["https://github.com/cfcosta/heiko".to_owned()],
                current_dir: None,
            }]
        );

        let file_path = PathBuf::from("/tmp/workspace/src/lib.rs");
        assert_eq!(
            plan_desktop_action(
                &DesktopAction::RevealPath(file_path.clone()),
                DesktopPlatform::Linux,
                &empty,
            )[0],
            LaunchCommand {
                program: "xdg-open".to_owned(),
                args: vec!["/tmp/workspace/src".to_owned()],
                current_dir: None,
            }
        );
        assert_eq!(
            plan_desktop_action(
                &DesktopAction::RevealPath(file_path.clone()),
                DesktopPlatform::MacOs,
                &empty,
            )[0],
            LaunchCommand {
                program: "open".to_owned(),
                args: vec![
                    "-R".to_owned(),
                    "/tmp/workspace/src/lib.rs".to_owned(),
                ],
                current_dir: None,
            }
        );
        assert_eq!(
            plan_desktop_action(
                &DesktopAction::RevealPath(file_path.clone()),
                DesktopPlatform::Windows,
                &empty,
            )[0],
            LaunchCommand {
                program: "explorer.exe".to_owned(),
                args: vec!["/select,/tmp/workspace/src/lib.rs".to_owned()],
                current_dir: None,
            }
        );

        let dir = PathBuf::from("/tmp/workspace");
        let gui_env = DesktopEnv {
            visual: Some("zed --wait".to_owned()),
            editor: Some("nvim".to_owned()),
            terminal: Some("ghostty".to_owned()),
        };
        let editor_plan = plan_desktop_action(
            &DesktopAction::OpenInEditor {
                dir: dir.clone(),
                file: Some(file_path.clone()),
            },
            DesktopPlatform::Linux,
            &gui_env,
        );
        assert_eq!(
            editor_plan[0],
            LaunchCommand {
                program: "zed".to_owned(),
                args: vec![
                    "--wait".to_owned(),
                    "/tmp/workspace/src/lib.rs".to_owned(),
                ],
                current_dir: Some(dir.clone()),
            }
        );
        assert_eq!(
            editor_plan[1],
            LaunchCommand {
                program: "ghostty".to_owned(),
                args: vec![
                    "-e".to_owned(),
                    "nvim".to_owned(),
                    "/tmp/workspace/src/lib.rs".to_owned(),
                ],
                current_dir: Some(dir.clone()),
            }
        );

        let term_plan = plan_desktop_action(
            &DesktopAction::OpenTerminal { dir: dir.clone() },
            DesktopPlatform::Linux,
            &gui_env,
        );
        assert_eq!(
            term_plan[0],
            LaunchCommand {
                program: "ghostty".to_owned(),
                args: Vec::new(),
                current_dir: Some(dir),
            }
        );
    }

    #[test]
    fn renders_desktop_startup_state_headlessly_with_zero_overflow() {
        let args = Args {
            demo: true,
            ..Args::default()
        };
        let (state, _driver) = build_demo_state(&args).expect("demo state");
        assert_eq!(state.layout, ShellLayout::Desktop);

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
        assert_eq!(state.layout, ShellLayout::Phone);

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
    fn sample_workspace_desktop_spec_uses_the_seeded_catalog() {
        let spec = desktop_app_spec((1440.0, 900.0));
        let shell = (spec.init)();
        assert_eq!(shell.route, ShellRoute::Inbox);
        assert!(shell.with_workspace(|ws| {
            ws.synced
                .catalog
                .project(&heiko_ui_plugin::ProjectId::from("heiko"))
                .is_some()
        }));
        assert_eq!(shell.with_workspace(|ws| ws.synced.runs.len()), 3);
    }

    #[test]
    fn wires_demo_open_steps_finished_and_centered_phone_preview() {
        for (screen, finished, steps, expected_route) in [
            (
                "compare",
                true,
                None,
                ShellRoute::Compare {
                    main: "retry-after".to_owned(),
                    fork: "backoff".to_owned(),
                },
            ),
            ("issues-board", false, None, ShellRoute::Issues),
            (
                "pr",
                true,
                None,
                ShellRoute::PullRequest("retry-after".to_owned()),
            ),
            (
                "log",
                false,
                Some(0),
                ShellRoute::Run("retry-after".to_owned()),
            ),
            (
                "memory",
                false,
                None,
                ShellRoute::Plugin {
                    plugin: "heiko-luau-plugins".to_owned(),
                    page: "luau-plugins".to_owned(),
                },
            ),
            ("workspace-clean", false, None, ShellRoute::Workspace),
            ("workspace-dirty", false, None, ShellRoute::Workspace),
            ("workspace-queued", false, None, ShellRoute::Workspace),
            ("workspace-conflict", false, None, ShellRoute::Workspace),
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
            assert_eq!(state.route, expected_route, "screen {screen}");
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
        assert!(preview_state.phone_preview);
        assert_eq!(preview_state.layout, ShellLayout::Phone);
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
    fn applies_host_catalog_and_streamed_events_to_shell_state() {
        let mut state = RuneShellState::new_workspace(DESKTOP_SIZE.0);
        let mut catalog = Catalog::default();
        catalog.projects.push(heiko_ui_state::catalog::Project::new(
            "heiko",
            "heiko",
            [],
        ));
        assert!(apply_host_out(
            &mut state,
            &MirrorPublisher::default(),
            HostOut::Update(HostUpdate::Catalog(Box::new(catalog))),
        ));
        assert_eq!(state.projects.len(), 1);
        assert_eq!(state.selected_project.as_deref(), Some("heiko"));

        let view = heiko_ui_state::view::RunView::new(
            AgentRunId("run-live".into()),
            "Live run",
            "coder",
            "gpt-5.4",
        );
        assert!(apply_host_out(
            &mut state,
            &MirrorPublisher::default(),
            HostOut::Update(HostUpdate::Run(Box::new(view))),
        ));
        assert!(apply_host_out(
            &mut state,
            &MirrorPublisher::default(),
            HostOut::Streamed(heiko_agent::event::RunEvent::TextDelta {
                run: AgentRunId("run-live".into()),
                parent: None,
                delta: "Hello from live host".to_owned(),
            }),
        ));
        assert_eq!(state.with_workspace(|ws| ws.synced.runs[0].items.len()), 1);
    }
}
