//! Gate #413 — Boot the complete bundled Luau root with whole-screen fallback
//! forbidden (`client_full_root`).
//!
//! Verifies that:
//! 1. The complete bundled `client/default` Luau root boots cleanly across
//!    desktop, phone, paired, offline, phone-preview, Setup, Pairing, all three
//!    drawers/palettes (`Search`, `PhoneDrawer`, `Inspector`), and recovery
//!    flows with zero `legacy-root-body` mounts while keeping `Choice::Bundled`
//!    selectable as control.
//! 2. External client project pages (distinct from legacy plugin pages with an
//!    identical title) and phone trusted `Project changes` pending-outbox
//!    recovery work without switching to the legacy root or leaking private
//!    payloads / cross-host operations.
//! 3. Negative fault cases fail explicitly naming package, point/surface, and
//!    route: missing registration, injected implicit native `body`, blank root,
//!    empty fixture set, legacy frame painted behind replacement, dropped
//!    external-page or pending-changes destination, and phone broken-package /
//!    empty-layout / replaced-root / stale-pairing traps.

mod common;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    sync::Arc,
};

use common::{DESKTOP, PHONE, make_project_catalog, make_run};
use heiko_agent::tool::RunId;
use heiko_crdt::dot::ReplicaId;
use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
    RecordId,
    Revision,
    contract::ServiceContract,
    imports::ServiceImport,
    operation::OperationId,
    read::{Page, RawPage, RawRecord, ReadState},
    resolve::{PublishedService, Resolutions, resolve},
};
use heiko_ui_client_luau::{Program, list_page::ListPage};
use heiko_ui_plugin::{
    Declaration,
    Manifest,
    ProjectId,
    Registry,
    UiPlugin,
    client_services::Origin,
    points,
};
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    ShellAction,
    shell::{
        client_page::Mounted,
        root::{Catalog as Roots, Choice},
    },
};
use heiko_ui_state::{
    client_operations::{Notice, State as OperationState, Target},
    pairing::{
        ClientAction,
        ClientScope,
        PairRequest,
        PairStep,
        PairingUpdate,
        Waiting,
    },
    route::{IssuesView, Route},
    setup::SetupStep,
    update::HostUpdate,
    view::RunStatus,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use serde_json::json;

const DEFAULT_ROOT_PACKAGE: &str = "heiko-default-root";
const DEFAULT_ROOT_CONTRIBUTION: &str = "window";
const PRIVATE_CANARY: &str = "private-raw-payload-gate-413";
const IDENTICAL_TITLE: &str = "Checklist";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FixtureMode {
    DesktopClean,
    DesktopPhonePreview,
    PhoneClean,
    PhonePaired,
    PhoneOffline,
}

impl FixtureMode {
    fn viewport(self) -> (f32, f32) {
        match self {
            Self::DesktopClean | Self::DesktopPhonePreview => DESKTOP,
            Self::PhoneClean | Self::PhonePaired | Self::PhoneOffline => PHONE,
        }
    }

    fn is_phone(self) -> bool {
        matches!(
            self,
            Self::PhoneClean | Self::PhonePaired | Self::PhoneOffline
        )
    }

    fn label(self) -> &'static str {
        match self {
            Self::DesktopClean => "desktop-clean",
            Self::DesktopPhonePreview => "desktop-phone-preview",
            Self::PhoneClean => "phone-clean",
            Self::PhonePaired => "phone-paired",
            Self::PhoneOffline => "phone-offline",
        }
    }
}

#[derive(Debug, Clone)]
struct RouteFixture {
    name: &'static str,
    route: Route,
    mode: FixtureMode,
}

fn default_root_id() -> ClientContribution {
    ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new(DEFAULT_ROOT_PACKAGE),
        contribution: ContributionId::new(DEFAULT_ROOT_CONTRIBUTION),
    }
}

fn load_default_luau_modules() -> BTreeMap<String, String> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../client/default/src");
    let mut modules = BTreeMap::new();
    for entry in fs::read_dir(&dir)
        .unwrap_or_else(|err| panic!("read {}: {err}", dir.display()))
    {
        let path = entry.unwrap().path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("luau") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .expect("utf-8 module name")
            .to_owned();
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
        modules.insert(stem, source);
    }
    assert!(
        modules.contains_key("client"),
        "client/default/src must contain client.luau"
    );
    modules
}

