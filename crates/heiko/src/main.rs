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

mod scripted_demo;

use heiko_agent::tool::RunId as AgentRunId;
use heiko_ui::{
    accounts::Credentials,
    host::{Host, HostChannels, HostConfig, HostEventsTx, HostOut},
};
use heiko_ui_kit_rune::assets::with_heiko_fonts;
use heiko_ui_plugin::ProjectId;
use heiko_ui_rune::{
    RuneShellState,
    ShellAction,
    ShellCommand,
    ShellRoute,
    handle_key,
    view,
};
use heiko_ui_state::{
    catalog::Catalog,
    models::ModelChoice,
    setup::SetupStep,
    update::HostUpdate,
    workspace::WorkspaceEvent,
};
use rune::{App, AppSpec, Tx, Waker};
use tokio_util::sync::CancellationToken;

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
  --demo                open the Luau-scripted demo workspace without starting a host
  --demo-script <path>  run a custom Luau demo script (implies --demo)
  --finished            open the demo session already finished
  --open <screen>       open a named screen (inbox, run, new_run, search, slash)
  --phone               open at phone dimensions (390x844)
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
    demo_script: Option<PathBuf>,
    finished: bool,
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
            "--demo-script" => {
                let val = next("--demo-script", &mut i)?;
                parsed.demo = true;
                parsed.demo_script = Some(PathBuf::from(val));
            }
            "--finished" => parsed.finished = true,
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

/// Live host connection owned by the desktop Rune process.
struct LiveBridge {
    _host: Arc<Host>,
    events_tx: HostEventsTx,
    updates_rx: std_mpsc::Receiver<HostOut>,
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
            closed,
            ..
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

        Self {
            _host: host,
            events_tx,
            updates_rx: std_rx,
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

    fn poll(&mut self, state: &mut RuneShellState) -> bool {
        let mut changed = false;
        while let Ok(out) = self.updates_rx.try_recv() {
            if apply_host_out(state, out) {
                changed = true;
            }
        }
        for event in state.take_workspace_events() {
            self.events_tx.send(event);
            changed = true;
        }
        for url in state.take_open_urls() {
            open_external(&url);
        }
        forward_shell_commands(state, &self.events_tx);
        changed
    }

    fn shutdown(&self) {
        self.closed.cancel();
    }
}

static LIVE_BRIDGE: OnceLock<Mutex<Option<LiveBridge>>> = OnceLock::new();
static SCRIPTED_DEMO: OnceLock<Mutex<Option<scripted_demo::ScriptedDemoHost>>> =
    OnceLock::new();

fn live_bridge_slot() -> &'static Mutex<Option<LiveBridge>> {
    LIVE_BRIDGE.get_or_init(|| Mutex::new(None))
}

fn scripted_demo_slot()
-> &'static Mutex<Option<scripted_demo::ScriptedDemoHost>> {
    SCRIPTED_DEMO.get_or_init(|| Mutex::new(None))
}

fn install_live_bridge(bridge: LiveBridge) {
    if let Ok(mut slot) = live_bridge_slot().lock() {
        *slot = Some(bridge);
    }
}

