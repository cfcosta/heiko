//! `heiko-plugin`, a command line for Luau plugins (ADR 0053): it loads,
//! checks and tests packages with no window and no Rust.
//!
//! - `heiko-plugin new <name> [--in <dir>]`: writes a package that loads
//!   and passes its tests; `--built-in` writes one of heiko's own into the
//!   checkout's `plugins/` and lists it in `built-in.toml`.
//! - `heiko-plugin install <folder>`: tests the package, then commits it to
//!   the person's plugins repository. The running registry resolves live
//!   providers and applies the approvals from the Plugins page.
//! - `heiko-plugin check [<folder>...]`: loads each as starting does and
//!   says what it declares and what it reaches.
//! - `heiko-plugin test [<folder>...]`: runs each package's tests, printing
//!   a tree: a line per package, and under one that fails a branch per
//!   test, or under every one with `--verbose`; then each failure in full
//!   and a summary. In a terminal it is coloured and the package going on
//!   is drawn as it runs (see [`tree`]).
//!   `--filter <text>` keeps the tests with `text` in their file or name;
//!   `--bless` writes the fixtures the tests make into `fixtures/`, and
//!   removes those none makes; `--watch` runs them again each time a
//!   package changes. Packages and their tests run at once, on every
//!   core or `--jobs <n>`, the longest first by what each took the last
//!   time, which it keeps in heiko's cache folder.
//!
//! With no folder, either takes the folder it is run in when that holds a
//! `heiko.toml`, else every plugin heiko comes with. `--json` prints what it
//! found as one JSON value. It exits 0 when all is well, 1 when a test
//! fails or a package does not load, and 2 when it was asked wrongly.

#![allow(
    clippy::disallowed_methods,
    reason = "a command line is a synchronous entry point (ADR 0028)"
)]

mod tree;

use std::{path::PathBuf, process::ExitCode, time::Duration};