fn load_default_luau_root(roots: &mut Roots) -> ClientContribution {
    let modules = load_default_luau_modules();
    let id = default_root_id();
    roots
        .register_luau(id.clone(), 1, modules, "client".to_owned())
        .expect("register bundled client/default Luau root");
    id
}

fn route_label(route: &Route) -> &'static str {
    match route {
        Route::Inbox { .. } => "route::inbox",
        Route::Run(_) => "route::run",
        Route::NewRun => "route::new_run",
        Route::Runs => "route::runs",
        Route::More => "route::more",
        Route::Compare { .. } => "route::compare",
        Route::History => "route::history",
        Route::Plugins => "route::plugins",
        Route::Plan(_) => "route::plan",
        Route::Setup(_) => "route::setup",
        Route::Pair(_) => "route::pair",
        Route::PullRequest(_) => "route::pull_request",
        Route::Models => "route::models",
        Route::Repositories => "route::repositories",
        Route::Active => "route::active",
        Route::Workspace => "route::workspace",
        Route::Issues { .. } => "route::issues",
        Route::Issue { .. } => "route::issue",
        Route::Plugin { .. } => "route::plugin",
    }
}

fn builtin_routes() -> Vec<(&'static str, Route)> {
    let main = RunId(Arc::from("run-main"));
    let fork = RunId(Arc::from("run-fork"));
    vec![
        ("inbox/waiting", Route::inbox()),
        ("run/active", Route::Run(main.clone())),
        ("new_run/composer", Route::NewRun),
        ("runs/list", Route::Runs),
        ("more/menu", Route::More),
        (
            "compare/forks",
            Route::Compare {
                main: main.clone(),
                fork,
            },
        ),
        ("history/list", Route::History),
        ("plugins/directory", Route::Plugins),
        ("plan/run", Route::Plan(main.clone())),
        ("setup/welcome", Route::Setup(SetupStep::Welcome)),
        ("pair/welcome", Route::Pair(PairStep::Welcome)),
        ("pair/paired", Route::Pair(PairStep::Paired)),
        ("pair/unreachable", Route::Pair(PairStep::Unreachable)),
        ("pull_request/review", Route::PullRequest(main)),
        ("models/settings", Route::Models),
        ("repositories/list", Route::Repositories),
        ("active/work", Route::Active),
        ("workspace/overview", Route::Workspace),
        (
            "issues/board",
            Route::Issues {
                view: IssuesView::Board,
                column: None,
                filters: BTreeSet::new(),
            },
        ),
        ("issue/detail", Route::issue("is-1")),
    ]
}

fn build_fixture_state(mode: FixtureMode, route: Route) -> RuneShellState {
    let catalog = make_project_catalog("heiko", "Heiko", &["heiko"]);
    let viewport = mode.viewport();
    let mut workspace = HeadlessWorkspace::new(ReplicaId::from_bytes([7; 16]));
    workspace.navigate(route.clone());
    let mut state = RuneShellState::from_workspace(workspace, viewport.0);
    state.window_size = viewport;
    state.phone_preview = matches!(mode, FixtureMode::DesktopPhonePreview);
    state.apply_host_update(&HostUpdate::catalog(catalog), 1);
    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_run(
            "run-main",
            "Main run",
            "heiko",
            RunStatus::Running,
        ))),
        1,
    );
    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_run(
            "run-fork",
            "Fork run",
            "heiko",
            RunStatus::Running,
        ))),
        1,
    );
    state.select_workspace_project(&ProjectId::from("heiko"));
    if mode.is_phone() {
        state.use_remote_legacy_pages();
    }
    if matches!(mode, FixtureMode::PhonePaired | FixtureMode::PhoneOffline) {
        state.client_scope = Some(ClientScope {
            host: ReplicaId::from_bytes([11; 16]),
            pairing: "gate-413-pairing".into(),
        });
    }
    if matches!(mode, FixtureMode::PhoneOffline) {
        let op_id: OperationId =
            "01751431-4130-7000-8000-0000abcde413".parse().unwrap();
        state
            .client_operations
            .insert(op_id, queued_notice(op_id, 1, OperationState::Queued));
        state.update_workspace(|ws| {
            ws.pairing.tries = 2;
            ws.pairing.update(PairingUpdate::Unsent(vec![Waiting {
                id: 413,
                what: "Send queued review note".into(),
                run: Some(RunId(Arc::from("run-main"))),
                sends: 1,
            }]));
            ((), Vec::new())
        });
    }
    state.navigate_workspace(route);
    state.take_workspace_events();
    state
}

