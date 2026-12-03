//! Opens the interface.
//!
//! `heiko` runs a real coding agent in the repositories cloned from
//! GitHub, on what fills `heiko.provider`: type a task to start a run.
//! With no model to run on yet, it opens setup to sign in. With `--demo` it
//! replays the scripted session instead.
//!
//! - `--model <id>`: the model; gpt-6.2-sol by default.
//! - `--prompt <text>`: start a run with this task right away.
//! - `--demo`: the scripted session; `--finished` opens it done.
//! - `--open <screen>`: a screen of the demo, by its name in
//!   `heiko_demo::SCREENS`: run, plugins, constitution, pr-opened,
//!   pair-scan, rules-broken, and so on.
//!   With a sign-in, only `page:<plugin>/<page>[?key=value&...]`, a
//!   plugin's page, such as `page:heiko-mcp/servers?project=` for the MCP
//!   servers outside a project.
//! - `--phone`: the phone layout in a 390×844 frame.
//! - `--frame <w>x<h>`: lay out at exactly that size in the top-left
//!   corner, to compare with the designs.
//! - `--steps <n>`: stop the demo script after its first `n` updates.
//! - `--reduce-motion`: no looping motion, and transitions as plain
//!   fades. `HEIKO_REDUCE_MOTION=1` asks the same (`0` asks for all the
//!   motion), then `"reduce_motion": true` in `interface.json`, then
//!   the desktop's `enable-animations`.
//!
//! Checking and testing Luau plugins is `heiko-plugin`'s (ADR 0053).

use gpui::{
    App,
    AppContext,
    Bounds,
    TitlebarOptions,
    WindowBounds,
    WindowOptions,
    px,
    size,
};
use heiko_demo as demo;
use heiko_ui::{
    accounts::Credentials,
    host::{Host, HostConfig},
};
use heiko_ui_remote::{
    Workspace,
    assets::Assets,
    catalog::Catalog,
    motion::MotionPreference,
    route::Route,
    setup::SetupStep,
    update::HostUpdate,
};

const USAGE: &str = "\
usage: heiko [options]
       heiko serve [options]

subcommands:
  serve                 run heiko headlessly as a remote server (no display required)

options:
  -h, --help            show this help message and exit
  -V, --version         print version and exit
  --model <id>          default model id
  --prompt <text>       start a run with this prompt on launch
  --demo                replay the scripted demo session
  --finished            open the demo session already finished
  --open <screen>       open a demo screen or page:<plugin>/<page>
  --phone               preview the phone layout in a 390x844 frame
  --frame <w>x<h>       lay out at exact pixel dimensions (top-left)
  --steps <n>           stop the demo script after n updates
  --stress <n>          play demo stress workload for n rounds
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

enum CliOutcome {
    Run(Args),
    Serve(ServeArgs),
    ServeHelp,
    Help,
    Version,
}

#[derive(Debug, Default, PartialEq)]
struct ServeArgs {
    listen: Option<(String, u16)>,
    model: Option<String>,
    pair: bool,
    devices: bool,
}

#[derive(Debug, Default, PartialEq)]
struct Args {
    demo: bool,
    finished: bool,
    phone: bool,
    open: Option<String>,
    prompt: Option<String>,
    frame: Option<(f32, f32)>,
    steps: Option<usize>,
    /// The demo plays `demo::stress` of this many rounds instead of its
    /// script.
    stress: Option<usize>,
    /// `None` takes gpt-6.2-sol.
    model: Option<String>,
    reduce_motion: bool,
}