use heiko_luau_plugins_host::{
    built_in,
    packages::{self, Fixtures, Package},
    runtime::TestOptions,
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

mod packaged_root;
mod pin_client;
mod preview;
mod sdk_examples;
mod ui_starter;

use heiko_demo::screen_harness::{
    ScreenPlatform,
    ScreenProfile,
    ScreenRoot,
    preview::Connection,
    screen_runner_with,
};

const USAGE: &str = "\
usage: heiko-plugin <command> [<folder>...] [options]

commands:
  new      write a package that passes its tests: heiko-plugin new <name>
  install  test a package, then commit it to your plugins repository
  check    load each package and say what it declares and reaches
  test     run each package's tests
  types    write Luau type declarations or a package role map
  editor   run a Luau language server for one package over stdio
  preview  open a layout with disposable fixture records
  pin-client   resolve a package's public schema lock
  pack-client  pack a self-contained client layout with --out <file.bundle>
  check-root   render the configured packaged Luau root headlessly
  examples     list or print the SDK sources used by the guide

Layouts with required external imports use `pin-client . --provider <provider-folder>`
and `install .` with an approved matching provider.

options:
  -h, --help          show this help message and exit
  -V, --version       print version and exit
  --json              print what was found as one JSON value
  --filter <text>     test: only the tests with <text> in their file or name
  --seed <u64>        test: override the Hegel seed for every property
  --screen-root <native|packaged|file.bundle>
                      test: select and verify the root used for application screens
  --screen-root-matrix <root1,root2,...>
                      test: run the same enumerated suite under each root and compare traces
  --selector-map <file.json>
                      test --screen-root-matrix: explicit semantic selector mappings per root
  --exclude-layout-only
                      test --screen-root-matrix: exclude intentional layout-only checks
  --screen-contribution <id>
                      test: require this contribution in an explicit bundle
  --screen-platform <desktop|phone>
                      test: select desktop fixtures or a registry-free phone session
  --cases <n>         test: override the Hegel case count (1..=1000)
  --reproduce <blob>  test: replay a Hegel blob, preview: replay a preview-reproduce token
  --timeout <secs>    test: override the per-property timeout in seconds
  --allow-no-tests    test: exit 0 even when a filter or replay matches no tests
  --verbose           test: every test, also under packages that pass
  --bless             test: write the fixtures the tests make
  --watch             test: rerun after edits, preview: reload valid edits
  --jobs <n>          test: run n tests at once, else one a core
  --in <dir>          new: the folder to write it in, else the one it is run in
  --built-in          new: one of heiko's own, in the checkout's plugins/
  --ui                new: a client layout with offline fixtures
  --row-editor        new --ui: include the stateful editor and its matching fixtures
  --contribution <id> preview: select a public root or project page
  --fixture <name>    preview: open preview/<name>.json (default: default)
  --viewport <WxH>    preview: window dimensions (default: 1440x900)
  --connection <mode> preview: online, stale, or disconnected
  --headless          preview: print the rendered elements as JSON
  --click <X,Y>       preview --headless: click at window coordinates
  --inspect           preview --headless: report a control and any refusal
  --provider <folder> pin-client: use this provider's public contract (repeatable)
  --update            pin-client: replace an existing schema lock after reporting changes
  --out <path>        types: write declarations to a file or package SDKs to a folder

With no folder: every plugin package (and, for test, every Luau test suite)
under the current folder.";

/// What was asked.
struct Asked {
    command: String,
    folders: Vec<PathBuf>,
    providers: Vec<PathBuf>,
    update: bool,
    json: bool,
    verbose: bool,
    bless: bool,
    watch: bool,
    built_in: bool,
    ui: bool,
    row_editor: bool,
    preview: PreviewOptions,
    within: Option<PathBuf>,
    out: Option<PathBuf>,
    filter: Option<String>,
    seed: Option<u64>,
    cases: Option<u64>,
    reproduce: Option<String>,
    timeout: Option<Duration>,
    allow_no_tests: bool,
    jobs: Option<usize>,
    screen_root: Option<String>,
    screen_root_matrix: Option<String>,
    selector_map: Option<PathBuf>,
    exclude_layout_only: bool,
    screen_contribution: Option<String>,
    screen_platform: Option<ScreenPlatform>,
}

#[derive(Default)]
struct PreviewOptions {
    contribution: Option<String>,
    fixture: Option<String>,
    viewport: Option<(f32, f32)>,
    connection: Option<Connection>,
    headless: bool,
    click: Option<(f32, f32)>,
    inspect: bool,
}

enum Cli {
    Help,
    Version,
    Run(Box<Asked>),
}

fn parse(args: &[String]) -> Result<Cli, String> {
    let mut args = args.iter();
    let command = args.next().ok_or("no command given")?.clone();
    match command.as_str() {
        "-h" | "--help" | "help" => return Ok(Cli::Help),
        "-V" | "--version" => return Ok(Cli::Version),
        _ => {}
    }
    let mut asked = Asked {
        command,
        folders: Vec::new(),
        providers: Vec::new(),
        update: false,
        json: false,
        verbose: false,
        bless: false,
        watch: false,
        built_in: false,
        ui: false,
        row_editor: false,
        preview: PreviewOptions::default(),
        within: None,
        out: None,
        filter: None,
        seed: None,
        cases: None,
        reproduce: None,
        timeout: None,
        allow_no_tests: false,
        jobs: None,
        screen_root: None,
        screen_root_matrix: None,
        selector_map: None,
        exclude_layout_only: false,
        screen_contribution: None,
        screen_platform: None,
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Cli::Help),
            "-V" | "--version" => return Ok(Cli::Version),
            "--json" => asked.json = true,
            "--provider" => {
                asked.providers.push(PathBuf::from(
                    args.next().ok_or("--provider takes a folder")?,
                ));
            }
            "--update" => asked.update = true,
            "--verbose" | "-v" => asked.verbose = true,
            "--bless" => asked.bless = true,
            "--watch" => asked.watch = true,
            "--built-in" => asked.built_in = true,
            "--ui" => asked.ui = true,
            "--row-editor" => asked.row_editor = true,
            "--headless" => asked.preview.headless = true,
            "--inspect" => asked.preview.inspect = true,
            "--contribution" => {
                asked.preview.contribution = Some(
                    args.next()
                        .ok_or(
                            "--contribution takes an ID or a placement and ID",
                        )?
                        .clone(),
                );
            }
            "--fixture" => {
                let fixture = args.next().ok_or("--fixture takes a name")?;
                heiko_luau_plugins_host::scaffold::check_name(fixture, false)?;
                asked.preview.fixture = Some(fixture.clone());
            }
            "--viewport" => {
                let (width, height) = pair(args.next(), 'x')
                    .filter(|(w, h)| (200.0..=4096.0).contains(w) && (200.0..=4096.0).contains(h))
                    .ok_or("--viewport takes a size like 390x844, with sides between 200 and 4096")?;
                asked.preview.viewport = Some((width, height));
            }
            "--connection" => {
                asked.preview.connection =
                    Some(match args.next().map(String::as_str) {
                        Some("online") => Connection::Online,
                        Some("stale") => Connection::Stale,
                        Some("disconnected") => Connection::Disconnected,
                        _ => return Err(
                            "--connection takes online, stale, or disconnected"
                                .to_owned(),
                        ),
                    });
            }
            "--click" => {
                asked.preview.click = Some(
                    pair(args.next(), ',')
                        .filter(|(x, y)| *x >= 0.0 && *y >= 0.0)
                        .ok_or(
                            "--click takes nonnegative coordinates like 80,120",
                        )?,
                );
            }
            "--allow-no-tests" => asked.allow_no_tests = true,
            "--in" => {
                asked.within = Some(PathBuf::from(
                    args.next().ok_or("--in takes a folder")?,
                ));
            }
            "--out" => {
                asked.out = Some(PathBuf::from(
                    args.next().ok_or("--out takes a file path")?,
                ));
            }
            "--filter" => {
                asked.filter =
                    Some(args.next().ok_or("--filter takes a text")?.clone());
            }
            "--screen-root" => {
                asked.screen_root = Some(args.next().ok_or("--screen-root takes native, packaged, or a bundle file")?.clone());
            }
            "--screen-root-matrix" => {
                asked.screen_root_matrix = Some(
                    args.next()
                        .ok_or("--screen-root-matrix takes comma-separated roots like native,packaged")?
                        .clone(),
                );
            }
            "--selector-map" => {
                asked.selector_map = Some(PathBuf::from(
                    args.next()
                        .ok_or("--selector-map takes a JSON file path")?,
                ));
            }
            "--exclude-layout-only" => asked.exclude_layout_only = true,
            "--screen-contribution" => {
                asked.screen_contribution = Some(
                    args.next()
                        .filter(|id| !id.is_empty())
                        .ok_or("--screen-contribution takes an ID")?
                        .clone(),
                );
            }
            "--screen-platform" => {
                asked.screen_platform =
                    Some(match args.next().map(String::as_str) {
                        Some("desktop") => ScreenPlatform::Desktop,
                        Some("phone") => ScreenPlatform::Phone,
                        _ => {
                            return Err(
                                "--screen-platform takes desktop or phone"
                                    .into(),
                            );
                        }
                    });
            }
            "--seed" => {
                let seed = args
                    .next()
                    .and_then(|n| n.parse::<u64>().ok())
                    .ok_or("--seed takes an unsigned integer")?;
                asked.seed = Some(seed);
            }
            "--cases" => {
                let cases = args
                    .next()
                    .and_then(|n| n.parse::<u64>().ok())
                    .filter(|n| *n > 0)
                    .ok_or("--cases takes a number of cases, at least 1")?;
                asked.cases = Some(cases);
            }
            "--reproduce" => {
                asked.reproduce = Some(
                    args.next()
                        .ok_or("--reproduce takes a Hegel blob")?
                        .clone(),
                );
            }
            "--timeout" => {
                let secs = args
                    .next()
                    .and_then(|n| n.parse::<u64>().ok())
                    .filter(|n| *n > 0)
                    .ok_or("--timeout takes a number of seconds, at least 1")?;
                asked.timeout = Some(Duration::from_secs(secs));
            }
            "--jobs" => {
                let jobs = args
                    .next()
                    .and_then(|n| n.parse::<usize>().ok())
                    .filter(|n| *n > 0)
                    .ok_or("--jobs takes a number of tests, at least 1")?;
                asked.jobs = Some(jobs);
            }
            flag if flag.starts_with('-') => {
                return Err(format!("{flag} is not an option"));
            }
            folder => asked.folders.push(PathBuf::from(folder)),
        }
    }
    if asked.bless && asked.filter.is_some() {
        return Err("--bless cannot be used with --filter".to_owned());
    }
    if asked.row_editor && !asked.ui {
        return Err("--row-editor requires new with --ui".to_owned());
    }
    if asked.ui && (asked.command != "new" || asked.built_in) {
        return Err(
            "--ui is only available for new without --built-in".to_owned()
        );
    }
    if asked.command != "test"
        && (asked.screen_root.is_some()
            || asked.screen_root_matrix.is_some()
            || asked.selector_map.is_some()
            || asked.exclude_layout_only
            || asked.screen_contribution.is_some()
            || asked.screen_platform.is_some())
    {
        return Err("screen options require the test command".to_owned());
    }
    if asked.screen_root_matrix.is_some() && asked.screen_root.is_some() {
        return Err(
            "--screen-root-matrix cannot be combined with --screen-root"
                .to_owned(),
        );
    }
    if asked.screen_root_matrix.is_some() && (asked.bless || asked.watch) {
        return Err(
            "--screen-root-matrix cannot be combined with --bless or --watch"
                .to_owned(),
        );
    }
    if (asked.selector_map.is_some() || asked.exclude_layout_only)
        && asked.screen_root_matrix.is_none()
    {
        return Err(
            "--selector-map and --exclude-layout-only require --screen-root-matrix"
                .to_owned(),
        );
    }
    let has_explicit_bundle = asked
        .screen_root
        .as_deref()
        .is_some_and(|root| !matches!(root, "native" | "packaged"))
        || asked.screen_root_matrix.as_deref().is_some_and(|list| {
            list.split(',').map(str::trim).any(|root| {
                !root.is_empty() && !matches!(root, "native" | "packaged")
            })
        });
    if asked.screen_contribution.is_some() && !has_explicit_bundle {
        return Err("--screen-contribution requires an explicit screen bundle"
            .to_owned());
    }
    if asked.command != "pin-client"
        && (!asked.providers.is_empty() || asked.update)
    {
        return Err("--provider and --update require pin-client".to_owned());
    }
    let preview = &asked.preview;
    if asked.command == "preview" {
        if preview.click.is_some() && !preview.headless {
            return Err("--click requires --headless".to_owned());
        }
        if preview.inspect && !preview.headless && asked.reproduce.is_none() {
            return Err(
                "--inspect requires --headless or --reproduce".to_owned()
            );
        }
    } else if preview.contribution.is_some()
        || preview.fixture.is_some()
        || preview.viewport.is_some()
        || preview.connection.is_some()
        || preview.headless
        || preview.click.is_some()
        || preview.inspect
    {
        return Err("preview options require the preview command".to_owned());
    }
    Ok(Cli::Run(Box::new(asked)))
}