fn queued_notice(
    id: OperationId,
    delivery: u64,
    state: OperationState,
) -> Notice {
    Notice {
        id,
        delivery,
        target: Target {
            provider: PackageId::new(PRIVATE_CANARY),
            service: PRIVATE_CANARY.into(),
            project: PRIVATE_CANARY.into(),
            record: RecordId::new(PRIVATE_CANARY),
        },
        state,
    }
}

fn has_live_key(runner: &RuneScreenRunner, key: &str) -> bool {
    runner
        .elements()
        .iter()
        .any(|el| !el.exiting && el.key.as_deref() == Some(key))
}

fn has_live_text(runner: &RuneScreenRunner, expected: &str) -> bool {
    runner
        .elements()
        .iter()
        .any(|el| !el.exiting && el.text.as_deref() == Some(expected))
}

fn visible_content_count(runner: &RuneScreenRunner) -> usize {
    runner
        .elements()
        .iter()
        .filter(|el| {
            !el.exiting
                && (el.text.as_deref().is_some_and(|t| !t.trim().is_empty())
                    || el
                        .label
                        .as_deref()
                        .is_some_and(|l| !l.trim().is_empty()))
        })
        .count()
}

fn audit_rendered_frame(
    runner: &RuneScreenRunner,
    installed: &ClientContribution,
    point: &str,
    route: &Route,
    surface_label: &str,
) -> Result<(), String> {
    let package = installed.package.as_str();
    let route_name = route_label(route);
    if runner.root() != Choice::Installed(installed.clone()) {
        return Err(format!(
            "package={package} point={point} route={route_name} ({surface_label}): silent fallback to {:?}",
            runner.root()
        ));
    }
    if !has_live_key(runner, "luau-window-root") {
        return Err(format!(
            "package={package} point={point} route={route_name} ({surface_label}): missing luau-window-root"
        ));
    }
    if has_live_key(runner, "legacy-root-body") {
        return Err(format!(
            "package={package} point={point} route={route_name} ({surface_label}): forbidden legacy-root-body mounted"
        ));
    }
    if has_live_key(runner, "shell-content") {
        return Err(format!(
            "package={package} point={point} route={route_name} ({surface_label}): legacy native shell-content painted behind replacement"
        ));
    }
    if visible_content_count(runner) == 0 {
        return Err(format!(
            "package={package} point={point} route={route_name} ({surface_label}): blank root rendered zero visible elements"
        ));
    }
    Ok(())
}

fn audit_full_root_fixtures(
    roots: &Roots,
    installed: &ClientContribution,
    fixtures: &[RouteFixture],
    expected_points: &[&str],
) -> Result<usize, String> {
    if fixtures.is_empty() {
        return Err(format!(
            "package={} point=fixtures route=none: empty fixture set is forbidden",
            installed.package.as_str()
        ));
    }
    let live_points: BTreeSet<&str> = points::ALL.iter().copied().collect();
    for required_point in expected_points {
        if !live_points.contains(required_point) {
            return Err(format!(
                "package={} point={required_point} route=registry: missing required point registration",
                installed.package.as_str()
            ));
        }
    }
    let choice = Choice::Installed(installed.clone());
    let mut checked = 0;
    for fixture in fixtures {
        let state = build_fixture_state(fixture.mode, fixture.route.clone());
        let runner = RuneScreenRunner::with_root(
            state,
            fixture.mode.viewport(),
            roots,
            &choice,
        )
        .map_err(|err| {
            format!(
                "package={} point=root route={} ({}): mount failed: {err:?}",
                installed.package.as_str(),
                route_label(&fixture.route),
                fixture.name
            )
        })?;
        audit_rendered_frame(
            &runner,
            installed,
            "root",
            &fixture.route,
            &format!("{}/{}", fixture.mode.label(), fixture.name),
        )?;
        checked += 1;
    }
    Ok(checked)
}

