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

use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use heiko_luau_plugins_host::{
    built_in,
    packages::{self, Fixtures, Package},
    runtime::TestOptions,
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

mod packaged_root;

use heiko_demo::screen_harness::{
    ScreenPlatform,
    ScreenProfile,
    ScreenRoot,
    screen_runner_with,
};

const HELP_TEMPLATE: &str = "\
{about-with-newline}\n\
usage: {usage}\n\n\
{all-args}{after-help}";

#[derive(Debug, Parser)]
#[command(
    name = "heiko-plugin",
    version,
    propagate_version = true,
    about = "Command line for Luau plugins: check and test packages with no window",
    after_help = "With no folder: every plugin package (and, for test, every Luau test suite)\nunder the current folder."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Write a package that passes its tests: heiko-plugin new <name>
    New(NewArgs),
    /// Test a package, then commit it to your plugins repository
    Install(InstallArgs),
    /// Load each package and say what it declares and reaches
    Check(CheckArgs),
    /// Run each package's tests
    Test(Box<TestArgs>),
    /// Write Luau type declarations
    Types(TypesArgs),
    /// Pack a self-contained client layout with --out <file.bundle>
    PackClient(PackClientArgs),
    /// Render the configured packaged Luau root headlessly
    CheckRoot,
}

#[derive(Debug, clap::Args)]
struct NewArgs {
    /// Package name
    name: String,

    /// The folder to write it in, else the one it is run in
    #[arg(long = "in", value_name = "DIR")]
    within: Option<PathBuf>,

    /// One of heiko's own, in the checkout's plugins/
    #[arg(long)]
    built_in: bool,
}

#[derive(Debug, clap::Args)]
struct InstallArgs {
    /// Package folder to install
    folder: PathBuf,

    /// Print what was found as one JSON value
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct CheckArgs {
    /// Package folders to check
    folders: Vec<PathBuf>,

    /// Print what was found as one JSON value
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Default, clap::Args)]
struct TestArgs {
    /// Package folders to test
    folders: Vec<PathBuf>,

    /// Print what was found as one JSON value
    #[arg(long)]
    json: bool,

    /// Every test, also under packages that pass
    #[arg(short = 'v', long)]
    verbose: bool,

    /// Write the fixtures the tests make
    #[arg(long, conflicts_with = "filter")]
    bless: bool,

    /// Rerun after edits
    #[arg(long)]
    watch: bool,

    /// Only the tests with <TEXT> in their file or name
    #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
    filter: Option<String>,

    /// Override the Hegel seed for every property
    #[arg(long, value_name = "U64")]
    seed: Option<u64>,

    /// Override the Hegel case count (1..=1000)
    #[arg(long, value_name = "N", value_parser = parse_positive_u64)]
    cases: Option<u64>,

    /// Replay a Hegel blob
    #[arg(long, value_name = "BLOB", allow_hyphen_values = true)]
    reproduce: Option<String>,

    /// Override the per-property timeout in seconds
    #[arg(long, value_name = "SECS", value_parser = parse_timeout)]
    timeout: Option<Duration>,

    /// Exit 0 even when a filter or replay matches no tests
    #[arg(long)]
    allow_no_tests: bool,

    /// Run n tests at once, else one a core
    #[arg(long, value_name = "N", value_parser = parse_positive_usize)]
    jobs: Option<usize>,

    /// Select and verify the root used for application screens
    #[arg(long, value_name = "NATIVE|PACKAGED|FILE.BUNDLE")]
    screen_root: Option<String>,

    /// Require this contribution in an explicit bundle
    #[arg(long, value_name = "ID", value_parser = parse_non_empty)]
    screen_contribution: Option<String>,

    /// Select desktop fixtures or a registry-free phone session
    #[arg(long, value_name = "DESKTOP|PHONE", value_parser = parse_screen_platform)]
    screen_platform: Option<ScreenPlatform>,
}

impl TestArgs {
    fn validate(&self) -> Result<(), String> {
        let has_explicit_bundle = self
            .screen_root
            .as_deref()
            .is_some_and(|root| !matches!(root, "native" | "packaged"));
        if self.screen_contribution.is_some() && !has_explicit_bundle {
            return Err(
                "--screen-contribution requires an explicit screen bundle"
                    .to_owned(),
            );
        }
        Ok(())
    }
}

#[derive(Debug, clap::Args)]
struct TypesArgs {
    /// Write declarations to a file instead of stdout
    #[arg(long, value_name = "PATH")]
    out: Option<PathBuf>,
}