/// `host`, with notices for what needs the person while heiko is in the
/// background, given to what fills its `heiko.notify` slot
/// ([`heiko_ui::notify::follow`]), and when a turn leaves conflicts on a
/// main chat ([`heiko_ui::notify::conflicts_on_main`]).
fn with_notices(
    host: Host,
    workspace: &gpui::Entity<Workspace>,
    window: gpui::AnyWindowHandle,
    cx: &mut gpui::App,
) -> Host {
    heiko_ui::notify::follow(workspace, window, host.slots(), cx);
    host.on_conflicts_on_main(std::sync::Arc::new(
        heiko_ui::notify::conflicts_on_main,
    ))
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
            "--finished" => parsed.finished = true,
            "--phone" => parsed.phone = true,
            "--reduce-motion" => parsed.reduce_motion = true,
            "--open" => parsed.open = Some(next("--open", &mut i)?),
            "--prompt" => parsed.prompt = Some(next("--prompt", &mut i)?),
            "--model" => parsed.model = Some(next("--model", &mut i)?),
            "--frame" => {
                let val = next("--frame", &mut i)?;
                parsed.frame = Some(parse_frame(&val)?);
            }
            "--steps" => {
                let val = next("--steps", &mut i)?;
                let n = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --steps '{val}'"))?;
                parsed.steps = Some(n);
            }
            "--stress" => {
                let val = next("--stress", &mut i)?;
                let n = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --stress '{val}'"))?;
                parsed.stress = Some(n);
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

/// Installs a panic hook that appends crash details to `data_dir/crash.log`
/// (owner-only) in addition to printing to stderr.
fn install_panic_hook(data_dir: std::path::PathBuf) {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write as _;
        if heiko_ai::files::create_private_dir(&data_dir).is_ok() {
            let log_path = data_dir.join("crash.log");
            let mut opts = std::fs::OpenOptions::new();
            opts.create(true).append(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
            if let Ok(mut file) = opts.open(&log_path) {
                let secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                let location = info
                    .location()
                    .map(|l| {
                        format!("{}:{}:{}", l.file(), l.line(), l.column())
                    })
                    .unwrap_or_else(|| "<unknown>".into());
                let payload = info
                    .payload()
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| {
                        info.payload()
                            .downcast_ref::<String>()
                            .map(String::as_str)
                    })
                    .unwrap_or("<non-string panic payload>");
                let bt = std::backtrace::Backtrace::capture();
                let _ = writeln!(
                    file,
                    "[{secs}] heiko {} panic at {location}: {payload}\n{bt}\n",
                    env!("CARGO_PKG_VERSION")
                );
            }
        }
        default(info);
    }));
}

/// Acquires an exclusive non-blocking lock on `data_dir/heiko.lock` so two
/// live desktop instances cannot race on SQLite, `projects.json`, or `crdt.cbor`.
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
    install_panic_hook(data_dir.clone());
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

    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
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

    let data_dir = match HostConfig::try_data_dir() {
        Ok(dir) => dir,
        Err(error) if args.demo => {
            eprintln!("heiko: warning: {error}");
            HostConfig::data_dir()
        }
        Err(error) => {
            eprintln!("heiko: {error}");
            std::process::exit(1);
        }
    };
    install_panic_hook(data_dir.clone());

    let credentials = match Credentials::try_default_dir() {
        Ok(creds) => creds,
        Err(error) if args.demo => {
            eprintln!("heiko: warning: {error}");
            Credentials::default_dir()
        }
        Err(error) => {
            eprintln!("heiko: {error}");
            std::process::exit(1);
        }
    };
    if !args.demo {
        let _ = heiko_ai::files::create_private_dir(&credentials.dir);
    }

    // Hold an exclusive single-instance lock in live mode (skipped for demo
    // and fixed-frame screenshot captures so headless scripts never clash).
    let _instance_lock = if !args.demo && args.frame.is_none() {
        match acquire_instance_lock(&data_dir) {
            Ok(lock) => Some(lock),
            Err(error) => {
                eprintln!("heiko: {error}");
                std::process::exit(1);
            }
        }
    } else {
        None
    };

    // Every plugin's host half, the Luau ones included (ADR 0030).
    heiko::install();
    // A plugin's tests, run as it is installed, take half the cores: the
    // window and its runs keep the rest.
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    heiko_luau_plugins_host::pool::set_jobs((cores / 2).max(1));
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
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
    // The host starts signed out or in: what fills `heiko.provider` says
    // whether there is a model to run on, and setup opens when there is
    // none (ADR 0045).
    let host = (!args.demo).then(|| {
        // Without heiko's own plugins there are no agents, and the window
        // says why (ADR 0051).
        heiko::load_built_in_plugins()?;
        Host::new(config)
    });

    gpui_platform::application().with_assets(Assets).run(
        move |cx: &mut App| {
            heiko_ui_remote::init(cx);
            let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Heiko".into()),
                    ..Default::default()
                }),
                window_min_size: Some(size(px(360.), px(560.))),
                app_id: Some("heiko-ui".into()),
                ..Default::default()
            };
            let name = "heiko";
            let live = match &host {
                Some(Ok((host, _))) => Some(host.catalog_now()),
                Some(Err(_)) => Some(Catalog::default()),
                None => None,
            };
            let opened = cx.open_window(options, |window, cx| {
                cx.new(|cx| match live {
                    Some(catalog) => {
                        let mut workspace = Workspace::new(
                            name,
                            Vec::new(),
                            catalog,
                            window,
                            cx,
                        );
                        workspace.set_phone_preview(args.phone, cx);
                        workspace.set_frame(args.frame, cx);
                        workspace
                    }
                    None => demo_workspace(&args, window, cx),
                })
            });
            let Ok((workspace, window)) = opened.and_then(|window| {
                Ok((window.entity(cx)?, gpui::AnyWindowHandle::from(window)))
            }) else {
                eprintln!("heiko: could not open a window");
                cx.quit();
                return;
            };
            workspace.update(cx, |ws, cx| {
                ws.use_interface_settings(
                    HostConfig::default_interface_settings(),
                    cx,
                )
            });
            follow_motion_preference(&workspace, args.reduce_motion, cx);
            // `HEIKO_PERF=<file>`: this thread beats, a thread watches
            // the beats, and the file gets where the time went.
            let measured = heiko_perf::asked();
            if let Some(path) = measured.clone() {
                heiko_perf::watch(path);
                cx.spawn(async move |cx| {
                    loop {
                        cx.background_executor()
                            .timer(heiko_perf::BEAT_EVERY)
                            .await;
                        heiko_perf::beat();
                    }
                })
                .detach();
            }
            match host {
                Some(Ok((host, events))) => {
                    if measured.is_some() {
                        host.measure_lag();
                    }
                    let signed_in = host.signed_in();
                    with_notices(host, &workspace, window, cx)
                        .attach(&workspace, events, cx);
                    // Signed in, it opens on Home: a new run's composer.
                    if !signed_in {
                        // No model yet: set one up.
                        workspace.update(cx, |ws, cx| {
                            ws.start_setup(SetupStep::Welcome, cx)
                        });
                    }
                    if let Some(prompt) = args.prompt.clone() {
                        workspace
                            .update(cx, |ws, cx| ws.submit_prompt(prompt, cx));
                    }
                    if let Some(name) = args.open.as_deref() {
                        if let Some(route) = plugin_page(name) {
                            workspace
                                .update(cx, |ws, cx| ws.navigate(route, cx));
                        } else {
                            eprintln!(
                                "heiko: --open {name} is only available with \
                                 --demo (use page:<plugin>/<page> for a live \
                                 plugin page)"
                            );
                        }
                    }
                }
                Some(Err(error)) => {
                    eprintln!("heiko: cannot start agents: {error:#}");
                    workspace.update(cx, |ws, cx| {
                        ws.apply(
                            HostUpdate::alert(
                                "heiko cannot start agents",
                                format!("{error:#}"),
                            ),
                            cx,
                        )
                    });
                }
                // The demo: answer the way a host would.
                None => {
                    let host = demo::start(&workspace, cx);
                    // After the host, so what the screen asks for on
                    // opening is answered.
                    if let Some(name) = args.open.as_deref() {
                        workspace.update(cx, |ws, cx| {
                            if !demo::open(name, ws, &host, cx) {
                                eprintln!(
                                    "heiko: the demo has no screen {name}"
                                );
                            }
                        });
                    }
                }
            }
            cx.activate(true);
        },
    );
}