fn pair(value: Option<&String>, separator: char) -> Option<(f32, f32)> {
    let (first, second) = value?.split_once(separator)?;
    let (first, second): (f32, f32) =
        (first.parse().ok()?, second.parse().ok()?);
    (first.is_finite() && second.is_finite()).then_some((first, second))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let asked = match parse(&args) {
        Ok(Cli::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Ok(Cli::Version) => {
            println!("heiko-plugin {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Ok(Cli::Run(asked)) => asked,
        Err(error) => return asked_wrongly(&error),
    };
    if !matches!(
        asked.command.as_str(),
        "new"
            | "install"
            | "check"
            | "test"
            | "types"
            | "editor"
            | "preview"
            | "pin-client"
            | "pack-client"
            | "check-root"
            | "examples"
    ) {
        return asked_wrongly(&format!("{} is not a command", asked.command));
    }
    if asked.command == "examples" {
        let name = match asked.folders.as_slice() {
            [] => None,
            [name] => name.to_str(),
            _ => {
                return asked_wrongly(
                    "examples takes at most one example name",
                );
            }
        };
        return match sdk_examples::show(name) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => asked_wrongly(&error),
        };
    }
    if asked.command == "editor" {
        let [folder] = asked.folders.as_slice() else {
            return asked_wrongly("editor takes one package folder");
        };
        return match heiko_plugin::client_editor::lsp::run(folder) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("heiko-plugin: {error}");
                ExitCode::FAILURE
            }
        };
    }
    if asked.command == "pin-client" {
        let [folder] = asked.folders.as_slice() else {
            return asked_wrongly("pin-client takes one package folder");
        };
        return match pin_client::run(
            folder,
            &asked.providers,
            asked.update,
            asked.json,
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("heiko-plugin: {error}");
                ExitCode::FAILURE
            }
        };
    }
    if matches!(asked.command.as_str(), "pack-client" | "check-root") {
        let result = match (
            asked.command.as_str(),
            asked.folders.as_slice(),
            asked.out.as_deref(),
        ) {
            ("pack-client", [folder], Some(out))
                if out
                    .extension()
                    .is_some_and(|extension| extension == "bundle") =>
            {
                packaged_root::pack(folder, out)
            }
            ("check-root", [], None) => packaged_root::check()
                .map(|digest| println!("Rendered packaged Luau root {digest}")),
            ("pack-client", _, _) => {
                return asked_wrongly(
                    "pack-client takes one package folder and --out <file.bundle>",
                );
            }
            _ => return asked_wrongly("check-root takes no paths"),
        };
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("heiko-plugin: {error}");
                ExitCode::FAILURE
            }
        };
    }
    if asked.command == "preview" {
        let [folder] = asked.folders.as_slice() else {
            return asked_wrongly("preview takes one package folder");
        };
        let result = match asked.reproduce.as_deref() {
            Some(replay) => preview::replay(folder, replay, asked.json),
            None => preview::open(folder, asked.preview, asked.watch),
        };
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("heiko-plugin: {error}");
                ExitCode::FAILURE
            }
        };
    }
    if asked.command == "types" {
        let result = match asked.folders.as_slice() {
            [] => write_types(asked.out.as_deref()),
            [folder] => {
                let default = folder.join(".heiko");
                let out = asked.out.as_deref().unwrap_or(&default);
                heiko_plugin::client_editor::Project::read(folder)
                    .and_then(|project| project.write(out))
                    .map(|()| {
                        println!("wrote package SDKs to {}", out.display())
                    })
                    .map_err(|error| error.to_string())
            }
            _ => {
                return asked_wrongly("types takes at most one package folder");
            }
        };
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("heiko-plugin: {error}");
                ExitCode::FAILURE
            }
        };
    }
    if let Some(jobs) = asked.jobs {
        heiko_luau_plugins_host::pool::set_jobs(jobs);
    }
    heiko_luau_plugins_host::pool::set_timings(timings::read());
    let here = std::env::current_dir().unwrap_or_default();
    let runtime = match built_in::runtime() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("heiko-plugin: {error}");
            return ExitCode::FAILURE;
        }
    };
    let all = match asked.command.as_str() {
        "install" => match asked.folders.as_slice() {
            [folder] => runtime.block_on(install(&asked, folder)),
            _ => return asked_wrongly("install takes the package's folder"),
        },
        "new" => match new(&asked, &here) {
            Ok(folder) => runtime.block_on(async {
                let chosen =
                    || packages::chosen(std::slice::from_ref(&folder), &here);
                if asked.ui {
                    match chosen() {
                        Ok(made) => {
                            if !check(&asked, made).await {
                                return false;
                            }
                        }
                        Err(error) => return fail(&error),
                    }
                }
                match chosen() {
                    Ok(made) => test(&asked, made).await,
                    Err(error) => fail(&error),
                }
            }),
            Err(Wrong::Asked(error)) => return asked_wrongly(&error),
            Err(Wrong::Failed(error)) => fail(&error),
        },
        command => loop {
            let loaded = if command == "test" {
                packages::chosen_for_test(&asked.folders, &here)
            } else {
                packages::chosen(&asked.folders, &here)
            };
            let packages = match loaded {
                Ok(packages) => packages,
                // Watching, a package half-saved is waited out.
                Err(error) if asked.watch && command == "test" => {
                    fail(&error);
                    wait_for_change(&[], &asked.folders, &here);
                    continue;
                }
                Err(error) => break fail(&error),
            };
            let digests = digests(&packages);
            let all = runtime.block_on(async {
                if command == "check" {
                    check(&asked, packages).await
                } else {
                    test(&asked, packages).await
                }
            });
            if !(asked.watch && command == "test") {
                break all;
            }
            wait_for_change(&digests, &asked.folders, &here);
        },
    };
    if all {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// `install`: whether the package passed and is committed.
async fn install(asked: &Asked, folder: &std::path::Path) -> bool {
    let vcs = heiko_vcs::JjVcs {
        identity: heiko_vcs::Identity::default(),
    };
    let options = TestOptions {
        screen_runner: Some(heiko_demo::screen_harness::screen_runner()),
        ..TestOptions::default()
    };
    let read = folder.to_owned();
    let prepared = match tokio::task::spawn_blocking(move || {
        let prepared = packages::prepare_install(&read)?;
        let diagnostics = if prepared.files().manifest.client.is_some() {
            heiko_plugin::client_check::check(
                prepared.folder(),
                prepared.files(),
            )
        } else {
            Vec::new()
        };
        Ok::<_, String>((prepared, diagnostics))
    })
    .await
    {
        Ok(Ok((prepared, diagnostics))) if diagnostics.is_empty() => prepared,
        Ok(Ok((prepared, diagnostics))) => {
            if asked.json {
                println!(
                    "{}",
                    json!({
                        "name": prepared.files().manifest.name,
                        "error": "strict client check failed",
                        "diagnostics": diagnostics,
                    })
                );
            } else {
                for diagnostic in diagnostics {
                    eprintln!("{diagnostic}");
                }
            }
            return false;
        }
        Ok(Err(error)) => return fail(&error),
        Err(error) => return fail(&error.to_string()),
    };
    let has_client = prepared.files().manifest.client.is_some();
    match packages::install_prepared(
        prepared,
        &packages::data_dir(),
        &vcs,
        &options,
    )
    .await
    {
        Ok(installed) => {
            if asked.json {
                println!("{}", json!(installed));
            } else {
                println!(
                    "installed {} {} in {} at {} after package checks",
                    installed.name,
                    installed.version,
                    installed.repository.display(),
                    &installed.commit[..installed.commit.len().min(12)]
                );
                if has_client {
                    println!(
                        "Heiko resolves required services when the running registry loads the package. \
                         In Plugins on the computer, enable and approve each matching provider, then approve this package's access."
                    );
                } else {
                    println!(
                        "Review what the package reaches on Heiko's Plugins page to activate it."
                    );
                }
            }
            true
        }
        Err(error) => fail(&error),
    }
}

fn fail(error: &str) -> bool {
    eprintln!("heiko-plugin: {error}");
    false
}

/// `types`: prints `heiko.d.luau` to stdout or writes it to `out`.
fn write_types(out: Option<&std::path::Path>) -> Result<(), String> {
    let text = heiko_luau_plugins::HEIKO_TYPES;
    match out {
        Some(path) => {
            if let Some(parent) = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                std::fs::create_dir_all(parent).map_err(|error| {
                    format!("{}: {error}", parent.display())
                })?;
            }
            std::fs::write(path, text)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            println!("wrote {}", path.display());
            Ok(())
        }
        None => {
            print!("{text}");
            Ok(())
        }
    }
}