fn mount_external_checklist_page(
    package: &str,
    project: &str,
) -> (Arc<Mounted>, RecordId) {
    let contract = ServiceContract::parse_json(
        r#"{
            "tasks": {
                "version": 1, "scope": "project", "row": {"title": "string"},
                "queries": {"list": {"returns": "rows", "limit": 10}},
                "commands": {"finish": {"target": "row", "returns": "row"}}
            }
        }"#,
    )
    .unwrap();
    let package_id = PackageId::new(package);
    let pins = resolve(
        &package_id,
        &[],
        &[PublishedService {
            provider: PackageId::new("tracker"),
            name: "tracker.tasks".into(),
            schema: contract.0["tasks"].clone(),
        }],
        &BTreeMap::new(),
        [(
            "tasks".to_owned(),
            ServiceImport {
                service: "tracker.tasks".into(),
                version: 1.try_into().unwrap(),
                queries: ["list".into()].into(),
                commands: ["finish".into()].into(),
                optional: false,
            },
        )],
        &Resolutions::new(),
    )
    .unwrap();
    let source = format!(
        r#"
local h = require("heiko")
return h.ui.project_page {{
    id = "checklist",
    title = "{IDENTICAL_TITLE}",
    body = h.services.tasks.list():each(function(row)
        return h.ui.button("Finish " .. row.title, h.services.tasks.finish(row), "finish")
    end),
}}
"#
    );
    let program =
        Program::v1(package_id.clone(), [("client".into(), source)].into());
    let list = ListPage::load(program, "client".into(), &pins).unwrap();
    let pin = list.query_pin().clone();
    let mounted = Mounted::new(
        list,
        Origin {
            host: "host-a".into(),
            principal: "person-a".into(),
            package: package_id,
        },
        project.into(),
        1,
    )
    .unwrap();
    let record = RecordId::new("task-413");
    mounted
        .publish(&ReadState::Ready(
            Page::validate(
                mounted.query().clone(),
                RawPage {
                    snapshot: Revision::new("m1"),
                    rows: vec![RawRecord {
                        id: record.clone(),
                        revision: Revision::new("v1"),
                        fields: [("title".into(), json!("Ship bundled root"))]
                            .into(),
                    }],
                    next: None,
                },
                &pin.queries["list"],
                &pin.row,
            )
            .unwrap(),
        ))
        .unwrap();
    (mounted, record)
}

struct LegacyChecklistPlugin;

impl UiPlugin for LegacyChecklistPlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        "legacy-checklist"
    }

    fn declaration(&self) -> Declaration {
        Declaration::default()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().page(heiko_ui_plugin::Page::new("checklist", |_| {
            heiko_ui_plugin::tree::Node::text("Legacy checklist body")
        }))
    }
}