/// The plugin page `--open page:<plugin>/<page>[?key=value&...]` names,
/// such as `page:heiko-mcp/servers?project=`.
fn plugin_page(open: &str) -> Option<Route> {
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

/// Reduces motion when asked: at once from the flag, the environment or
/// the saved setting, and otherwise when the desktop answers whether it
/// animates.
fn follow_motion_preference(
    workspace: &gpui::Entity<Workspace>,
    flag: bool,
    cx: &mut App,
) {
    let mut preference = MotionPreference::from_startup(
        flag,
        &HostConfig::default_interface_settings(),
    );
    workspace
        .update(cx, |ws, cx| ws.set_reduce_motion(preference.reduce(), cx));
    if preference.stated().is_some() {
        return;
    }
    let workspace = workspace.downgrade();
    cx.spawn(async move |cx| {
        let asking = cx.background_spawn(desktop_animations());
        preference.desktop_animations = asking.await;
        let reduce = preference.reduce();
        let _ = workspace.update(cx, |ws, cx| ws.set_reduce_motion(reduce, cx));
    })
    .detach();
}

fn demo_workspace(
    args: &Args,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<Workspace>,
) -> Workspace {
    let mut runs = vec![demo::retry_after()];
    runs.extend(demo::history());
    // Under stress: a second run that plays beside the first, and one
    // that already holds ten times as much, to open cold.
    if let Some(rounds) = args.stress {
        runs.push(demo::stress_run(STRESS_BESIDE));
        let mut long = demo::stress_run(STRESS_LONG);
        for (_, update) in demo::stress_for(long.id.clone(), rounds * 10) {
            long.update(update);
        }
        runs.push(long);
    }
    let mut workspace =
        Workspace::new("heiko-agent", runs, demo::catalog(), window, cx);
    workspace.set_phone_preview(args.phone, cx);
    workspace.set_frame(args.frame, cx);
    // The demo opens on its run, at work; `--open home` shows Home. A
    // phone opens on its list of runs.
    let phone = args.phone || args.frame.is_some_and(|(width, _)| width < 720.);
    if !phone {
        workspace.navigate(Route::Run(demo::run_id()), cx);
    }
    if let Some(rounds) = args.stress {
        stress(&mut workspace, rounds, cx);
    } else if let Some(steps) = args.steps {
        for (_, update) in demo::script().into_iter().take(steps) {
            workspace.update_run(&demo::run_id(), update, cx);
        }
    } else if args.finished {
        for (_, update) in demo::script() {
            workspace.update_run(&demo::run_id(), update, cx);
        }
    } else {
        workspace.replay(demo::run_id(), demo::script(), cx);
    }
    workspace
}

/// The stress run that plays beside the demo's own, and the long one
/// that is there from the start.
const STRESS_BESIDE: &str = "stress-beside";
const STRESS_LONG: &str = "stress-long";

/// Plays the stress run in two runs at once, with the big calls of the
/// long run open, and goes from one place to the next every three
/// seconds as a person would: Home, the first run, the long one, where
/// it scrolls back through the chat, then the second.
fn stress(
    workspace: &mut Workspace,
    rounds: usize,
    cx: &mut gpui::Context<Workspace>,
) {
    let beside = demo::stress_run(STRESS_BESIDE).id;
    let long = demo::stress_run(STRESS_LONG).id;
    workspace.replay(demo::run_id(), demo::stress(rounds), cx);
    workspace.replay(
        beside.clone(),
        demo::stress_for(beside.clone(), rounds),
        cx,
    );
    for round in (0..rounds * 10).filter(|round| demo::stress_is_big(*round)) {
        for call in demo::stress_calls(round) {
            workspace.toggle_card(&long, &call, cx);
        }
    }
    cx.spawn(async move |this, cx| {
        let places = [
            ("inbox", Route::inbox()),
            ("run", Route::Run(demo::run_id())),
            ("long run", Route::Run(long)),
            ("run beside", Route::Run(beside)),
        ];
        for (name, route) in places.into_iter().cycle() {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(3))
                .await;
            let went = this.update(cx, |ws, cx| {
                let _span = heiko_perf::span("navigate", name);
                ws.navigate(route, cx)
            });
            if went.is_err() {
                return;
            }
            // In the long run, back through what was said: each part is
            // laid out as it comes into view, the open calls too.
            if name != "long run" {
                continue;
            }
            for _ in 0..40 {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(60))
                    .await;
                let scrolled = this.update(cx, |ws, cx| {
                    let _span = heiko_perf::span("scroll", "long run");
                    ws.scroll_chat(px(-900.), cx)
                });
                if scrolled.is_err() {
                    return;
                }
            }
        }
    })
    .detach();
}