/// How `new` went wrong: asked wrongly, or failed doing it.
enum Wrong {
    Asked(String),
    Failed(String),
}

/// `new`: writes the package the arguments name, and says where.
fn new(asked: &Asked, here: &std::path::Path) -> Result<PathBuf, Wrong> {
    use heiko_luau_plugins_host::scaffold;
    let [name] = asked.folders.as_slice() else {
        return Err(Wrong::Asked("new takes the package's name".into()));
    };
    let name = name.to_string_lossy();
    scaffold::check_name(&name, asked.built_in).map_err(Wrong::Asked)?;
    let dir = if asked.built_in {
        scaffold::checkout_plugins(here).map_err(Wrong::Failed)?
    } else {
        asked.within.clone().unwrap_or_else(|| here.to_owned())
    };
    let folder = if asked.ui {
        let template = if asked.row_editor {
            ui_starter::Template::RowEditor
        } else {
            ui_starter::Template::Checklist
        };
        ui_starter::write(&dir, &name, template)
    } else {
        scaffold::write(&dir, &name)
    }
    .map_err(Wrong::Failed)?;
    if asked.built_in {
        scaffold::list(&dir, &name).map_err(Wrong::Failed)?;
    }
    println!("wrote {}", folder.display());
    Ok(folder)
}