fn install_scripted_demo(host: scripted_demo::ScriptedDemoHost) {
    if let Ok(mut slot) = scripted_demo_slot().lock() {
        *slot = Some(host);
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
        && bridge.poll(state)
    {
        changed = true;
    }
    if let Ok(mut slot) = scripted_demo_slot().lock()
        && let Some(demo) = slot.as_mut()
        && demo.poll(state, now_nanos())
    {
        changed = true;
    }
    for text in state.take_clipboard() {
        tx.copy(text);
        changed = true;
    }
    for url in state.take_open_urls() {
        open_external(&url);
    }
    changed
}

fn shutdown_live_bridge(_state: &mut RuneShellState, _tx: &mut Tx) {
    if let Ok(mut slot) = live_bridge_slot().lock()
        && let Some(bridge) = slot.take()
    {
        bridge.shutdown();
    }
    if let Ok(mut slot) = scripted_demo_slot().lock() {
        let _ = slot.take();
    }
}

fn default_model_choice(state: &RuneShellState) -> ModelChoice {
    let model = state
        .models
        .iter()
        .find(|m| m.active)
        .or_else(|| state.models.first())
        .map(|m| m.id.clone())
        .unwrap_or_default();
    ModelChoice::new(model, state.selected_effort)
}

fn forward_shell_commands(
    state: &mut RuneShellState,
    events_tx: &HostEventsTx,
) {
    let commands = state.drain_commands();
    if commands.is_empty() {
        return;
    }
    let choice = default_model_choice(state);
    for command in commands {
        match command {
            ShellCommand::NewRun {
                project_id,
                prompt,
                images,
            } => {
                let project = project_id
                    .or_else(|| state.selected_project.clone())
                    .map(ProjectId)
                    .unwrap_or_default();
                events_tx.send(WorkspaceEvent::NewRun {
                    prompt,
                    model: choice.clone(),
                    project,
                    images: images
                        .into_iter()
                        .map(heiko_ui_rune::ComposerImage::into_image_content)
                        .collect(),
                    issue: None,
                });
            }
            ShellCommand::SendMessage {
                run_id,
                prompt,
                images,
            } => {
                events_tx.send(WorkspaceEvent::Say {
                    run: AgentRunId(run_id.into()),
                    text: prompt,
                    model: choice.clone(),
                    images: images
                        .into_iter()
                        .map(heiko_ui_rune::ComposerImage::into_image_content)
                        .collect(),
                    class_a: None,
                });
            }
            ShellCommand::StopRun { run_id } => {
                events_tx.send(WorkspaceEvent::Cancel {
                    run: AgentRunId(run_id.into()),
                });
            }
            ShellCommand::SelectProject { project_id } => {
                events_tx.send(WorkspaceEvent::OpenProjects(vec![ProjectId(
                    project_id,
                )]));
            }
            ShellCommand::RunSlashCommand { name, args } => {
                let text = if args.is_empty() {
                    name
                } else {
                    format!("{name} {args}")
                };
                if let ShellRoute::Run(run_id) = &state.route {
                    events_tx.send(WorkspaceEvent::Say {
                        run: AgentRunId(run_id.as_str().into()),
                        text,
                        model: choice.clone(),
                        images: Vec::new(),
                        class_a: None,
                    });
                } else {
                    let project = state
                        .selected_project
                        .clone()
                        .map(ProjectId)
                        .unwrap_or_default();
                    events_tx.send(WorkspaceEvent::NewRun {
                        prompt: text,
                        model: choice.clone(),
                        project,
                        images: Vec::new(),
                        issue: None,
                    });
                }
            }
            ShellCommand::OpenRoute { .. } => {}
        }
    }
}

fn now_nanos() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

fn open_external(target: &str) {
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(target_os = "linux")]
    let cmd = "xdg-open";
    #[cfg(target_os = "windows")]
    let cmd = "cmd";

    #[cfg(target_os = "windows")]
    let spawn = std::process::Command::new(cmd)
        .args(["/C", "start", "", target])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    #[cfg(not(target_os = "windows"))]
    let spawn = std::process::Command::new(cmd)
        .arg(target)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();

    if let Err(err) = spawn {
        eprintln!("heiko: failed to open {target}: {err}");
    }
}

fn apply_host_out(state: &mut RuneShellState, out: HostOut) -> bool {
    let now = now_nanos();
    match out {
        HostOut::Update(update) => {
            if let HostUpdate::Alert { title, message } = &update {
                eprintln!("heiko: {title}: {message}");
            }
            state.apply_host_update(&update, now);
            true
        }
        HostOut::Streamed(event) => {
            state.apply_run_event(&event, now);
            true
        }
        HostOut::Steer { run, text, done } => {
            let steered = state.with_workspace(|_| false);
            let _ = steered;
            state.update_workspace(|ws| {
                ws.steer(run, text);
                ((), Vec::new())
            });
            let _ = done.send(Ok(()));
            true
        }
        HostOut::OpenUrl(url) => {
            open_external(&url);
            false
        }
        HostOut::ConflictsOnMain { .. } => false,
    }
}