#[derive(Debug, clap::Args)]
struct PackClientArgs {
    /// Package folder to pack
    folder: PathBuf,

    /// Output bundle path (<file.bundle>)
    #[arg(long, value_name = "FILE.BUNDLE", value_parser = parse_bundle_path)]
    out: PathBuf,
}

fn parse_positive_u64(raw: &str) -> Result<u64, String> {
    raw.parse::<u64>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| "must be a positive integer, at least 1".to_owned())
}

fn parse_positive_usize(raw: &str) -> Result<usize, String> {
    raw.parse::<usize>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| "must be a positive integer, at least 1".to_owned())
}

fn parse_timeout(raw: &str) -> Result<Duration, String> {
    parse_positive_u64(raw)
        .map(Duration::from_secs)
        .map_err(|_| "takes a number of seconds, at least 1".to_owned())
}

fn parse_non_empty(raw: &str) -> Result<String, String> {
    if raw.is_empty() {
        return Err("must not be empty".to_owned());
    }
    Ok(raw.to_owned())
}

fn parse_screen_platform(raw: &str) -> Result<ScreenPlatform, String> {
    match raw {
        "desktop" => Ok(ScreenPlatform::Desktop),
        "phone" => Ok(ScreenPlatform::Phone),
        _ => Err("takes desktop or phone".to_owned()),
    }
}

fn parse_bundle_path(raw: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(raw);
    if path.extension().is_some_and(|ext| ext == "bundle") {
        Ok(path)
    } else {
        Err("must end in .bundle".to_owned())
    }
}

fn cli_command() -> clap::Command {
    Cli::command()
        .help_template(HELP_TEMPLATE)
        .mut_subcommands(|sub| {
            sub.help_template(HELP_TEMPLATE)
                .display_name("heiko-plugin")
        })
}

fn try_parse_from<I, T>(itr: I) -> Result<Cli, clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    let mut cmd = cli_command();
    let matches = cmd.try_get_matches_from_mut(itr)?;
    let cli = Cli::from_arg_matches(&matches)?;
    if let Command::Test(ref test_args) = cli.command
        && let Err(msg) = test_args.validate()
    {
        return Err(cmd.error(clap::error::ErrorKind::ArgumentConflict, msg));
    }
    Ok(cli)
}