/// Each package's digest, which any change to its files changes.
fn digests(packages: &[Package]) -> Vec<String> {
    packages
        .iter()
        .map(|package| package.files.digest())
        .collect()
}

/// Waits until the packages' digests are no longer `digests`, checking
/// twice a second.
fn wait_for_change(
    digests: &[String],
    folders: &[PathBuf],
    here: &std::path::Path,
) {
    println!("-- waiting for a change (Ctrl-C stops)");
    while digests == chosen_digests(folders, here).as_slice() {
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

/// [`digests`] of the packages as they are now; none when they cannot be
/// read, which is a change too.
fn chosen_digests(folders: &[PathBuf], here: &std::path::Path) -> Vec<String> {
    packages::chosen_for_test(folders, here)
        .map(|packages| digests(&packages))
        .unwrap_or_default()
}

fn asked_wrongly(error: &str) -> ExitCode {
    eprintln!("heiko-plugin: {error}\n\n{USAGE}");
    ExitCode::from(2)
}

/// `check`: whether every package loads.
async fn check(asked: &Asked, packages: Vec<Package>) -> bool {
    let mut all = true;
    let mut found = Vec::new();
    for Package { folder, files } in packages {
        let name = files.manifest.name.clone();
        let files = if files.manifest.client.is_some() {
            let checked = tokio::task::spawn_blocking(move || {
                use heiko_plugin::client_check;

                let mut diagnostics = client_check::check(&folder, &files);
                if diagnostics.is_empty() {
                    diagnostics.extend(client_check::layout_descriptor(
                        &folder, &files,
                    ));
                }
                (files, diagnostics)
            })
            .await;
            let (files, diagnostics) = match checked {
                Ok(checked) => checked,
                Err(_) => {
                    all = false;
                    let message = "strict client check could not finish";
                    if !asked.json {
                        eprintln!("{name}: {message}");
                    }
                    found.push(json!({ "name": name, "error": message }));
                    continue;
                }
            };
            if !diagnostics.is_empty() {
                all = false;
                if !asked.json {
                    for diagnostic in &diagnostics {
                        eprintln!("{diagnostic}");
                    }
                }
                found.push(json!({
                    "name": name,
                    "error": "strict client check failed",
                    "diagnostics": diagnostics,
                }));
                continue;
            }
            files
        } else {
            files
        };
        match packages::summary(files).await {
            Ok(summary) => {
                if !asked.json {
                    print_summary(&summary);
                }
                found.push(json!(summary));
            }
            Err(error) => {
                all = false;
                if !asked.json {
                    eprintln!("{error}");
                }
                found.push(json!({ "name": name, "error": error }));
            }
        }
    }
    if asked.json {
        println!("{}", json!(found));
    }
    all
}

fn print_summary(summary: &packages::Summary) {
    let declaration = &summary.declaration;
    println!(
        "{} {} ({})",
        summary.name,
        summary.version,
        &summary.digest[..summary.digest.len().min(12)]
    );
    if summary.role == packages::Role::Layout {
        println!("  client-only layout");
        return;
    }
    let tools: Vec<&str> = declaration
        .tools
        .iter()
        .map(|tool| tool.name.as_str())
        .collect();
    let commands: Vec<&str> = declaration
        .commands
        .iter()
        .map(|command| command.name.as_str())
        .collect();
    let jobs: Vec<&str> = declaration
        .jobs
        .iter()
        .map(|job| job.name.as_str())
        .collect();
    for (label, items) in [
        ("tools", tools),
        (
            "hooks",
            summary.hooks().iter().map(String::as_str).collect(),
        ),
        (
            "actions",
            declaration.actions.iter().map(String::as_str).collect(),
        ),
        ("commands", commands),
        ("jobs", jobs),
        (
            "pages",
            declaration.pages.iter().map(String::as_str).collect(),
        ),
        (
            "fills",
            declaration.fills.iter().map(String::as_str).collect(),
        ),
    ] {
        if !items.is_empty() {
            println!("  {label}: {}", items.join(", "));
        }
    }
    if summary.reaches.is_empty() {
        println!("  reaches nothing past its own state");
    } else {
        println!("  reaches: {}", summary.reaches.join("; "));
    }
}

fn screen_profile(asked: &Asked) -> Result<ScreenProfile, String> {
    use heiko_ui_rune::shell::packaged_root;

    let root = match asked.screen_root.as_deref() {
        None => ScreenRoot::Automatic,
        Some("native") => ScreenRoot::Native,
        Some("packaged") => ScreenRoot::Packaged(packaged_root::read()?),
        Some(path) => ScreenRoot::Archive {
            verified: packaged_root::read_archive(std::path::Path::new(path))
                .map_err(|error| {
                format!("could not verify screen bundle {path:?}: {error}")
            })?,
            contribution: heiko_ui_client::ContributionId::new(
                asked.screen_contribution.as_deref().unwrap_or("window"),
            ),
        },
    };
    Ok(ScreenProfile {
        root,
        platform: asked.screen_platform.unwrap_or_default(),
    })
}

/// `test`: whether every package loads and passes.
async fn test(asked: &Asked, packages: Vec<Package>) -> bool {
    if asked.screen_root_matrix.is_some() {
        return test_matrix(asked, packages).await;
    }
    let profile = match screen_profile(asked) {
        Ok(profile) => profile,
        Err(error) => {
            eprintln!("heiko-plugin: {error}");
            return false;
        }
    };
    let mut all = true;
    let mut found = Vec::new();
    let fixtures = if asked.bless {
        Fixtures::Bless
    } else {
        Fixtures::Check
    };
    let tree = (!asked.json).then(|| {
        tree::Tree::new(
            tree::Look::of_stdout(asked.verbose),
            asked.filter.clone(),
        )
    });
    let options = TestOptions {
        filter: asked.filter.clone(),
        exact: None,
        seed: asked.seed,
        cases: asked.cases,
        reproduce: asked.reproduce.clone(),
        timeout: asked.timeout,
        screen_runner: Some(screen_runner_with(profile)),
    };
    // Every package at once: their tests share the pool, the longest of
    // all of them first.
    let outcomes = futures_util::future::join_all(packages.into_iter().map(
        |Package { folder, files }| {
            let tree = tree.as_ref();
            let options = options.clone();
            async move {
                let name = files.manifest.name.clone();
                let layout_only = files
                    .client
                    .as_ref()
                    .is_some_and(|client| !client.has_host);
                let progress =
                    tree.map(|tree| tree.begin(&name)).unwrap_or_default();
                let outcome = packages::test_with(
                    files,
                    &folder,
                    fixtures,
                    CancellationToken::new(),
                    &progress,
                    &options,
                )
                .await;
                if let Some(tree) = tree {
                    tree.end(&name, outcome.as_deref().map_err(String::as_str));
                }
                (name, outcome, layout_only)
            }
        },
    ))
    .await;
    let mut took = Vec::new();
    let mut total_tests = 0usize;
    let mut had_load_error = false;
    for (name, outcome, layout_only) in outcomes {
        match outcome {
            Ok(results) => {
                total_tests += results.len();
                all &= results.iter().all(|test| test.passed);
                if !layout_only {
                    took.extend(results.iter().filter_map(|test| {
                        Some((
                            heiko_luau_plugins_host::pool::key(
                                &name, &test.file, &test.name,
                            ),
                            test.millis?,
                        ))
                    }));
                }
                found.push(json!({ "name": name, "tests": results }));
            }
            Err(error) => {
                had_load_error = true;
                all = false;
                found.push(json!({ "name": name, "error": error }));
            }
        }
    }
    let zero = if !had_load_error && total_tests == 0 {
        match empty_selection_diagnostic(asked) {
            Some(reason) => {
                let failed = !asked.allow_no_tests;
                if failed {
                    all = false;
                }
                Some(tree::ZeroTests::NoMatch { reason, failed })
            }
            None => Some(tree::ZeroTests::Unfiltered),
        }
    } else {
        None
    };
    timings::keep_async(took).await;
    match tree {
        Some(tree) => tree.finish(zero),
        None => {
            println!("{}", json!(found));
            if let Some(tree::ZeroTests::NoMatch {
                reason,
                failed: true,
            }) = zero
            {
                eprintln!("heiko-plugin: {reason}");
            }
        }
    }
    all
}

async fn test_matrix(asked: &Asked, packages: Vec<Package>) -> bool {
    use heiko_plugin::suite_matrix::{
        MatrixConfig,
        RootSpec,
        SelectorMapSet,
        format_summary,
        run_matrix,
    };

    let matrix_spec = asked
        .screen_root_matrix
        .as_deref()
        .expect("test_matrix requires --screen-root-matrix");
    let roots = match RootSpec::parse_list(
        matrix_spec,
        asked.screen_contribution.as_deref(),
    ) {
        Ok(roots) => roots,
        Err(error) => return fail(&error),
    };
    let selector_maps = match asked.selector_map.as_deref() {
        Some(path) => match SelectorMapSet::load(path) {
            Ok(maps) => maps,
            Err(error) => return fail(&error),
        },
        None => SelectorMapSet::default(),
    };
    let jobs = asked.jobs.unwrap_or_else(|| {
        std::thread::available_parallelism()
            .map(std::num::NonZeroUsize::get)
            .unwrap_or(1)
    });
    let config = MatrixConfig {
        roots,
        platform: asked.screen_platform.unwrap_or_default(),
        filter: asked.filter.clone(),
        exact: None,
        seed: asked.seed,
        cases: asked.cases,
        reproduce: asked.reproduce.clone(),
        timeout: asked.timeout,
        jobs,
        exclude_layout_only: asked.exclude_layout_only,
        layout_exclusions: Default::default(),
        selector_maps,
        allow_no_tests: asked.allow_no_tests,
    };
    match run_matrix(&packages, &config).await {
        Ok(report) => {
            if asked.json {
                println!(
                    "{}",
                    serde_json::to_string(&report)
                        .expect("serialize matrix report")
                );
            } else {
                print!("{}", format_summary(&report));
            }
            report.passed
        }
        Err(error) => fail(&error),
    }
}

/// Diagnostic when a user-requested filter or replay selected zero tests.
fn empty_selection_diagnostic(asked: &Asked) -> Option<String> {
    match (asked.filter.as_deref(), asked.reproduce.is_some()) {
        (Some(filter), true) => Some(format!(
            "no tests matched --filter {filter:?} with --reproduce"
        )),
        (Some(filter), false) => {
            Some(format!("no tests matched --filter {filter:?}"))
        }
        (None, true) => Some("no tests matched --reproduce".to_owned()),
        (None, false) => None,
    }
}

/// What each test took the last time, kept in heiko's cache folder for the
/// longest to start first on the next run.
mod timings {
    use std::{collections::HashMap, path::PathBuf};

    fn path() -> Option<PathBuf> {
        let cache = std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(|home| PathBuf::from(home).join(".cache"))
            })?;
        Some(cache.join("heiko").join("plugin-test-times.json"))
    }

    /// What was kept, or nothing.
    pub fn read() -> HashMap<String, u64> {
        path()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Keeps `took` over what was kept. A cache: when it cannot be
    /// written, the next run orders its tests by what they ask for.
    pub async fn keep_async(took: Vec<(String, u64)>) {
        if took.is_empty() {
            return;
        }
        let Some(path) = path() else {
            return;
        };
        let mut kept: HashMap<String, u64> = tokio::fs::read(&path)
            .await
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        kept.extend(took);
        if let (Some(dir), Ok(text)) =
            (path.parent(), serde_json::to_vec(&kept))
        {
            let _ = tokio::fs::create_dir_all(dir).await;
            let _ = tokio::fs::write(path, text).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn parse_hegel_cli_options() {
        let Cli::Run(asked) = parse(&args(&[
            "test",
            "plugins/heiko-memory",
            "--filter",
            "memory",
            "--seed",
            "42",
            "--cases",
            "25",
            "--reproduce",
            "BLOB123",
            "--timeout",
            "15",
        ]))
        .expect("valid flags") else {
            panic!("expected Run");
        };
        assert_eq!(asked.filter.as_deref(), Some("memory"));
        assert_eq!(asked.seed, Some(42));
        assert_eq!(asked.cases, Some(25));
        assert_eq!(asked.reproduce.as_deref(), Some("BLOB123"));
        assert_eq!(asked.timeout, Some(Duration::from_secs(15)));
    }

    #[test]
    fn parse_help_on_subcommands_without_stealing_option_values() {
        assert!(matches!(parse(&args(&["--help"])), Ok(Cli::Help)));
        assert!(matches!(parse(&args(&["test", "--help"])), Ok(Cli::Help)));
        assert!(matches!(parse(&args(&["check", "-h"])), Ok(Cli::Help)));
        let Cli::Run(asked) =
            parse(&args(&["test", "--filter", "-h"])).expect("valid")
        else {
            panic!("expected Run");
        };
        assert_eq!(asked.filter.as_deref(), Some("-h"));
    }

    #[test]
    fn parse_rejects_bless_with_filter_and_bad_numbers() {
        assert!(parse(&args(&["test", "--bless", "--filter", "x"])).is_err());
        assert!(parse(&args(&["test", "--cases", "0"])).is_err());
        assert!(parse(&args(&["test", "--timeout", "0"])).is_err());
        assert!(parse(&args(&["test", "--seed", "not-a-num"])).is_err());
    }

    #[test]
    fn parse_screen_root_matrix_options() {
        let Cli::Run(asked) = parse(&args(&[
            "test",
            "tests/ui",
            "--screen-root-matrix",
            "native,packaged",
            "--selector-map",
            "selectors.json",
            "--exclude-layout-only",
            "--seed",
            "7",
        ]))
        .expect("valid matrix flags") else {
            panic!("expected Run");
        };
        assert_eq!(
            asked.screen_root_matrix.as_deref(),
            Some("native,packaged")
        );
        assert_eq!(
            asked.selector_map.as_deref(),
            Some(std::path::Path::new("selectors.json"))
        );
        assert!(asked.exclude_layout_only);
        assert_eq!(asked.seed, Some(7));
        assert!(
            parse(&args(&[
                "test",
                "--screen-root",
                "native",
                "--screen-root-matrix",
                "native,packaged",
            ]))
            .is_err()
        );
        assert!(parse(&args(&["test", "--exclude-layout-only"])).is_err());
    }
}