fn acquire_instance_lock(
    data_dir: &std::path::Path,
) -> Result<std::fs::File, String> {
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

fn build_demo_state(
    viewport: (f32, f32),
    demo_script: Option<&Path>,
    prompt: Option<String>,
) -> anyhow::Result<(RuneShellState, scripted_demo::ScriptedDemoHost)> {
    let mut state = RuneShellState::new_workspace(viewport.0);
    state.window_size = viewport;

    let mut host = match demo_script {
        Some(path) => scripted_demo::ScriptedDemoHost::from_file(path)?,
        None => scripted_demo::ScriptedDemoHost::default_demo()?,
    };
    host.init(&mut state, now_nanos())?;
    if viewport.0 < 720.0 {
        state.navigate_workspace(heiko_ui_state::route::Route::Inbox {
            done: false,
            item: None,
        });
    }
    if let Some(prompt) = prompt {
        state.navigate_workspace(heiko_ui_state::route::Route::NewRun);
        state.set_composer_text(prompt);
        state.apply(ShellAction::SubmitPrompt);
        host.poll(&mut state, now_nanos());
    }
    state.take_events();
    state.drain_commands();
    state.take_workspace_events();
    Ok((state, host))
}

fn build_live_state(
    viewport: (f32, f32),
    catalog: Option<Catalog>,
    signed_in: bool,
    prompt: Option<String>,
) -> RuneShellState {
    let mut state = RuneShellState::new_workspace(viewport.0);
    state.window_size = viewport;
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
    state.take_events();
    state.drain_commands();
    state.take_workspace_events();
    if let Some(prompt) = prompt {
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

    let initial_state = if args.demo {
        match build_demo_state(
            viewport,
            args.demo_script.as_deref(),
            args.prompt.clone(),
        ) {
            Ok((state, host)) => {
                install_scripted_demo(host);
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
                let (host, channels) = host.drive(events);
                install_live_bridge(LiveBridge::start(
                    host,
                    channels,
                    instance_lock,
                ));
                build_live_state(
                    viewport,
                    Some(catalog),
                    signed_in,
                    args.prompt.clone(),
                )
            }
            Err(error) => {
                eprintln!("heiko-rune: cannot start agents: {error:#}");
                build_live_state(viewport, None, false, args.prompt.clone())
            }
        }
    };

    let spec = desktop_app_spec(viewport);
    App::new(spec)
        .init(move || initial_state)
        .args(rune_args)
        .on_quit(shutdown_live_bridge)
        .run();
}

#[cfg(test)]
mod tests {
    use heiko_ui_kit_rune::assets::register_fonts;
    use heiko_ui_rune::{
        RuneScreenRunner,
        RunnerCommand,
        RunnerResponse,
        ShellLayout,
    };
    use rune::{Env, Runtime};

    use super::*;

    fn strings(slice: &[&str]) -> Vec<String> {
        slice.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn parses_demo_phone_frame_snap_and_help_flags() {
        assert_eq!(parse_args(&strings(&["--help"])), Ok(CliOutcome::Help));
        assert_eq!(parse_args(&strings(&["-h"])), Ok(CliOutcome::Help));
        assert_eq!(
            parse_args(&strings(&["--version"])),
            Ok(CliOutcome::Version)
        );
        assert_eq!(
            parse_args(&strings(&[
                "--demo",
                "--phone",
                "--frame",
                "1440x900",
                "--snap",
                "/tmp/out.png",
            ])),
            Ok(CliOutcome::Run(Args {
                demo: true,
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
        assert!(parse_args(&strings(&["--frame", "0x900"])).is_err());
        assert!(parse_args(&strings(&["--frame", "bad"])).is_err());
        assert!(parse_args(&strings(&["--unknown-flag"])).is_err());
    }

    #[test]
    fn resolves_viewport_for_desktop_phone_and_explicit_frame() {
        assert_eq!(Args::default().viewport_size(), DESKTOP_SIZE);
        let phone = Args {
            phone: true,
            ..Args::default()
        };
        assert_eq!(phone.viewport_size(), PHONE_SIZE);
        let explicit = Args {
            phone: true,
            frame: Some((1280.0, 800.0)),
            ..Args::default()
        };
        assert_eq!(explicit.viewport_size(), (1280.0, 800.0));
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
    fn renders_desktop_startup_state_headlessly_with_zero_overflow() {
        let (state, _host) =
            build_demo_state(DESKTOP_SIZE, None, None).expect("demo state");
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
        let mut runner = RuneScreenRunner::new(state, DESKTOP_SIZE);
        let RunnerResponse::Elements {
            elements,
            overflow_ids,
            ..
        } = runner.execute(RunnerCommand::Elements)
        else {
            panic!("expected Elements response");
        };
        assert!(!elements.is_empty());
        assert!(
            overflow_ids.is_empty(),
            "desktop startup overflow: {overflow_ids:?}"
        );
    }

    #[test]
    fn renders_phone_startup_state_headlessly_with_zero_overflow() {
        let (state, _host) =
            build_demo_state(PHONE_SIZE, None, None).expect("demo state");
        assert_eq!(state.layout, ShellLayout::Phone);

        let mut rt =
            Runtime::new(state.clone(), view, PHONE_SIZE, Env::new(true, 1.0));
        register_fonts(&mut rt);
        rt.on_key = Some(handle_key);
        rt.frame(0.0);
        rt.settle_all();
        assert!(!rt.elements().is_empty());

        let mut runner = RuneScreenRunner::new(state, PHONE_SIZE);
        let RunnerResponse::Elements {
            elements,
            overflow_ids,
            ..
        } = runner.execute(RunnerCommand::Elements)
        else {
            panic!("expected Elements response");
        };
        assert!(!elements.is_empty());
        assert!(
            overflow_ids.is_empty(),
            "phone startup overflow: {overflow_ids:?}"
        );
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
            HostOut::Update(HostUpdate::Run(Box::new(view))),
        ));
        assert!(apply_host_out(
            &mut state,
            HostOut::Streamed(heiko_agent::event::RunEvent::TextDelta {
                run: AgentRunId("run-live".into()),
                parent: None,
                delta: "Hello from live host".to_owned(),
            }),
        ));
        assert_eq!(state.runs[0].transcript.len(), 1);
    }
}
