//! Gate #421: Reinstall a fork of the bundled presentation package under fresh
//! public identities using only public packaging, pin-generation, and consent
//! APIs.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    num::NonZeroU64,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use heiko_agent::tool::RunId;
use heiko_crdt::dot::ReplicaId;
use heiko_luau_plugins_host::{
    client_bundle::{
        pack_from_directory,
        public_exports,
        standalone_contracts,
    },
    client_fixture::PIN_FILE,
    client_pins::SchemaPins,
    packages,
    runtime::{Files, PLUGIN},
};
use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
    bundle::{Verified, bundle_digest},
    contract::ServiceContract,
    imports::ServiceImport,
    release::{FORMAT, Grant, Notice, Release, required_grants},
    resolve::{PublicPin, Resolution, Resolutions, exported_services, resolve},
};
use heiko_ui_plugin::{ProjectId, RepoId};
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    client_consent::{Approval, DiskStore},
    shell::root::Choice,
};
use heiko_ui_state::{
    catalog::{Catalog, Project, Repo},
    pairing::PairStep,
    route::{IssuesView, Route},
    setup::SetupStep,
    update::HostUpdate,
    view::{RunStatus, RunView},
};
use uuid::Uuid;

const DEFAULT_ROOT_PACKAGE: &str = "heiko-default-root";
const DEFAULT_ROOT_CONTRIBUTION: &str = "window";
const DESKTOP: (f32, f32) = (1440.0, 900.0);
const PHONE: (f32, f32) = (390.0, 844.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Platform {
    Desktop,
    Phone,
}

impl Platform {
    fn viewport(self) -> (f32, f32) {
        match self {
            Self::Desktop => DESKTOP,
            Self::Phone => PHONE,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Phone => "phone",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ObservedOwner {
    Package {
        package: String,
        contribution: String,
    },
    NativeAdapter {
        adapter: &'static str,
    },
    SilentFallback,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SurfaceEntry {
    surface: &'static str,
    route_key: &'static str,
    platform: Platform,
    luau_owned_required: bool,
    owner: ObservedOwner,
    marker_visible: bool,
}

struct ForkedPackage {
    package_id: String,
    marker: String,
    dir: PathBuf,
    verified: Verified,
}

fn bundled_source_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../client/default")
}

fn current_binary_digest() -> String {
    let exe = std::env::current_exe().expect("resolve current test executable");
    let bytes = fs::read(&exe)
        .unwrap_or_else(|err| panic!("read {}: {err}", exe.display()));
    bundle_digest(&bytes)
}

fn pack_directory(dir: &Path) -> Verified {
    let files = Files::read(dir, PLUGIN)
        .unwrap_or_else(|err| panic!("read {}: {err}", dir.display()));
    let contracts = standalone_contracts(&files)
        .unwrap_or_else(|err| panic!("standalone_contracts: {err}"));
    let bundle = pack_from_directory(dir, &files, &contracts, &[])
        .unwrap_or_else(|err| panic!("pack_from_directory: {err}"));
    Verified::verify(&bundle.bytes, &bundle.digest)
        .unwrap_or_else(|err| panic!("verify packed bundle: {err}"))
}

fn regenerate_public_pins(folder: &Path) -> SchemaPins {
    let files = packages::read(folder).unwrap_or_else(|err| {
        panic!("packages::read {}: {err}", folder.display())
    });
    let client = files
        .manifest
        .client
        .as_ref()
        .expect("forked package has [client] declaration");
    let (package, local) = public_exports(&files)
        .unwrap_or_else(|err| panic!("public_exports: {err}"));
    let mut resolved = resolve(
        &package,
        &local,
        &[],
        &BTreeMap::new(),
        client.imports.clone(),
        &Resolutions::new(),
    )
    .unwrap_or_else(|err| panic!("resolve public pins: {err}"));
    resolved.retain(|alias, _| client.imports.contains_key(alias));
    let pins = SchemaPins::from_resolutions(&resolved);
    let lock_path = folder.join(PIN_FILE);
    pins.save(&lock_path, &client.imports)
        .unwrap_or_else(|err| panic!("save {}: {err}", lock_path.display()));
    SchemaPins::load(&lock_path, &client.imports)
        .unwrap_or_else(|err| panic!("reload {}: {err}", lock_path.display()))
}

fn copy_and_fork_bundled_package(
    home: &Path,
    package_id: &str,
    marker: &str,
) -> ForkedPackage {
    assert_ne!(
        package_id, DEFAULT_ROOT_PACKAGE,
        "forked package must never reuse reserved bundled package identity"
    );
    let src_root = bundled_source_dir();
    let dst_root = home.join(package_id);
    let dst_src = dst_root.join("src");
    fs::create_dir_all(&dst_src).expect("create forked src directory");

    let manifest = fs::read_to_string(src_root.join("heiko.toml"))
        .expect("read shipped client/default/heiko.toml");
    let expected_name_line = format!("name = \"{DEFAULT_ROOT_PACKAGE}\"");
    assert!(
        manifest.contains(&expected_name_line),
        "shipped manifest must declare {DEFAULT_ROOT_PACKAGE}"
    );
    let rewritten_manifest = manifest.replacen(
        &expected_name_line,
        &format!("name = \"{package_id}\""),
        1,
    );
    assert!(
        !rewritten_manifest.contains(DEFAULT_ROOT_PACKAGE),
        "rewritten manifest must not copy bundled package identity"
    );
    fs::write(dst_root.join("heiko.toml"), rewritten_manifest)
        .expect("write forked heiko.toml");

    let mut copied_luau = 0usize;
    for entry in fs::read_dir(src_root.join("src"))
        .expect("read shipped client/default/src")
    {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("luau") {
            continue;
        }
        let file_name = entry.file_name();
        let mut source = fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
        if file_name == "layout.luau" {
            source = inject_fork_marker(&source, marker);
        }
        fs::write(dst_src.join(file_name), source)
            .expect("write forked luau source");
        copied_luau += 1;
    }
    assert!(
        copied_luau > 0,
        "expected shipped Luau sources to be copied"
    );

    // Regenerate public lock pins through the same public pin-client pipeline.
    let pins = regenerate_public_pins(&dst_root);
    assert!(
        pins.imports().is_empty(),
        "bundled presentation fork should have identical empty public imports"
    );
    assert!(
        dst_root.join(PIN_FILE).is_file(),
        "regenerated public pin file {PIN_FILE} must exist"
    );

    let verified = pack_directory(&dst_root);
    assert_eq!(verified.metadata().package.as_str(), package_id);
    ForkedPackage {
        package_id: package_id.to_owned(),
        marker: marker.to_owned(),
        dir: dst_root,
        verified,
    }
}

fn inject_fork_marker(layout_source: &str, marker: &str) -> String {
    let helper = format!(
        "local function mark_fork(piece: heiko.Piece): heiko.Piece\n\
\treturn heiko.ui.with_footer(piece, heiko.ui.style({{\n\
\t\tpiece = \"text\",\n\
\t\tkey = \"fork-helper-marker\",\n\
\t\ttext = \"{marker}\",\n\
\t}}, {{\n\
\t\ttext = \"caption\",\n\
\t}}))\n\
end\n\n\
function layout.render("
    );
    let with_helper =
        layout_source.replacen("function layout.render(", &helper, 1);
    assert_ne!(
        with_helper, layout_source,
        "layout.luau must define layout.render"
    );

    let pair_target = "return require(\"pair-flow\").render(window.pair_flow, navigation, children)";
    let with_pair = with_helper.replacen(
        pair_target,
        "return mark_fork(require(\"pair-flow\").render(window.pair_flow, navigation, children))",
        1,
    );
    assert_ne!(with_pair, with_helper, "layout.luau must render pair_flow");

    let setup_target = "return require(\"setup\").render(window, window.setup, navigation, children)";
    let with_setup = with_pair.replacen(
        setup_target,
        "return mark_fork(require(\"setup\").render(window, window.setup, navigation, children))",
        1,
    );
    assert_ne!(with_setup, with_pair, "layout.luau must render setup");

    let tail_target = "\tif #overlays > 0 or search then\n\t\treturn heiko.ui.window(content, overlays, search)\n\tend\n\treturn content";
    let with_tail = with_setup.replacen(
        tail_target,
        "\tcontent = mark_fork(content)\n\tif #overlays > 0 or search then\n\t\treturn heiko.ui.window(content, overlays, search)\n\tend\n\treturn content",
        1,
    );
    assert_ne!(
        with_tail, with_setup,
        "layout.luau must have the main content return tail"
    );
    with_tail
}

fn release_notice_for(
    host: ReplicaId,
    generation: u64,
    verified: &Verified,
    services: BTreeMap<String, PublicPin>,
) -> Notice {
    let grants = required_grants(&services);
    let notice = Notice {
        format: FORMAT,
        host: host.to_string(),
        generation: NonZeroU64::new(generation).expect("nonzero generation"),
        package: verified.metadata().package.clone(),
        publisher: "public-fork-publisher".to_owned(),
        release: Release::Published {
            digest: verified.digest().to_owned(),
            bytes: verified.as_bytes().len() as u64,
            api: ApiVersion::V1,
            services,
            grants,
        },
    };
    notice
        .validate(&host.to_string())
        .expect("constructed release notice must be valid");
    notice
}

fn sample_catalog() -> Catalog {
    let project = ProjectId::from("heiko");
    let mut repo = Repo::new("heiko-agent", "");
    repo.project = project.clone();
    let repo_id: RepoId = repo.id.clone();
    Catalog {
        person: "Local fork workspace".to_owned(),
        projects: vec![Project::new(project, "Heiko", [repo_id])],
        repos: vec![repo],
        ..Catalog::default()
    }
}

fn sample_run(id: &str, title: &str) -> RunView {
    let mut run = RunView::new(RunId(Arc::from(id)), title, "coder", "test");
    run.project = ProjectId::from("heiko");
    run.status = RunStatus::Running;
    run
}

fn inventory_routes() -> Vec<(&'static str, &'static str, bool, Route)> {
    let main = RunId(Arc::from("run-main"));
    let fork = RunId(Arc::from("run-fork"));
    vec![
        ("inbox/waiting", "route::inbox", true, Route::inbox()),
        ("run/active", "route::run", true, Route::Run(main.clone())),
        ("new_run/composer", "route::new_run", false, Route::NewRun),
        ("runs/list", "route::runs", true, Route::Runs),
        ("more/menu", "route::more", true, Route::More),
        (
            "compare/forks",
            "route::compare",
            true,
            Route::Compare {
                main: main.clone(),
                fork,
            },
        ),
        ("history/list", "route::history", true, Route::History),
        ("plugins/directory", "route::plugins", true, Route::Plugins),
        ("plan/run", "route::plan", true, Route::Plan(main.clone())),
        (
            "setup/welcome",
            "route::setup",
            true,
            Route::Setup(SetupStep::Welcome),
        ),
        (
            "pair/welcome",
            "route::pair",
            true,
            Route::Pair(PairStep::Welcome),
        ),
        (
            "pull_request/review",
            "route::pull_request",
            true,
            Route::PullRequest(main),
        ),
        ("models/settings", "route::models", true, Route::Models),
        (
            "repositories/list",
            "route::repositories",
            true,
            Route::Repositories,
        ),
        ("active/work", "route::active", true, Route::Active),
        (
            "workspace/overview",
            "route::workspace",
            true,
            Route::Workspace,
        ),
        (
            "issues/board",
            "route::issues",
            true,
            Route::Issues {
                view: IssuesView::Board,
                column: None,
                filters: BTreeSet::new(),
            },
        ),
        ("issue/detail", "route::issue", true, Route::issue("is-1")),
    ]
}

fn build_workspace_runner(
    platform: Platform,
    host: ReplicaId,
    consent_dir: &Path,
) -> RuneScreenRunner {
    let viewport = platform.viewport();
    let mut state = RuneShellState::new_workspace(viewport.0);
    state.window_size = viewport;
    state
        .configure_client_consent(Arc::new(DiskStore::at(consent_dir)))
        .expect("configure disposable consent store");
    state.update_workspace(|ws| {
        ws.bind_client_release_host(Some(host));
        ((), Vec::new())
    });
    let catalog = sample_catalog();
    state.apply_host_update(&HostUpdate::catalog(catalog), 1);
    state.apply_host_update(
        &HostUpdate::Run(Box::new(sample_run("run-main", "Main run"))),
        1,
    );
    state.apply_host_update(
        &HostUpdate::Run(Box::new(sample_run("run-fork", "Fork run"))),
        1,
    );
    state.select_workspace_project(&ProjectId::from("heiko"));
    if platform == Platform::Phone {
        state.use_remote_legacy_pages();
    }
    state.navigate_workspace(Route::inbox());
    state.take_workspace_events();
    RuneScreenRunner::new(state, viewport)
}

fn announce_release(
    runner: &mut RuneScreenRunner,
    host: ReplicaId,
    notice: Notice,
    now: u64,
) {
    let mut catalog = sample_catalog();
    catalog.set_client_release(&host.to_string(), Some(notice));
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::catalog(catalog), now);
    runner.invalidate();
    runner.settle();
}

fn wait_for_consent_save(runner: &mut RuneScreenRunner, action: &str) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !runner.state_mut().poll_client_consent() {
        assert!(
            Instant::now() < deadline,
            "{action}: timed out waiting for client consent persistence"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    runner.invalidate();
    runner.settle();
}

fn has_key(runner: &RuneScreenRunner, key: &str) -> bool {
    runner
        .elements()
        .iter()
        .any(|el| !el.exiting && el.key.as_deref() == Some(key))
}

fn has_visible_text(runner: &RuneScreenRunner, needle: &str) -> bool {
    runner.elements().iter().any(|el| {
        !el.exiting
            && (el.text.as_deref().is_some_and(|t| t.contains(needle))
                || el.label.as_deref().is_some_and(|l| l.contains(needle)))
    })
}

fn observe_owner(runner: &RuneScreenRunner) -> ObservedOwner {
    match runner.root() {
        Choice::Bundled => ObservedOwner::SilentFallback,
        Choice::Installed(id) => {
            if !has_key(runner, "luau-window-root") {
                return ObservedOwner::SilentFallback;
            }
            if has_key(runner, "legacy-root-body") {
                ObservedOwner::NativeAdapter {
                    adapter: "legacy-root-body",
                }
            } else {
                ObservedOwner::Package {
                    package: id.package.as_str().to_owned(),
                    contribution: id.contribution.as_str().to_owned(),
                }
            }
        }
    }
}

fn collect_surface_inventory(
    runner: &mut RuneScreenRunner,
    platform: Platform,
    marker: Option<&str>,
) -> Vec<SurfaceEntry> {
    inventory_routes()
        .into_iter()
        .map(|(surface, route_key, luau_owned_required, route)| {
            runner.state_mut().navigate_workspace(route);
            runner.state_mut().take_workspace_events();
            runner.invalidate();
            runner.settle();
            let owner = observe_owner(runner);
            let marker_visible =
                marker.is_some_and(|m| has_visible_text(runner, m));
            SurfaceEntry {
                surface,
                route_key,
                platform,
                luau_owned_required,
                owner,
                marker_visible,
            }
        })
        .collect()
}

fn verify_fork_inventory(
    expected_package: &str,
    baseline: &[SurfaceEntry],
    forked: &[SurfaceEntry],
) -> Result<(), String> {
    if baseline.len() != forked.len() {
        return Err(format!(
            "surface count mismatch: baseline={} forked={}",
            baseline.len(),
            forked.len()
        ));
    }
    for (base, entry) in baseline.iter().zip(forked.iter()) {
        assert_eq!(base.surface, entry.surface);
        assert_eq!(base.platform, entry.platform);
        if entry.luau_owned_required {
            let expected = ObservedOwner::Package {
                package: expected_package.to_owned(),
                contribution: DEFAULT_ROOT_CONTRIBUTION.to_owned(),
            };
            if entry.owner != expected {
                return Err(format!(
                    "surface {} ({}, {}) expected owner {expected:?}, got {:?}",
                    entry.surface,
                    entry.route_key,
                    entry.platform.label(),
                    entry.owner,
                ));
            }
            if !entry.marker_visible {
                return Err(format!(
                    "surface {} ({}, {}) did not render visible fork helper marker",
                    entry.surface,
                    entry.route_key,
                    entry.platform.label(),
                ));
            }
        } else {
            let expected = match &base.owner {
                ObservedOwner::Package {
                    package,
                    contribution,
                } if package == DEFAULT_ROOT_PACKAGE => {
                    ObservedOwner::Package {
                        package: expected_package.to_owned(),
                        contribution: contribution.clone(),
                    }
                }
                other => other.clone(),
            };
            if entry.owner != expected {
                return Err(format!(
                    "surface {} ({}, {}) diverged from baseline: expected {expected:?}, got {:?}",
                    entry.surface,
                    entry.route_key,
                    entry.platform.label(),
                    entry.owner,
                ));
            }
        }
    }
    Ok(())
}

fn verify_sdk_symbols_for_package(
    package_id: &str,
    symbols: &[&str],
    reserved_only_symbols: &BTreeSet<&str>,
) -> Result<(), String> {
    for &symbol in symbols {
        if reserved_only_symbols.contains(symbol)
            && package_id != DEFAULT_ROOT_PACKAGE
        {
            return Err(format!(
                "SDK symbol `{symbol}` is gated to reserved package `{DEFAULT_ROOT_PACKAGE}` and rejected fresh package `{package_id}`"
            ));
        }
    }
    Ok(())
}

fn service_pin_for_permission_test(
    package: &PackageId,
) -> (BTreeMap<String, PublicPin>, Vec<Grant>) {
    let contract = ServiceContract::parse_json(
        r#"{"notes":{"version":1,"scope":"project","row":{"done":"boolean"},"queries":{"list":{"returns":"rows","limit":50}},"commands":{"finish":{"target":"row","returns":"row"}}}}"#,
    )
    .expect("parse service contract");
    let service_name = format!("{}.notes", package.as_str());
    let requests = [(
        "notes".to_owned(),
        ServiceImport {
            service: service_name,
            version: 1u32.try_into().unwrap(),
            queries: ["list".to_owned()].into(),
            commands: ["finish".to_owned()].into(),
            optional: false,
        },
    )];
    let pins = resolve(
        package,
        &exported_services(package, &contract),
        &[],
        &BTreeMap::new(),
        requests,
        &BTreeMap::new(),
    )
    .expect("resolve permission fixture service");
    let Resolution::Available(notes) = &pins["notes"] else {
        panic!("expected available service pin");
    };
    let services = BTreeMap::from([("notes".to_owned(), notes.public.clone())]);
    let grants = required_grants(&services);
    (services, grants)
}

#[test]
fn client_public_bundle_fork_installs_two_fresh_ids_and_matches_inventory() {
    let binary_hash_before = current_binary_digest();
    let baseline_verified = pack_directory(&bundled_source_dir());
    assert_eq!(
        baseline_verified.metadata().package.as_str(),
        DEFAULT_ROOT_PACKAGE
    );
    let baseline_grants = required_grants(&BTreeMap::new());

    let home = tempfile::tempdir().expect("create disposable fork home");
    let host = ReplicaId::from_bytes([0x42; 16]);

    // Collect baseline surface inventory from the shipped bundled package.
    let mut baseline_by_platform = BTreeMap::new();
    for platform in [Platform::Desktop, Platform::Phone] {
        let consent_dir =
            home.path().join(format!("baseline-{}", platform.label()));
        let mut runner = build_workspace_runner(platform, host, &consent_dir);
        runner
            .state_mut()
            .install_default_luau_root(&baseline_verified)
            .expect("install baseline heiko-default-root");
        runner.invalidate();
        runner.settle();
        assert_eq!(
            runner.root(),
            Choice::Installed(ClientContribution {
                api: ApiVersion::V1,
                package: PackageId::new(DEFAULT_ROOT_PACKAGE),
                contribution: ContributionId::new(DEFAULT_ROOT_CONTRIBUTION),
            })
        );
        let entries = collect_surface_inventory(&mut runner, platform, None);
        baseline_by_platform.insert(platform.label(), entries);
    }

    // Generate two fresh package IDs never registered at build time.
    let id_one =
        format!("fork-alpha-{}", &Uuid::new_v4().simple().to_string()[..12]);
    let id_two =
        format!("fork-beta-{}", &Uuid::new_v4().simple().to_string()[..12]);
    assert_ne!(id_one, id_two);

    for (idx, package_id) in [id_one, id_two].into_iter().enumerate() {
        let marker = format!("public-fork-marker-{package_id}");
        let forked =
            copy_and_fork_bundled_package(home.path(), &package_id, &marker);
        assert!(forked.dir.join("heiko.toml").is_file());
        assert_eq!(
            forked.verified.metadata().imports,
            baseline_verified.metadata().imports
        );

        let notice = release_notice_for(
            host,
            (idx as u64) + 1,
            &forked.verified,
            BTreeMap::new(),
        );
        let Release::Published { grants, .. } = &notice.release else {
            panic!("expected published release");
        };
        assert_eq!(
            grants, &baseline_grants,
            "forked package must require the exact same public grants as bundled root"
        );

        for platform in [Platform::Desktop, Platform::Phone] {
            let consent_dir = home
                .path()
                .join(format!("consent-{package_id}-{}", platform.label()));
            let mut runner =
                build_workspace_runner(platform, host, &consent_dir);
            announce_release(
                &mut runner,
                host,
                notice.clone(),
                (idx as u64) + 10,
            );

            assert_eq!(
                runner.state().client_release_approval(),
                Some(Approval::NeedsDecision),
                "fresh package ID must require explicit consent"
            );
            assert!(
                has_key(&runner, "client-consent-dialog"),
                "native consent dialog must appear before activation"
            );
            assert!(
                has_visible_text(&runner, &package_id),
                "consent dialog must name the fresh package ID"
            );

            runner
                .click("client-consent-once")
                .expect("approve forked release via native consent");
            wait_for_consent_save(&mut runner, "approve forked release");
            assert_eq!(
                runner.state().client_release_approval(),
                Some(Approval::AllowedOnce)
            );

            let staged = runner
                .state()
                .stage_release_root(&forked.verified, &notice)
                .expect("stage approved forked release");
            runner.state_mut().publish_staged_release(staged);
            runner.invalidate();
            runner.settle();

            assert_eq!(
                runner.root(),
                Choice::Installed(ClientContribution {
                    api: ApiVersion::V1,
                    package: PackageId::new(&package_id),
                    contribution: ContributionId::new(
                        DEFAULT_ROOT_CONTRIBUTION
                    ),
                })
            );
            assert_eq!(
                runner.state().root_archive_digest(),
                Some(forked.verified.digest())
            );

            let observed = collect_surface_inventory(
                &mut runner,
                platform,
                Some(&forked.marker),
            );
            verify_fork_inventory(
                &package_id,
                &baseline_by_platform[platform.label()],
                &observed,
            )
            .unwrap_or_else(|err| {
                panic!("{package_id} ({}): {err}", platform.label())
            });

            // Original bundled root remains available as the trusted recovery choice.
            runner.state_mut().recover_client_release(false);
            runner.invalidate();
            runner.settle();
            assert_eq!(runner.root(), Choice::Bundled);
            assert!(
                !has_visible_text(&runner, &forked.marker),
                "fork helper marker must disappear after recovery"
            );

            runner
                .state_mut()
                .install_default_luau_root(&baseline_verified)
                .expect("original heiko-default-root remains trusted recovery choice");
            runner.invalidate();
            runner.settle();
            assert_eq!(
                runner.root(),
                Choice::Installed(ClientContribution {
                    api: ApiVersion::V1,
                    package: PackageId::new(DEFAULT_ROOT_PACKAGE),
                    contribution: ContributionId::new(
                        DEFAULT_ROOT_CONTRIBUTION
                    ),
                })
            );
            assert!(!has_visible_text(&runner, &forked.marker));
        }
    }

    let binary_hash_after = current_binary_digest();
    assert_eq!(
        binary_hash_before, binary_hash_after,
        "reinstalling forked presentation packages must leave the binary hash unchanged"
    );
}

#[test]
fn client_public_bundle_fork_rejects_reserved_id_sdk_symbol_and_silent_delegation()
 {
    let home = tempfile::tempdir().expect("create disposable fault home");
    let host = ReplicaId::from_bytes([0x43; 16]);
    let baseline_verified = pack_directory(&bundled_source_dir());

    let package_id =
        format!("fork-fault-{}", &Uuid::new_v4().simple().to_string()[..12]);
    let marker = format!("fault-marker-{package_id}");
    let forked =
        copy_and_fork_bundled_package(home.path(), &package_id, &marker);

    // Fault 1: Gate one SDK symbol to the reserved `heiko-default-root` ID only
    // and assert the audit fails naming the affected symbol.
    let public_sdk_symbols = [
        "heiko.ui.root",
        "heiko.ui.replace.composer",
        "heiko.ui.window",
        "heiko.ui.split",
        "heiko.ui.with_header",
        "heiko.ui.with_footer",
        "heiko.ui.virtual_list",
    ];
    verify_sdk_symbols_for_package(
        &package_id,
        &public_sdk_symbols,
        &BTreeSet::new(),
    )
    .expect("all public SDK symbols must be available to fresh package IDs");

    let gated_symbol = "heiko.ui.window";
    let faulted_gate = BTreeSet::from([gated_symbol]);
    let symbol_err = verify_sdk_symbols_for_package(
        &package_id,
        &public_sdk_symbols,
        &faulted_gate,
    )
    .expect_err("gating an SDK symbol to heiko-default-root must fail");
    assert!(
        symbol_err.contains(gated_symbol)
            && symbol_err.contains(DEFAULT_ROOT_PACKAGE),
        "error must name affected symbol and reserved ID, got: {symbol_err}"
    );

    // Collect real baseline and forked inventories on desktop.
    let mut base_runner = build_workspace_runner(
        Platform::Desktop,
        host,
        &home.path().join("fault-base-consent"),
    );
    base_runner
        .state_mut()
        .install_default_luau_root(&baseline_verified)
        .expect("install baseline");
    base_runner.invalidate();
    base_runner.settle();
    let baseline_inventory =
        collect_surface_inventory(&mut base_runner, Platform::Desktop, None);

    let notice = release_notice_for(host, 1, &forked.verified, BTreeMap::new());
    let mut fork_runner = build_workspace_runner(
        Platform::Desktop,
        host,
        &home.path().join("fault-fork-consent"),
    );
    announce_release(&mut fork_runner, host, notice.clone(), 1);
    fork_runner
        .click("client-consent-once")
        .expect("approve fork");
    wait_for_consent_save(&mut fork_runner, "approve fault-test fork");
    let staged = fork_runner
        .state()
        .stage_release_root(&forked.verified, &notice)
        .expect("stage fork");
    fork_runner.state_mut().publish_staged_release(staged);
    fork_runner.invalidate();
    fork_runner.settle();
    let mut forked_inventory = collect_surface_inventory(
        &mut fork_runner,
        Platform::Desktop,
        Some(&forked.marker),
    );
    verify_fork_inventory(&package_id, &baseline_inventory, &forked_inventory)
        .expect("clean fork inventory passes before fault injection");

    // Fault 2: Copied package silently delegates one screen to `heiko-default-root`
    // -> must fail naming the affected surface.
    let workspace_entry = forked_inventory
        .iter_mut()
        .find(|entry| entry.route_key == "route::workspace")
        .expect("workspace entry in inventory");
    workspace_entry.owner = ObservedOwner::Package {
        package: DEFAULT_ROOT_PACKAGE.to_owned(),
        contribution: DEFAULT_ROOT_CONTRIBUTION.to_owned(),
    };
    let delegation_err = verify_fork_inventory(
        &package_id,
        &baseline_inventory,
        &forked_inventory,
    )
    .expect_err("silent delegation to heiko-default-root must fail");
    assert!(
        delegation_err.contains("workspace/overview")
            && delegation_err.contains("route::workspace")
            && delegation_err.contains(DEFAULT_ROOT_PACKAGE),
        "error must name affected surface and reserved package, got: {delegation_err}"
    );
}

#[test]
fn client_public_bundle_fork_recovers_on_denied_permission_without_auto_grant()
{
    let home = tempfile::tempdir().expect("create disposable denial home");
    let host = ReplicaId::from_bytes([0x44; 16]);
    let consent_dir = home.path().join("consent");
    let baseline_verified = pack_directory(&bundled_source_dir());

    // First approve `heiko-default-root` on this device to prove prior consent
    // for the bundled identity is NEVER inherited by a forked package ID.
    let baseline_notice =
        release_notice_for(host, 1, &baseline_verified, BTreeMap::new());
    {
        let mut prior =
            build_workspace_runner(Platform::Desktop, host, &consent_dir);
        announce_release(&mut prior, host, baseline_notice, 1);
        prior
            .click("client-consent-follow")
            .expect("record prior follow consent for heiko-default-root");
        wait_for_consent_save(&mut prior, "save baseline follow consent");
        assert_eq!(
            prior.state().client_release_approval(),
            Some(Approval::AllowedFollow)
        );
    }

    let package_id =
        format!("fork-denied-{}", &Uuid::new_v4().simple().to_string()[..12]);
    let marker = format!("denied-marker-{package_id}");
    let forked =
        copy_and_fork_bundled_package(home.path(), &package_id, &marker);

    // Announce the forked package requesting explicit service permissions.
    let (services, grants) =
        service_pin_for_permission_test(&PackageId::new(&package_id));
    assert!(
        !grants.is_empty(),
        "permission denial test must request at least one service grant"
    );
    let denied_notice = release_notice_for(host, 2, &forked.verified, services);

    let mut runner =
        build_workspace_runner(Platform::Desktop, host, &consent_dir);
    announce_release(&mut runner, host, denied_notice.clone(), 2);

    assert_eq!(
        runner.state().client_release_approval(),
        Some(Approval::NeedsDecision),
        "forked package must never inherit prior consent or auto-grant"
    );
    assert!(
        has_key(&runner, "client-consent-dialog"),
        "native consent prompt must be shown for requested permissions"
    );
    assert!(
        has_visible_text(&runner, &format!("{package_id}.notes")),
        "consent prompt must display the requested service permission"
    );

    // Deny the requested permission via the native consent control.
    runner
        .click("client-consent-deny")
        .expect("deny requested permission");
    wait_for_consent_save(&mut runner, "persist permission denial");

    assert_eq!(
        runner.state().client_release_approval(),
        Some(Approval::Denied),
        "denial must be persisted without auto-grant"
    );
    assert_eq!(
        runner.root(),
        Choice::Bundled,
        "denying a requested permission must recover cleanly to trusted native root"
    );
    assert!(
        !has_visible_text(&runner, &forked.marker),
        "denied fork must never activate or render its helper marker"
    );

    // Reopen a fresh window against the same consent store and re-announce:
    // denial must persist with zero automatic grant.
    let mut reopened =
        build_workspace_runner(Platform::Desktop, host, &consent_dir);
    announce_release(&mut reopened, host, denied_notice.clone(), 3);
    assert_eq!(
        reopened.state().client_release_approval_for(&denied_notice),
        Approval::Denied
    );
    assert!(
        !has_key(&reopened, "client-consent-dialog"),
        "already-denied release digest must remain denied without re-granting"
    );
    assert_eq!(reopened.root(), Choice::Bundled);

    // Trusted bundled root remains selectable for clean recovery.
    reopened
        .state_mut()
        .install_default_luau_root(&baseline_verified)
        .expect("trusted bundled root remains available after fork denial");
    reopened.invalidate();
    reopened.settle();
    assert_eq!(
        reopened.root(),
        Choice::Installed(ClientContribution {
            api: ApiVersion::V1,
            package: PackageId::new(DEFAULT_ROOT_PACKAGE),
            contribution: ContributionId::new(DEFAULT_ROOT_CONTRIBUTION),
        })
    );
}