/// Whether the desktop animates, from GNOME's `enable-animations`
/// through the XDG settings portal; `None` without a portal or the key.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
pub async fn desktop_animations() -> Option<bool> {
    let settings = ashpd::desktop::settings::Settings::new().await.ok()?;
    settings
        .read::<bool>("org.gnome.desktop.interface", "enable-animations")
        .await
        .ok()
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
pub async fn desktop_animations() -> Option<bool> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vec(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn cli_help_and_version_and_validation() {
        assert!(matches!(
            parse_args(&vec(&["--help"])),
            Ok(CliOutcome::Help)
        ));
        assert!(matches!(parse_args(&vec(&["-h"])), Ok(CliOutcome::Help)));
        assert!(matches!(
            parse_args(&vec(&["--version"])),
            Ok(CliOutcome::Version)
        ));
        assert!(matches!(parse_args(&vec(&["-V"])), Ok(CliOutcome::Version)));

        let Ok(CliOutcome::Run(parsed)) = parse_args(&vec(&[
            "--demo",
            "--frame",
            "800x600",
            "--steps",
            "12",
            "--reduce-motion",
        ])) else {
            panic!("expected valid CLI run args");
        };
        assert!(parsed.demo);
        assert_eq!(parsed.frame, Some((800.0, 600.0)));
        assert_eq!(parsed.steps, Some(12));
        assert!(parsed.reduce_motion);

        assert!(parse_args(&vec(&["--bogus"])).is_err());
        assert!(parse_args(&vec(&["--frame", "not-a-size"])).is_err());
        assert!(parse_args(&vec(&["--frame", "0x600"])).is_err());
        assert!(parse_args(&vec(&["--steps", "abc"])).is_err());
        assert!(parse_args(&vec(&["--model"])).is_err());
    }

    #[test]
    fn instance_lock_prevents_second_concurrent_instance() {
        let dir = std::env::temp_dir()
            .join(format!("heiko-lock-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = acquire_instance_lock(&dir).expect("first lock succeeds");
        let second = acquire_instance_lock(&dir);
        assert!(second.is_err(), "second lock must fail while first is held");
        assert!(second.unwrap_err().contains("already running"));
        drop(first);
        let third =
            acquire_instance_lock(&dir).expect("lock succeeds after release");
        drop(third);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