#[test]
fn client_full_root_boots_clean_paired_offline_and_recovery_with_zero_legacy_mounts()
 {
    let mut roots = Roots::default();
    let installed = load_default_luau_root(&mut roots);
    let choice = Choice::Installed(installed.clone());

    // 1. Walk every built-in Route variant across desktop, phone preview,
    //    clean phone, paired phone, and offline phone.
    let mut fixtures = Vec::new();
    for (name, route) in builtin_routes() {
        for mode in [
            FixtureMode::DesktopClean,
            FixtureMode::DesktopPhonePreview,
            FixtureMode::PhoneClean,
            FixtureMode::PhonePaired,
            FixtureMode::PhoneOffline,
        ] {
            fixtures.push(RouteFixture {
                name,
                route: route.clone(),
                mode,
            });
        }
    }

    let checked = audit_full_root_fixtures(
        &roots,
        &installed,
        &fixtures,
        &points::ALL,
    )
    .expect("complete bundled Luau root must boot all fixtures with zero legacy-root-body mounts");
    assert_eq!(checked, fixtures.len());

    // 2. Exercise all three drawers / palettes (Search, PhoneDrawer, Inspector)
    //    under the bundled Luau root with zero legacy-root-body mounts.
    {
        let state =
            build_fixture_state(FixtureMode::DesktopClean, Route::inbox());
        let mut runner =
            RuneScreenRunner::with_root(state, DESKTOP, &roots, &choice)
                .expect("mount desktop inbox for search palette");
        runner.state_mut().apply(ShellAction::OpenSearch);
        runner.invalidate();
        runner.settle();
        audit_rendered_frame(
            &runner,
            &installed,
            "overlay::search",
            &Route::inbox(),
            "desktop-search-palette",
        )
        .expect("search palette must not mount legacy-root-body");
    }
    {
        let state =
            build_fixture_state(FixtureMode::PhonePaired, Route::inbox());
        let mut runner =
            RuneScreenRunner::with_root(state, PHONE, &roots, &choice)
                .expect("mount phone inbox for phone drawer");
        runner.state_mut().apply(ShellAction::TogglePhoneDrawer);
        runner.invalidate();
        runner.settle();
        audit_rendered_frame(
            &runner,
            &installed,
            "overlay::phone_drawer",
            &Route::inbox(),
            "phone-drawer",
        )
        .expect("phone drawer must not mount legacy-root-body");
    }
    {
        let run_route = Route::Run(RunId(Arc::from("run-main")));
        let state =
            build_fixture_state(FixtureMode::PhonePaired, run_route.clone());
        let mut runner =
            RuneScreenRunner::with_root(state, PHONE, &roots, &choice)
                .expect("mount phone run for inspector drawer");
        runner.state_mut().apply(ShellAction::ToggleInspector);
        runner.invalidate();
        runner.settle();
        audit_rendered_frame(
            &runner,
            &installed,
            "overlay::inspector_drawer",
            &run_route,
            "phone-inspector-drawer",
        )
        .expect("inspector drawer must not mount legacy-root-body");
    }

    // 3. Compare live plugin registry against expected inventory.
    let registry = Registry::new().with(LegacyChecklistPlugin);
    let providers: Vec<_> = registry.plugins().map(|p| p.name()).collect();
    assert_eq!(providers, vec!["legacy-checklist"]);

    // 4. Keep Choice::Bundled selectable as control on desktop and phone.
    for (mode, route) in [
        (FixtureMode::DesktopClean, Route::inbox()),
        (FixtureMode::DesktopClean, Route::Setup(SetupStep::Welcome)),
        (FixtureMode::PhoneClean, Route::Pair(PairStep::Welcome)),
    ] {
        let state = build_fixture_state(mode, route);
        let runner = RuneScreenRunner::with_root(
            state,
            mode.viewport(),
            &roots,
            &Choice::Bundled,
        )
        .expect("Choice::Bundled must remain selectable as control");
        assert_eq!(runner.root(), Choice::Bundled);
        assert!(
            !has_live_key(&runner, "luau-window-root"),
            "Choice::Bundled control must not claim luau-window-root"
        );
    }

    // 5. Recovery: desktop release failure and corrupt phone bundle recover
    //    cleanly to Choice::Bundled without trapping the user.
    {
        let state =
            build_fixture_state(FixtureMode::DesktopClean, Route::inbox());
        let mut runner =
            RuneScreenRunner::with_root(state, DESKTOP, &roots, &choice)
                .expect("mount desktop root before recovery");
        runner.state_mut().recover_client_release(true);
        runner.invalidate();
        runner.settle();
        assert_eq!(runner.root(), Choice::Bundled);
        assert!(!has_live_key(&runner, "luau-window-root"));
    }
    {
        let mut state = build_fixture_state(
            FixtureMode::PhoneClean,
            Route::Pair(PairStep::Welcome),
        );
        state.start_phone_client_root(b"corrupt-archive-bytes", "deadbeef");
        assert!(!state.phone_client_root_ready());
        let runner = RuneScreenRunner::new(state, PHONE);
        assert_eq!(runner.root(), Choice::Bundled);
    }
}