fn main() -> ExitCode {
    let cli = match try_parse_from(std::env::args_os()) {
        Ok(cli) => cli,
        Err(error) => error.exit(),
    };
    match cli.command {
        Command::PackClient(args) => {
            match packaged_root::pack(&args.folder, &args.out) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("heiko-plugin: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::CheckRoot => match packaged_root::check()
            .map(|digest| println!("Rendered packaged Luau root {digest}"))
        {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("heiko-plugin: {error}");
                ExitCode::FAILURE
            }
        },
        Command::Types(args) => match write_types(args.out.as_deref()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("heiko-plugin: {error}");
                ExitCode::FAILURE
            }
        },
        command => {
            if let Command::Test(ref args) = command
                && let Some(jobs) = args.jobs
            {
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
            let all = match command {
                Command::Install(args) => {
                    runtime.block_on(install(args.json, &args.folder))
                }
                Command::New(args) => match new(&args, &here) {
                    Ok(folder) => runtime.block_on(async {
                        match packages::chosen(
                            std::slice::from_ref(&folder),
                            &here,
                        ) {
                            Ok(made) => test(&TestArgs::default(), made).await,
                            Err(error) => fail(&error),
                        }
                    }),
                    Err(Wrong::Asked(error)) => return asked_wrongly(&error),
                    Err(Wrong::Failed(error)) => fail(&error),
                },
                Command::Check(args) => {
                    match packages::chosen(&args.folders, &here) {
                        Ok(packages) => {
                            runtime.block_on(check(args.json, packages))
                        }
                        Err(error) => fail(&error),
                    }
                }
                Command::Test(args) => loop {
                    let packages =
                        match packages::chosen_for_test(&args.folders, &here) {
                            Ok(packages) => packages,
                            // Watching, a package half-saved is waited out.
                            Err(error) if args.watch => {
                                fail(&error);
                                wait_for_change(&[], &args.folders, &here);
                                continue;
                            }
                            Err(error) => break fail(&error),
                        };
                    let digests = digests(&packages);
                    let all = runtime.block_on(test(&args, packages));
                    if !args.watch {
                        break all;
                    }
                    wait_for_change(&digests, &args.folders, &here);
                },
                Command::PackClient(_)
                | Command::CheckRoot
                | Command::Types(_) => unreachable!(),
            };
            if all {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

/// `install`: whether the package passed and is committed.
async fn install(json: bool, folder: &std::path::Path) -> bool {
    let vcs = heiko_vcs::JjVcs {
        identity: heiko_vcs::Identity::default(),
    };
    let options = TestOptions {
        screen_runner: Some(heiko_demo::screen_harness::screen_runner()),
        ..TestOptions::default()
    };
    let read = folder.to_owned();
    let prepared = match tokio::task::spawn_blocking(move || {
        packages::prepare_install(&read)
    })
    .await
    {
        Ok(Ok(prepared)) => prepared,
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
            if json {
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
fn new(args: &NewArgs, here: &std::path::Path) -> Result<PathBuf, Wrong> {
    use heiko_luau_plugins_host::scaffold;
    scaffold::check_name(&args.name, args.built_in).map_err(Wrong::Asked)?;
    let dir = if args.built_in {
        scaffold::checkout_plugins(here).map_err(Wrong::Failed)?
    } else {
        args.within.clone().unwrap_or_else(|| here.to_owned())
    };
    let folder = scaffold::write(&dir, &args.name).map_err(Wrong::Failed)?;
    if args.built_in {
        scaffold::list(&dir, &args.name).map_err(Wrong::Failed)?;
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
    eprintln!("heiko-plugin: {error}");
    ExitCode::from(2)
}

/// `check`: whether every package loads.
async fn check(json: bool, packages: Vec<Package>) -> bool {
    let mut all = true;
    let mut found = Vec::new();
    for Package { files, .. } in packages {
        let name = files.manifest.name.clone();
        match packages::summary(files).await {
            Ok(summary) => {
                if !json {
                    print_summary(&summary);
                }
                found.push(json!(summary));
            }
            Err(error) => {
                all = false;
                if !json {
                    eprintln!("{error}");
                }
                found.push(json!({ "name": name, "error": error }));
            }
        }
    }
    if json {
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

fn screen_profile(asked: &TestArgs) -> Result<ScreenProfile, String> {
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
async fn test(asked: &TestArgs, packages: Vec<Package>) -> bool {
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

/// Diagnostic when a user-requested filter or replay selected zero tests.
fn empty_selection_diagnostic(asked: &TestArgs) -> Option<String> {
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
    use clap::error::ErrorKind;

    use super::*;

    fn parse(items: &[&str]) -> Result<Cli, clap::Error> {
        try_parse_from(
            std::iter::once("heiko-plugin").chain(items.iter().copied()),
        )
    }

    #[test]
    fn parse_hegel_cli_options() {
        let Cli {
            command: Command::Test(asked),
        } = parse(&[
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
        ])
        .expect("valid flags")
        else {
            panic!("expected Test");
        };
        assert_eq!(asked.filter.as_deref(), Some("memory"));
        assert_eq!(asked.seed, Some(42));
        assert_eq!(asked.cases, Some(25));
        assert_eq!(asked.reproduce.as_deref(), Some("BLOB123"));
        assert_eq!(asked.timeout, Some(Duration::from_secs(15)));
    }

    #[test]
    fn parse_help_on_subcommands_without_stealing_option_values() {
        assert_eq!(
            parse(&["--help"]).unwrap_err().kind(),
            ErrorKind::DisplayHelp
        );
        assert_eq!(
            parse(&["test", "--help"]).unwrap_err().kind(),
            ErrorKind::DisplayHelp
        );
        assert_eq!(
            parse(&["check", "-h"]).unwrap_err().kind(),
            ErrorKind::DisplayHelp
        );
        let Cli {
            command: Command::Test(asked),
        } = parse(&["test", "--filter", "-h"]).expect("valid")
        else {
            panic!("expected Test");
        };
        assert_eq!(asked.filter.as_deref(), Some("-h"));
    }

    #[test]
    fn parse_rejects_bless_with_filter_and_bad_numbers() {
        for bad in [
            &["test", "--bless", "--filter", "x"][..],
            &["test", "--cases", "0"],
            &["test", "--timeout", "0"],
            &["test", "--seed", "not-a-num"],
            &["test", "--jobs", "0"],
            &["test", "--screen-contribution", "x"],
            &[
                "test",
                "--screen-root",
                "native",
                "--screen-contribution",
                "x",
            ],
            &["check", "--screen-root", "native"],
            &["pack-client", ".", "--out", "not-a-bundle.txt"],
            &["check-root", "extra"],
        ] {
            let err = parse(bad).unwrap_err();
            assert_eq!(err.exit_code(), 2, "{bad:?}: {err}");
        }
    }
}