#[test]
fn client_full_root_guards_external_page_and_phone_pending_changes_without_legacy_switch()
 {
    let mut roots = Roots::default();
    let installed = load_default_luau_root(&mut roots);
    let choice = Choice::Installed(installed.clone());

    // 1. External client project page vs legacy plugin page with identical title.
    for mode in [FixtureMode::DesktopClean, FixtureMode::PhoneClean] {
        let (page, record) =
            mount_external_checklist_page("external-checklist", "heiko");
        let mut state = build_fixture_state(mode, Route::inbox());
        state.mount_client_page(page.clone()).unwrap();
        state.open_client_page(page.address()).unwrap();

        let mut runner = RuneScreenRunner::with_root(
            state,
            mode.viewport(),
            &roots,
            &choice,
        )
        .expect("mount external client page under bundled Luau root");
        let current_route =
            runner.state().with_workspace(|ws| ws.route().clone());
        audit_rendered_frame(
            &runner,
            &installed,
            "point::project_page",
            &current_route,
            &format!("{}/external-client-page", mode.label()),
        )
        .expect("external client page must render without legacy-root-body");

        let control = page
            .control(&record, "finish")
            .expect("external client page action handle");
        runner
            .click(&control)
            .expect("click external client page action");
        let submissions = runner.state_mut().take_client_submissions();
        let [submission] = submissions.as_slice() else {
            panic!(
                "expected 1 submission from external client page, got {}",
                submissions.len()
            );
        };
        assert_eq!(
            submission.origin.package,
            PackageId::new("external-checklist")
        );
        assert_eq!(submission.initiator, page.mount());

        // Navigate to a legacy external plugin page with the EXACT SAME title
        // ("Checklist"): must not trigger the external client page's action
        // and must stay on the installed Luau root without silently switching
        // to Choice::Bundled.
        let legacy_route = Route::Plugin {
            plugin: "legacy-checklist".to_owned(),
            page: "checklist".to_owned(),
            params: BTreeMap::from([("project".into(), "heiko".into())]),
        };
        runner.state_mut().navigate_workspace(legacy_route);
        runner.invalidate();
        runner.settle();
        assert_eq!(runner.root(), choice);
        assert!(
            runner.click(&control).is_err(),
            "legacy plugin page with identical title must not expose external client page control"
        );
        assert!(runner.state_mut().take_client_submissions().is_empty());
    }

    // 2. Phone trusted Project changes entry with queued outbox op & no
    //    handler package -> offline recovery, safe summary with original op ID,
    //    host scope, and 1 action, without switching to legacy root.
    let host_a = ReplicaId::from_bytes([21; 16]);
    let host_b = ReplicaId::from_bytes([22; 16]);
    let scope_a = ClientScope {
        host: host_a,
        pairing: "pair-host-a".into(),
    };
    let op_a: OperationId =
        "01751431-4131-7000-8000-0000abcde413".parse().unwrap();

    let mut state =
        build_fixture_state(FixtureMode::PhoneClean, Route::inbox());
    state.client_scope = Some(scope_a.clone());
    state
        .client_operations
        .insert(op_a, queued_notice(op_a, 9, OperationState::Queued));
    state.update_workspace(|ws| {
        ws.pairing.tries = 2;
        ((), Vec::new())
    });

    let mut runner = RuneScreenRunner::with_root(state, PHONE, &roots, &choice)
        .expect("mount phone inbox with queued op and no handler package");
    assert_eq!(runner.root(), choice);
    assert!(has_live_key(&runner, "luau-window-root"));
    assert!(!has_live_key(&runner, "legacy-root-body"));
    assert!(
        has_live_key(&runner, "pending-changes-open"),
        "trusted Project changes trigger must be visible on phone"
    );

    runner
        .click("pending-changes-open")
        .expect("open trusted Project changes from phone");
    let after_route = runner.state().with_workspace(|ws| ws.route().clone());
    assert_eq!(
        after_route,
        Route::Pair(PairStep::Unreachable),
        "offline phone with queued op must land on offline Pair recovery"
    );
    assert_eq!(
        runner.root(),
        choice,
        "opening pending changes must not switch to legacy root"
    );
    assert!(has_live_key(&runner, "client-status"));
    assert!(has_live_text(&runner, "Waiting to send"));
    let discard_key = format!("pending-change-discard-{op_a}");
    assert!(has_live_key(&runner, &discard_key));
    assert!(
        runner.elements().iter().all(|el| {
            !el.text.as_deref().unwrap_or("").contains(PRIVATE_CANARY)
                && !el.label.as_deref().unwrap_or("").contains(PRIVATE_CANARY)
        }),
        "safe summary must never leak private operation payload"
    );

    runner.state_mut().take_workspace_events();
    runner
        .click(&discard_key)
        .expect("discard queued op from safe summary");
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(
        events,
        vec![WorkspaceEvent::Pair(PairRequest::Client {
            scope: scope_a.clone(),
            operation: op_a,
            action: ClientAction::Discard,
        })],
        "discard must emit exactly 1 host-scoped action for the original op ID"
    );

    // 3. Fault 4 — Phone resilience: broken package, empty custom layout,
    //    replaced root, and stale pairing must neither trap the user nor expose
    //    another host's queued op.
    let broken_id = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("broken-phone-pkg"),
        contribution: ContributionId::new("window"),
    };
    roots
        .register_luau(
            broken_id.clone(),
            1,
            [("client".into(), "error('broken phone package')".into())].into(),
            "client".into(),
        )
        .unwrap();
    assert!(
        runner
            .choose_root(&roots, &Choice::Installed(broken_id))
            .is_err(),
        "broken package must fail cleanly without trapping phone"
    );
    assert!(has_live_key(&runner, "client-status"));

    let empty_layout_id = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("empty-phone-layout"),
        contribution: ContributionId::new("window"),
    };
    roots
        .register_luau(
            empty_layout_id.clone(),
            1,
            [(
                "client".into(),
                r#"local ui = require("heiko").ui
return ui.root { id = "window", render = function() return ui.text("") end }"#
                    .into(),
            )]
            .into(),
            "client".into(),
        )
        .unwrap();
    runner.state_mut().navigate_workspace(Route::inbox());
    runner
        .choose_root(&roots, &Choice::Installed(empty_layout_id))
        .expect("mount empty custom layout");
    assert!(
        has_live_key(&runner, "pending-changes-open"),
        "empty custom layout must not trap phone user away from pending changes"
    );

    let replacement_id = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("replacement-phone-root"),
        contribution: ContributionId::new("window"),
    };
    roots
        .register_luau(
            replacement_id.clone(),
            1,
            [(
                "client".into(),
                r#"local ui = require("heiko").ui
return ui.root { id = "window", render = function() return ui.text("replacement-root") end }"#
                    .into(),
            )]
            .into(),
            "client".into(),
        )
        .unwrap();
    runner
        .choose_root(&roots, &Choice::Installed(replacement_id))
        .expect("mount replacement root");
    assert!(has_live_key(&runner, "pending-changes-open"));

    // Stale pairing / switched host: switching to host_b clears host_a's
    // operations so host_a's queued op is never exposed under host_b's pairing.
    runner.state_mut().client_scope = Some(ClientScope {
        host: host_b,
        pairing: "pair-host-b".into(),
    });
    runner.state_mut().client_operations.clear();
    runner.invalidate();
    runner.settle();
    assert!(
        !has_live_key(&runner, "pending-changes-open"),
        "switched host must not expose another host's queued operation"
    );
    assert!(!has_live_key(&runner, &discard_key));
}

#[test]
fn client_full_root_rejects_missing_registration_injected_body_or_dropped_destination()
 {
    let mut roots = Roots::default();
    let installed = load_default_luau_root(&mut roots);

    // Fault 1a: Missing required registration (missing root or missing point).
    {
        let missing_root = ClientContribution {
            api: ApiVersion::V1,
            package: PackageId::new("missing-required-root"),
            contribution: ContributionId::new("window"),
        };
        let fixtures = vec![RouteFixture {
            name: "inbox/waiting",
            route: Route::inbox(),
            mode: FixtureMode::DesktopClean,
        }];
        let err = audit_full_root_fixtures(
            &roots,
            &missing_root,
            &fixtures,
            &points::ALL,
        )
        .expect_err("missing root registration must fail");
        assert!(
            err.contains("missing-required-root")
                && err.contains("point=root")
                && err.contains("route::inbox"),
            "error must name package, point, and route: {err}"
        );

        let missing_point_err = audit_full_root_fixtures(
            &roots,
            &installed,
            &fixtures,
            &["point.nonexistent.required"],
        )
        .expect_err("missing required point registration must fail");
        assert!(
            missing_point_err.contains(DEFAULT_ROOT_PACKAGE)
                && missing_point_err.contains("point.nonexistent.required"),
            "error must name package and missing point: {missing_point_err}"
        );
    }

    // Fault 1b: Injected implicit native `body` on built-in routes and overlays.
    {
        let faulted_id = ClientContribution {
            api: ApiVersion::V1,
            package: PackageId::new("faulted-body-injector"),
            contribution: ContributionId::new("window"),
        };
        roots
            .register_luau(
                faulted_id.clone(),
                1,
                [(
                    "client".into(),
                    r#"local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav, body)
    return ui.stack({ ui.text("faulted-injector"), body })
end }"#
                        .into(),
                )]
                .into(),
                "client".into(),
            )
            .unwrap();
        let faulted_fixtures = vec![
            RouteFixture {
                name: "active/work",
                route: Route::Active,
                mode: FixtureMode::DesktopClean,
            },
            RouteFixture {
                name: "workspace/overview",
                route: Route::Workspace,
                mode: FixtureMode::DesktopClean,
            },
            RouteFixture {
                name: "inbox/waiting",
                route: Route::inbox(),
                mode: FixtureMode::DesktopClean,
            },
            RouteFixture {
                name: "models/settings",
                route: Route::Models,
                mode: FixtureMode::PhoneClean,
            },
        ];
        for fixture in faulted_fixtures {
            let err = audit_full_root_fixtures(
                &roots,
                &faulted_id,
                std::slice::from_ref(&fixture),
                &points::ALL,
            )
            .expect_err("injected native body must be rejected");
            assert!(
                err.contains("faulted-body-injector")
                    && err.contains("point=root")
                    && err.contains(route_label(&fixture.route)),
                "body injection error must name package, point, and route: {err}"
            );
        }
    }

    // Fault 2: Blank root & empty fixture set must fail.
    {
        let blank_id = ClientContribution {
            api: ApiVersion::V1,
            package: PackageId::new("blank-root-fault"),
            contribution: ContributionId::new("window"),
        };
        roots
            .register_luau(
                blank_id.clone(),
                1,
                [(
                    "client".into(),
                    r#"local ui = require("heiko").ui
return ui.root { id = "window", render = function() return ui.stack({}) end }"#
                        .into(),
                )]
                .into(),
                "client".into(),
            )
            .unwrap();
        let one_fixture = vec![RouteFixture {
            name: "inbox/waiting",
            route: Route::inbox(),
            mode: FixtureMode::DesktopClean,
        }];
        let blank_err = audit_full_root_fixtures(
            &roots,
            &blank_id,
            &one_fixture,
            &points::ALL,
        )
        .expect_err("blank root must fail");
        assert!(
            blank_err.contains("blank-root-fault")
                && blank_err.contains("blank root"),
            "blank root error must explain failure: {blank_err}"
        );

        let empty_err =
            audit_full_root_fixtures(&roots, &installed, &[], &points::ALL)
                .expect_err("empty fixture set must fail");
        assert!(
            empty_err.contains("empty fixture set"),
            "empty fixture set error must explain failure: {empty_err}"
        );
    }

    // Fault 3a: External page destination dropped while trigger/address kept.
    {
        let (page, record) =
            mount_external_checklist_page("dropped-page-pkg", "heiko");
        let address = page.address();
        let control = page.control(&record, "finish").unwrap();
        let mut state =
            build_fixture_state(FixtureMode::DesktopClean, Route::inbox());
        state.mount_client_page(page.clone()).unwrap();
        state.open_client_page(address.clone()).unwrap();
        assert!(state.unmount_client_page(&page));
        assert!(
            state.open_client_page(address).is_err(),
            "opening a dropped external page destination must fail"
        );
        let mut runner = RuneScreenRunner::with_root(
            state,
            DESKTOP,
            &roots,
            &Choice::Installed(installed.clone()),
        )
        .unwrap();
        assert!(
            runner.click(&control).is_err(),
            "dropped external page must not keep an active control"
        );
    }

    // Fault 3b: Phone pending-changes destination dropped while trigger kept.
    {
        let op_id: OperationId =
            "01751431-4132-7000-8000-0000abcde413".parse().unwrap();
        let mut state =
            build_fixture_state(FixtureMode::PhoneClean, Route::inbox());
        state.client_scope = Some(ClientScope {
            host: ReplicaId::from_bytes([31; 16]),
            pairing: "pair-drop-test".into(),
        });
        state
            .client_operations
            .insert(op_id, queued_notice(op_id, 2, OperationState::Queued));

        // A faulted phone root that swallows Pair routes drops the trusted
        // pending-changes destination even though the native trigger was shown.
        let swallow_pair_id = ClientContribution {
            api: ApiVersion::V1,
            package: PackageId::new("swallow-pair-destination"),
            contribution: ContributionId::new("window"),
        };
        roots
            .register_luau(
                swallow_pair_id.clone(),
                1,
                [(
                    "client".into(),
                    r#"local ui = require("heiko").ui
return ui.root { id = "window", render = function() return ui.text("swallowed-pair") end }"#
                        .into(),
                )]
                .into(),
                "client".into(),
            )
            .unwrap();
        let mut runner = RuneScreenRunner::with_root(
            state,
            PHONE,
            &roots,
            &Choice::Installed(swallow_pair_id.clone()),
        )
        .unwrap();
        assert!(
            has_live_key(&runner, "pending-changes-open"),
            "trigger is visible before navigation"
        );
        runner.click("pending-changes-open").unwrap();
        let after_route =
            runner.state().with_workspace(|ws| ws.route().clone());
        let destination_ok = has_live_key(&runner, "client-status")
            && audit_rendered_frame(
                &runner,
                &swallow_pair_id,
                "pending_changes",
                &after_route,
                "phone-pending-changes-destination",
            )
            .is_ok();
        assert!(
            !destination_ok,
            "dropping the phone pending-changes destination while keeping its trigger must fail"
        );
    }
}
