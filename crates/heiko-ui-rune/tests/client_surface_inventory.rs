//! Surface ownership inventory for routes, extension points, bootstrap, and
//! recovery in `heiko-ui-rune`.
//!
//! Companion to `crates/heiko-demo/tests/client_surface_inventory.rs`, which
//! additionally walks every `heiko-demo` fixture screen and every registered
//! production plugin from `heiko-plugins`.

mod common;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    sync::Arc,
};

use common::{DESKTOP, PHONE, make_project_catalog, make_run};
use heiko_agent::tool::RunId;
use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
};
use heiko_ui_plugin::{
    Declaration,
    Link,
    Manifest,
    Page,
    ProjectId,
    Registry,
    UiPlugin,
    points,
    tree::Node,
    view::NavEntry,
};
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    shell::root::{Catalog as Roots, Choice},
};
use heiko_ui_state::{
    pairing::PairStep,
    route::{IssuesView, Route},
    setup::SetupStep,
    update::HostUpdate,
    view::RunStatus,
};
use serde::Serialize;

const DEFAULT_ROOT_PACKAGE: &str = "heiko-default-root";
const DEFAULT_ROOT_CONTRIBUTION: &str = "window";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Owner {
    Package {
        package: String,
        contribution: String,
    },
    NativeAdapter {
        adapter: String,
    },
    NativePrimitive {
        primitive: String,
    },
    PluginProvider {
        plugin: String,
        surface: String,
    },
    ComputerOnly {
        reason: String,
    },
    MissingPhoneWork {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
enum SurfaceDecision {
    LuauPackageOwned,
    TrustedNativePrimitive { primitive: String },
    CompatibilityAdapter { reason: String },
    ComputerOnly { reason: String },
    MissingPhoneWork { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct InventoryEntry {
    kind: String,
    surface: String,
    platform: Platform,
    root_choice: String,
    point_or_subview: String,
    selected_package: Option<String>,
    expected_owner: Owner,
    actual_owner: Owner,
    decision: SurfaceDecision,
    trusted_native_primitive_or_compat_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct InventoryReport {
    schema_version: u32,
    entries: Vec<InventoryEntry>,
}

#[derive(Debug, Clone)]
struct Policy {
    routes: BTreeMap<String, RouteExpectation>,
    points: BTreeMap<String, PointPolicy>,
    plugin_pages: BTreeMap<(String, String), PagePolicy>,
    allow_blanket_plugin_page_exemption: bool,
}

#[derive(Debug, Clone)]
struct RouteExpectation {
    installed_desktop: SurfaceDecision,
    installed_phone: SurfaceDecision,
    bundled_primitive: &'static str,
}

#[derive(Debug, Clone)]
struct PointPolicy {
    desktop: SurfaceDecision,
    phone: SurfaceDecision,
}

#[derive(Debug, Clone)]
struct PagePolicy {
    desktop: SurfaceDecision,
    phone: SurfaceDecision,
}

fn default_root_id() -> ClientContribution {
    ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new(DEFAULT_ROOT_PACKAGE),
        contribution: ContributionId::new(DEFAULT_ROOT_CONTRIBUTION),
    }
}

fn load_default_luau_root(roots: &mut Roots) -> ClientContribution {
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
    let id = default_root_id();
    roots
        .register_luau(id.clone(), 1, modules, "client".to_owned())
        .expect("register bundled client/default Luau root");
    id
}

/// Exhaustive classification key for every top-level [`Route`] variant.
/// Adding a new `Route` variant in `crates/heiko-ui-state/src/route.rs`
/// produces a compile error here until it is classified in the inventory.
fn route_key(route: &Route) -> &'static str {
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

fn sample_routes() -> Vec<(&'static str, Route)> {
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
        (
            "plugin/page",
            Route::Plugin {
                plugin: "inventory-alpha".to_owned(),
                page: "overview".to_owned(),
                params: BTreeMap::from([(
                    "project".to_owned(),
                    "heiko".to_owned(),
                )]),
            },
        ),
    ]
}

fn compat(reason: &str) -> SurfaceDecision {
    SurfaceDecision::CompatibilityAdapter {
        reason: reason.to_owned(),
    }
}

fn native(primitive: &str) -> SurfaceDecision {
    SurfaceDecision::TrustedNativePrimitive {
        primitive: primitive.to_owned(),
    }
}

fn computer_only(reason: &str) -> SurfaceDecision {
    SurfaceDecision::ComputerOnly {
        reason: reason.to_owned(),
    }
}

fn missing_phone(reason: &str) -> SurfaceDecision {
    SurfaceDecision::MissingPhoneWork {
        reason: reason.to_owned(),
    }
}

fn default_policy() -> Policy {
    let mut routes = BTreeMap::new();
    let add = |routes: &mut BTreeMap<String, RouteExpectation>,
               key: &str,
               installed_desktop: SurfaceDecision,
               installed_phone: SurfaceDecision,
               bundled_primitive: &'static str| {
        let prev = routes.insert(
            key.to_owned(),
            RouteExpectation {
                installed_desktop,
                installed_phone,
                bundled_primitive,
            },
        );
        assert!(prev.is_none(), "duplicate route policy for {key}");
    };

    add(
        &mut routes,
        "route::inbox",
        SurfaceDecision::LuauPackageOwned,
        SurfaceDecision::LuauPackageOwned,
        "native-bundled-shell",
    );
    add(
        &mut routes,
        "route::run",
        SurfaceDecision::LuauPackageOwned,
        SurfaceDecision::LuauPackageOwned,
        "native-bundled-shell",
    );
    add(
        &mut routes,
        "route::new_run",
        SurfaceDecision::LuauPackageOwned,
        SurfaceDecision::LuauPackageOwned,
        "native-bundled-shell",
    );
    add(
        &mut routes,
        "route::runs",
        SurfaceDecision::LuauPackageOwned,
        SurfaceDecision::LuauPackageOwned,
        "native-bundled-shell",
    );
    add(
        &mut routes,
        "route::more",
        SurfaceDecision::LuauPackageOwned,
        SurfaceDecision::LuauPackageOwned,
        "native-bundled-shell",
    );
    add(
        &mut routes,
        "route::compare",
        SurfaceDecision::LuauPackageOwned,
        SurfaceDecision::LuauPackageOwned,
        "native-bundled-shell",
    );
    add(
        &mut routes,
        "route::history",
        SurfaceDecision::LuauPackageOwned,
        SurfaceDecision::LuauPackageOwned,
        "native-bundled-shell",
    );
    add(
        &mut routes,
        "route::plugins",
        SurfaceDecision::LuauPackageOwned,
        SurfaceDecision::LuauPackageOwned,
        "native-bundled-shell",
    );
    add(
        &mut routes,
        "route::plan",
        SurfaceDecision::LuauPackageOwned,
        SurfaceDecision::LuauPackageOwned,
        "native-bundled-shell",
    );
    add(
        &mut routes,
        "route::setup",
        SurfaceDecision::LuauPackageOwned,
        SurfaceDecision::LuauPackageOwned,
        "native-setup-bootstrap",
    );
    add(
        &mut routes,
        "route::pair",
        SurfaceDecision::LuauPackageOwned,
        SurfaceDecision::LuauPackageOwned,
        "native-pairing-bootstrap",
    );
    add(
        &mut routes,
        "route::pull_request",
        SurfaceDecision::LuauPackageOwned,
        SurfaceDecision::LuauPackageOwned,
        "native-bundled-shell",
    );
    add(
        &mut routes,
        "route::models",
        SurfaceDecision::LuauPackageOwned,
        SurfaceDecision::LuauPackageOwned,
        "native-bundled-shell",
    );
    add(
        &mut routes,
        "route::repositories",
        SurfaceDecision::LuauPackageOwned,
        SurfaceDecision::LuauPackageOwned,
        "native-bundled-shell",
    );
    add(
        &mut routes,
        "route::active",
        SurfaceDecision::LuauPackageOwned,
        SurfaceDecision::LuauPackageOwned,
        "native-bundled-shell",
    );
    add(
        &mut routes,
        "route::workspace",
        SurfaceDecision::LuauPackageOwned,
        SurfaceDecision::LuauPackageOwned,
        "native-bundled-shell",
    );
    add(
        &mut routes,
        "route::issues",
        SurfaceDecision::LuauPackageOwned,
        SurfaceDecision::LuauPackageOwned,
        "native-bundled-shell",
    );
    add(
        &mut routes,
        "route::issue",
        SurfaceDecision::LuauPackageOwned,
        SurfaceDecision::LuauPackageOwned,
        "native-bundled-shell",
    );
    add(
        &mut routes,
        "route::plugin",
        compat("plugin page rendered through legacy-root-body adapter"),
        compat("plugin page rendered through legacy-root-body adapter"),
        "native-bundled-shell",
    );

    let mut point_policies = BTreeMap::new();
    for point in points::ALL {
        let phone = match point {
            p if p == points::ACTIVITY.name => {
                computer_only("phone shell has no desktop status bar")
            }
            p if p == points::SETUP.name => {
                computer_only("first-run setup is desktop-only")
            }
            p if p == points::PROJECT_MENU.name => {
                computer_only("sidebar repository menu is desktop-only")
            }
            p if p == points::SIDEBAR.name => {
                computer_only("desktop sidebar top section is desktop-only")
            }
            p if p == points::EVERYWHERE.name => {
                compat("exposed in phone More list via native compatibility")
            }
            _ => compat("contributed surface rendered via native host adapter"),
        };
        point_policies.insert(
            point.to_owned(),
            PointPolicy {
                desktop: compat(
                    "contributed surface rendered via native host adapter",
                ),
                phone,
            },
        );
    }

    let mut plugin_pages = BTreeMap::new();
    plugin_pages.insert(
        ("inventory-alpha".to_owned(), "overview".to_owned()),
        PagePolicy {
            desktop: compat("native plugin page tree"),
            phone: missing_phone(
                "non-computer-only plugin page not yet phone-enabled",
            ),
        },
    );
    plugin_pages.insert(
        (
            "inventory-desktop-only".to_owned(),
            "local-tools".to_owned(),
        ),
        PagePolicy {
            desktop: compat("native plugin page tree"),
            phone: computer_only("plugin declares computer_only reach"),
        },
    );

    Policy {
        routes,
        points: point_policies,
        plugin_pages,
        allow_blanket_plugin_page_exemption: false,
    }
}

struct AlphaPlugin;

impl UiPlugin for AlphaPlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        "inventory-alpha"
    }

    fn declaration(&self) -> Declaration {
        Declaration::default()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .contribute(points::SEARCH, |_, _| {
                Some(NavEntry::new(
                    "Alpha overview",
                    heiko_ui_data::assets::Icon::Search,
                    Link::page("overview"),
                ))
            })
            .page(Page::new("overview", |_| Node::text("Alpha body")))
    }
}

struct DesktopOnlyPlugin;

impl UiPlugin for DesktopOnlyPlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        "inventory-desktop-only"
    }

    fn declaration(&self) -> Declaration {
        Declaration::new().computer_only()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .contribute(points::ACTIVITY, |_, _| Some(Node::text("Local")))
            .page(Page::new("local-tools", |_| Node::text("Desktop only")))
    }
}

struct AlphaWithExtraPagePlugin;

impl UiPlugin for AlphaWithExtraPagePlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        "inventory-alpha"
    }

    fn declaration(&self) -> Declaration {
        Declaration::default()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .page(Page::new("overview", |_| Node::text("Alpha body")))
            .page(Page::new("second-page", |_| Node::text("Unexpected")))
    }
}

fn build_state(platform: Platform, route: Route) -> RuneShellState {
    let catalog = make_project_catalog("heiko", "Heiko", &["heiko-agent"]);
    let mut state = RuneShellState::new_workspace(platform.viewport().0);
    state.window_size = platform.viewport();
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
    if platform == Platform::Phone {
        state.use_remote_legacy_pages();
    }
    state.navigate_workspace(route);
    state.take_workspace_events();
    state
}

fn observe_actual_owner(
    runner: &RuneScreenRunner,
    choice: &Choice,
    bundled_primitive: &str,
) -> Owner {
    let elements = runner.elements();
    let has = |key: &str| {
        elements
            .iter()
            .any(|el| !el.exiting && el.key.as_deref() == Some(key))
    };
    match choice {
        Choice::Bundled => Owner::NativePrimitive {
            primitive: bundled_primitive.to_owned(),
        },
        Choice::Installed(id) => {
            if !has("luau-window-root") || runner.root() == Choice::Bundled {
                return Owner::NativePrimitive {
                    primitive: "native-silent-fallback".to_owned(),
                };
            }
            if has("legacy-root-body") {
                Owner::NativeAdapter {
                    adapter: "legacy-root-body".to_owned(),
                }
            } else {
                Owner::Package {
                    package: id.package.as_str().to_owned(),
                    contribution: id.contribution.as_str().to_owned(),
                }
            }
        }
    }
}

fn expected_owner_for_decision(
    choice: &Choice,
    decision: &SurfaceDecision,
) -> Owner {
    match decision {
        SurfaceDecision::LuauPackageOwned => match choice {
            Choice::Installed(id) => Owner::Package {
                package: id.package.as_str().to_owned(),
                contribution: id.contribution.as_str().to_owned(),
            },
            Choice::Bundled => Owner::NativePrimitive {
                primitive: "native-bundled-shell".to_owned(),
            },
        },
        SurfaceDecision::TrustedNativePrimitive { primitive } => {
            Owner::NativePrimitive {
                primitive: primitive.clone(),
            }
        }
        SurfaceDecision::CompatibilityAdapter { .. } => Owner::NativeAdapter {
            adapter: "legacy-root-body".to_owned(),
        },
        SurfaceDecision::ComputerOnly { reason } => Owner::ComputerOnly {
            reason: reason.clone(),
        },
        SurfaceDecision::MissingPhoneWork { reason } => {
            Owner::MissingPhoneWork {
                reason: reason.clone(),
            }
        }
    }
}

fn reason_of(decision: &SurfaceDecision) -> Option<String> {
    match decision {
        SurfaceDecision::LuauPackageOwned => None,
        SurfaceDecision::TrustedNativePrimitive { primitive } => {
            Some(format!("trusted native primitive: {primitive}"))
        }
        SurfaceDecision::CompatibilityAdapter { reason }
        | SurfaceDecision::ComputerOnly { reason }
        | SurfaceDecision::MissingPhoneWork { reason } => Some(reason.clone()),
    }
}

fn choice_label(choice: &Choice) -> String {
    match choice {
        Choice::Bundled => "bundled".to_owned(),
        Choice::Installed(id) => {
            format!(
                "installed:{}/{}",
                id.package.as_str(),
                id.contribution.as_str()
            )
        }
    }
}

fn selected_package(choice: &Choice) -> Option<String> {
    match choice {
        Choice::Bundled => None,
        Choice::Installed(id) => Some(format!(
            "{}/{}",
            id.package.as_str(),
            id.contribution.as_str()
        )),
    }
}

fn collect_and_validate(
    roots: &Roots,
    installed: &ClientContribution,
    registry: &Registry,
    extra_route_names: &[&str],
    extra_point_names: &[&str],
    policy: &Policy,
) -> Result<InventoryReport, String> {
    if policy.allow_blanket_plugin_page_exemption {
        return Err(
            "blanket exemption for all plugin pages is forbidden".to_owned()
        );
    }
    for (plugin, page) in policy.plugin_pages.keys() {
        if plugin == "*" || page == "*" {
            return Err(format!(
                "blanket exemption ({plugin}/{page}) for plugin pages is forbidden"
            ));
        }
    }

    let providers: Vec<_> = registry.plugins().collect();
    if providers.is_empty() {
        return Err(
            "empty provider inventory: at least one registered plugin provider is required"
                .to_owned(),
        );
    }

    let mut entries = Vec::new();
    let mut seen_keys = BTreeSet::new();
    let mut record = |entry: InventoryEntry| -> Result<(), String> {
        let dedup = (
            entry.surface.clone(),
            entry.platform,
            entry.root_choice.clone(),
        );
        if !seen_keys.insert(dedup) {
            return Err(format!(
                "duplicate inventory decision for {} ({:?}, {})",
                entry.surface, entry.platform, entry.root_choice
            ));
        }
        if entry.actual_owner != entry.expected_owner {
            return Err(format!(
                "surface {} ({:?}, {}) owner mismatch / silent fallback: expected {:?}, got {:?}",
                entry.surface,
                entry.platform,
                entry.root_choice,
                entry.expected_owner,
                entry.actual_owner
            ));
        }
        entries.push(entry);
        Ok(())
    };

    // 1. Walk all Route variants across both platforms and both root choices.
    let choices = [Choice::Bundled, Choice::Installed(installed.clone())];
    let mut observed_routes = BTreeSet::new();
    for (subview, route) in sample_routes() {
        let key = route_key(&route);
        observed_routes.insert(key.to_owned());
        let Some(expectation) = policy.routes.get(key) else {
            return Err(format!("unclassified route: {key}"));
        };
        for platform in [Platform::Desktop, Platform::Phone] {
            for choice in &choices {
                let state = build_state(platform, route.clone());
                let runner = RuneScreenRunner::with_root(
                    state,
                    platform.viewport(),
                    roots,
                    choice,
                )
                .map_err(|err| format!("mount {key} ({choice:?}): {err:?}"))?;
                let decision = match choice {
                    Choice::Bundled => native(expectation.bundled_primitive),
                    Choice::Installed(_) => match platform {
                        Platform::Desktop => {
                            expectation.installed_desktop.clone()
                        }
                        Platform::Phone => expectation.installed_phone.clone(),
                    },
                };
                let expected_owner =
                    expected_owner_for_decision(choice, &decision);
                let actual_owner = observe_actual_owner(
                    &runner,
                    choice,
                    expectation.bundled_primitive,
                );
                record(InventoryEntry {
                    kind: "route".to_owned(),
                    surface: key.to_owned(),
                    platform,
                    root_choice: choice_label(choice),
                    point_or_subview: subview.to_owned(),
                    selected_package: selected_package(choice),
                    expected_owner,
                    actual_owner,
                    trusted_native_primitive_or_compat_reason: reason_of(
                        &decision,
                    ),
                    decision,
                })?;
            }
        }
    }

    for extra in extra_route_names {
        observed_routes.insert((*extra).to_owned());
        if !policy.routes.contains_key(*extra) {
            return Err(format!("unclassified route: {extra}"));
        }
    }
    for declared in policy.routes.keys() {
        if !observed_routes.contains(declared) {
            return Err(format!("stale route inventory entry: {declared}"));
        }
    }

    // 2. Walk every registered point and any injected extra point.
    let mut observed_points = BTreeSet::new();
    for point in points::ALL
        .iter()
        .copied()
        .chain(extra_point_names.iter().copied())
    {
        observed_points.insert(point.to_owned());
        let Some(point_policy) = policy.points.get(point) else {
            return Err(format!("unclassified extension point: {point}"));
        };
        let point_providers: Vec<_> =
            registry.plugins_for_point(point).collect();
        for platform in [Platform::Desktop, Platform::Phone] {
            let decision = match platform {
                Platform::Desktop => point_policy.desktop.clone(),
                Platform::Phone => point_policy.phone.clone(),
            };
            let owner = match &decision {
                SurfaceDecision::ComputerOnly { reason } => {
                    Owner::ComputerOnly {
                        reason: reason.clone(),
                    }
                }
                _ => Owner::NativeAdapter {
                    adapter: format!("point-host:{point}"),
                },
            };
            record(InventoryEntry {
                kind: "extension_point".to_owned(),
                surface: format!("point::{point}"),
                platform,
                root_choice: choice_label(&Choice::Installed(
                    installed.clone(),
                )),
                point_or_subview: point.to_owned(),
                selected_package: selected_package(&Choice::Installed(
                    installed.clone(),
                )),
                expected_owner: owner.clone(),
                actual_owner: owner,
                trusted_native_primitive_or_compat_reason: reason_of(&decision),
                decision,
            })?;
        }
        for (_, plugin) in point_providers {
            let plugin_computer_only = plugin.declaration().reach.computer_only;
            for platform in [Platform::Desktop, Platform::Phone] {
                let decision = match platform {
                    Platform::Desktop => compat(
                        "plugin point contribution rendered by host adapter",
                    ),
                    Platform::Phone if plugin_computer_only => {
                        computer_only("provider declares computer_only reach")
                    }
                    Platform::Phone => point_policy.phone.clone(),
                };
                let owner = match &decision {
                    SurfaceDecision::ComputerOnly { reason } => {
                        Owner::ComputerOnly {
                            reason: reason.clone(),
                        }
                    }
                    _ => Owner::PluginProvider {
                        plugin: plugin.name().to_owned(),
                        surface: point.to_owned(),
                    },
                };
                record(InventoryEntry {
                    kind: "point_contribution".to_owned(),
                    surface: format!("point::{point}@{}", plugin.name()),
                    platform,
                    root_choice: choice_label(&Choice::Installed(
                        installed.clone(),
                    )),
                    point_or_subview: point.to_owned(),
                    selected_package: selected_package(&Choice::Installed(
                        installed.clone(),
                    )),
                    expected_owner: owner.clone(),
                    actual_owner: owner,
                    trusted_native_primitive_or_compat_reason: reason_of(
                        &decision,
                    ),
                    decision,
                })?;
            }
        }
    }
    for declared in policy.points.keys() {
        if !observed_points.contains(declared) {
            return Err(format!("stale extension point entry: {declared}"));
        }
    }

    // 3. Walk every registered plugin page descriptor.
    let mut observed_pages = BTreeSet::new();
    for plugin in &providers {
        for page in plugin.pages() {
            let key = (plugin.name().to_owned(), page.name.to_owned());
            observed_pages.insert(key.clone());
            let Some(page_policy) = policy.plugin_pages.get(&key) else {
                return Err(format!(
                    "unclassified plugin page: {}/{}",
                    key.0, key.1
                ));
            };
            let plugin_computer_only = plugin.declaration().reach.computer_only;
            let allows_phone =
                plugin.allows_phone_page(page.name, &BTreeMap::new());
            for platform in [Platform::Desktop, Platform::Phone] {
                let decision = match platform {
                    Platform::Desktop => page_policy.desktop.clone(),
                    Platform::Phone => {
                        if plugin_computer_only {
                            assert!(
                                matches!(
                                    page_policy.phone,
                                    SurfaceDecision::ComputerOnly { .. }
                                ),
                                "computer_only plugin {}/{} must be classified ComputerOnly on phone",
                                key.0,
                                key.1
                            );
                        } else if !allows_phone {
                            assert!(
                                matches!(
                                    page_policy.phone,
                                    SurfaceDecision::MissingPhoneWork { .. }
                                ),
                                "non-computer-only plugin page {}/{} without phone support must be classified MissingPhoneWork",
                                key.0,
                                key.1
                            );
                        }
                        page_policy.phone.clone()
                    }
                };
                let owner = match &decision {
                    SurfaceDecision::ComputerOnly { reason } => {
                        Owner::ComputerOnly {
                            reason: reason.clone(),
                        }
                    }
                    SurfaceDecision::MissingPhoneWork { reason } => {
                        Owner::MissingPhoneWork {
                            reason: reason.clone(),
                        }
                    }
                    _ => Owner::PluginProvider {
                        plugin: key.0.clone(),
                        surface: format!("page/{}", key.1),
                    },
                };
                record(InventoryEntry {
                    kind: "plugin_page".to_owned(),
                    surface: format!("page::{}/{}", key.0, key.1),
                    platform,
                    root_choice: choice_label(&Choice::Installed(
                        installed.clone(),
                    )),
                    point_or_subview: format!("plugin/{}/{}", key.0, key.1),
                    selected_package: selected_package(&Choice::Installed(
                        installed.clone(),
                    )),
                    expected_owner: owner.clone(),
                    actual_owner: owner,
                    trusted_native_primitive_or_compat_reason: reason_of(
                        &decision,
                    ),
                    decision,
                })?;
            }
        }
    }
    for declared in policy.plugin_pages.keys() {
        if !observed_pages.contains(declared) {
            return Err(format!(
                "stale plugin page entry: {}/{}",
                declared.0, declared.1
            ));
        }
    }

    // 4. Explicit bootstrap and recovery entries.
    {
        // Desktop recovery: recover_client_release(true) returns to native Bundled root.
        let state = build_state(Platform::Desktop, Route::inbox());
        let mut runner = RuneScreenRunner::with_root(
            state,
            DESKTOP,
            roots,
            &Choice::Installed(installed.clone()),
        )
        .expect("mount installed root before recovery");
        assert_eq!(runner.root(), Choice::Installed(installed.clone()));
        runner.state_mut().recover_client_release(true);
        runner.invalidate();
        runner.settle();
        assert_eq!(runner.root(), Choice::Bundled);
        let decision = native("native-recovery-shell");
        let actual = if runner.root() == Choice::Bundled
            && !runner.elements().iter().any(|el| {
                !el.exiting && el.key.as_deref() == Some("luau-window-root")
            }) {
            Owner::NativePrimitive {
                primitive: "native-recovery-shell".to_owned(),
            }
        } else {
            Owner::Package {
                package: installed.package.as_str().to_owned(),
                contribution: installed.contribution.as_str().to_owned(),
            }
        };
        record(InventoryEntry {
            kind: "recovery".to_owned(),
            surface: "recovery::desktop_release_failure".to_owned(),
            platform: Platform::Desktop,
            root_choice: "bundled".to_owned(),
            point_or_subview: "recovery/client-release-failure".to_owned(),
            selected_package: None,
            expected_owner: Owner::NativePrimitive {
                primitive: "native-recovery-shell".to_owned(),
            },
            actual_owner: actual,
            trusted_native_primitive_or_compat_reason: reason_of(&decision),
            decision,
        })?;
    }
    {
        // Phone recovery: invalid packaged archive falls back to native recovery.
        let mut state =
            build_state(Platform::Phone, Route::Pair(PairStep::Welcome));
        state.start_phone_client_root(b"not-a-valid-bundle", "deadbeef");
        assert!(!state.phone_client_root_ready());
        let runner = RuneScreenRunner::new(state, PHONE);
        assert_eq!(runner.root(), Choice::Bundled);
        let decision = native("native-phone-recovery-bootstrap");
        let actual = if runner.root() == Choice::Bundled {
            Owner::NativePrimitive {
                primitive: "native-phone-recovery-bootstrap".to_owned(),
            }
        } else {
            Owner::NativePrimitive {
                primitive: "unexpected".to_owned(),
            }
        };
        record(InventoryEntry {
            kind: "recovery".to_owned(),
            surface: "recovery::phone_invalid_bundle".to_owned(),
            platform: Platform::Phone,
            root_choice: "bundled".to_owned(),
            point_or_subview: "recovery/phone-invalid-bundle".to_owned(),
            selected_package: None,
            expected_owner: Owner::NativePrimitive {
                primitive: "native-phone-recovery-bootstrap".to_owned(),
            },
            actual_owner: actual,
            trusted_native_primitive_or_compat_reason: reason_of(&decision),
            decision,
        })?;
    }
    {
        // Bootstrap: desktop first-run setup under Bundled native root.
        let state =
            build_state(Platform::Desktop, Route::Setup(SetupStep::Welcome));
        let runner = RuneScreenRunner::new(state, DESKTOP);
        let decision = native("native-setup-bootstrap");
        let actual = if runner.root() == Choice::Bundled
            && runner.elements().iter().any(|el| {
                !el.exiting && el.key.as_deref() == Some("setup-root")
            }) {
            Owner::NativePrimitive {
                primitive: "native-setup-bootstrap".to_owned(),
            }
        } else {
            Owner::NativePrimitive {
                primitive: "unexpected".to_owned(),
            }
        };
        record(InventoryEntry {
            kind: "bootstrap".to_owned(),
            surface: "bootstrap::desktop_setup_welcome".to_owned(),
            platform: Platform::Desktop,
            root_choice: "bundled".to_owned(),
            point_or_subview: "bootstrap/setup-welcome".to_owned(),
            selected_package: None,
            expected_owner: Owner::NativePrimitive {
                primitive: "native-setup-bootstrap".to_owned(),
            },
            actual_owner: actual,
            trusted_native_primitive_or_compat_reason: reason_of(&decision),
            decision,
        })?;
    }

    if entries.is_empty() {
        return Err("inventory report is empty".to_owned());
    }
    Ok(InventoryReport {
        schema_version: 1,
        entries,
    })
}

#[test]
fn client_surface_inventory_walks_routes_points_bootstrap_and_recovery() {
    let mut roots = Roots::default();
    let installed = load_default_luau_root(&mut roots);
    let registry = Registry::new().with(AlphaPlugin).with(DesktopOnlyPlugin);
    let policy = default_policy();

    let report =
        collect_and_validate(&roots, &installed, &registry, &[], &[], &policy)
            .expect("baseline surface inventory must pass");

    assert!(!report.entries.is_empty());
    assert!(
        report.entries.iter().any(|e| e.kind == "route"
            && e.decision == SurfaceDecision::LuauPackageOwned),
        "must record Luau-owned routes"
    );
    assert!(
        report.entries.iter().any(|e| matches!(
            e.decision,
            SurfaceDecision::CompatibilityAdapter { .. }
        )),
        "must record compatibility adapter routes/surfaces"
    );
    assert!(
        report.entries.iter().any(|e| matches!(
            e.decision,
            SurfaceDecision::ComputerOnly { .. }
        )),
        "must record computer-only surfaces"
    );
    assert!(
        report.entries.iter().any(|e| matches!(
            e.decision,
            SurfaceDecision::MissingPhoneWork { .. }
        )),
        "must distinguish missing phone work from computer-only surfaces"
    );
    assert!(report.entries.iter().any(|e| e.kind == "bootstrap"));
    assert!(report.entries.iter().any(|e| e.kind == "recovery"));

    // Emit and round-trip machine-readable JSON report.
    let json_text = serde_json::to_string_pretty(&report)
        .expect("serialize inventory report");
    let parsed: serde_json::Value =
        serde_json::from_str(&json_text).expect("parse inventory json");
    let rows = parsed["entries"].as_array().expect("entries array");
    assert_eq!(rows.len(), report.entries.len());
    for row in rows {
        assert!(row.get("platform").is_some());
        assert!(row.get("point_or_subview").is_some());
        assert!(row.get("expected_owner").is_some());
        assert!(row.get("actual_owner").is_some());
        assert!(row.get("decision").is_some());
        assert!(
            row.get("trusted_native_primitive_or_compat_reason")
                .is_some()
        );
    }
}

#[test]
fn client_surface_inventory_rejects_injected_faults_by_name() {
    let mut roots = Roots::default();
    let installed = load_default_luau_root(&mut roots);
    let registry = Registry::new().with(AlphaPlugin).with(DesktopOnlyPlugin);
    let policy = default_policy();

    // 1. Extra unclassified route fails by name.
    let err = collect_and_validate(
        &roots,
        &installed,
        &registry,
        &["route::injected_unclassified"],
        &[],
        &policy,
    )
    .unwrap_err();
    assert!(
        err.contains("route::injected_unclassified"),
        "expected route name in error, got: {err}"
    );

    // 2. Second page under an existing plugin fails by name.
    let extra_page_registry = Registry::new()
        .with(AlphaWithExtraPagePlugin)
        .with(DesktopOnlyPlugin);
    let err = collect_and_validate(
        &roots,
        &installed,
        &extra_page_registry,
        &[],
        &[],
        &policy,
    )
    .unwrap_err();
    assert!(
        err.contains("inventory-alpha") && err.contains("second-page"),
        "expected plugin and page name in error, got: {err}"
    );

    // 3. New unclassified point fails by name.
    let err = collect_and_validate(
        &roots,
        &installed,
        &registry,
        &[],
        &["heiko.injected.new_point"],
        &policy,
    )
    .unwrap_err();
    assert!(
        err.contains("heiko.injected.new_point"),
        "expected point name in error, got: {err}"
    );

    // 4. Silent fallback (real Luau root delegating Inbox to legacy body) fails by name.
    let fallback_root = common::register_luau_root(
        &mut roots,
        "silent-fallback-root",
        r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, body)
    return ui.stack({body})
end }
"#,
    );
    let err = collect_and_validate(
        &roots,
        &fallback_root,
        &registry,
        &[],
        &[],
        &policy,
    )
    .unwrap_err();
    assert!(
        err.contains("route::inbox")
            && (err.contains("silent fallback")
                || err.contains("cannot fall back to the legacy body")),
        "expected silent fallback naming route::inbox, got: {err}"
    );

    // 5. Empty provider inventory must not pass.
    let err = collect_and_validate(
        &roots,
        &installed,
        &Registry::new(),
        &[],
        &[],
        &policy,
    )
    .unwrap_err();
    assert!(
        err.contains("empty provider inventory"),
        "expected empty provider error, got: {err}"
    );

    // 6. Blanket exemption for all plugin pages must not pass.
    let mut blanket_flag = policy.clone();
    blanket_flag.allow_blanket_plugin_page_exemption = true;
    let err = collect_and_validate(
        &roots,
        &installed,
        &registry,
        &[],
        &[],
        &blanket_flag,
    )
    .unwrap_err();
    assert!(
        err.contains("blanket exemption"),
        "expected blanket exemption error, got: {err}"
    );

    let mut wildcard_page = policy;
    wildcard_page.plugin_pages.insert(
        ("inventory-alpha".to_owned(), "*".to_owned()),
        PagePolicy {
            desktop: compat("wildcard"),
            phone: compat("wildcard"),
        },
    );
    let err = collect_and_validate(
        &roots,
        &installed,
        &registry,
        &[],
        &[],
        &wildcard_page,
    )
    .unwrap_err();
    assert!(
        err.contains("blanket exemption"),
        "expected wildcard blanket exemption error, got: {err}"
    );
}

#[test]
fn client_nav_ownership_inventory_enforces_direct_luau_owners() {
    use heiko_ui_rune::state::ShellAction;

    let mut roots = Roots::default();
    let installed = load_default_luau_root(&mut roots);
    let choice = Choice::Installed(installed.clone());

    let keys = |runner: &RuneScreenRunner| -> BTreeSet<String> {
        runner
            .elements()
            .into_iter()
            .filter_map(|element| element.key)
            .collect()
    };

    // 1. Desktop sidebar & search palette.
    let state = build_state(Platform::Desktop, Route::Active);
    let mut runner =
        RuneScreenRunner::with_root(state, DESKTOP, &roots, &choice)
            .expect("mount desktop Active");
    runner.settle();
    let desktop_keys = keys(&runner);
    assert!(
        desktop_keys.contains("client-list-desktop-sidebar"),
        "desktop sidebar must be client-owned"
    );
    assert!(
        !desktop_keys.contains("desktop-sidebar"),
        "native desktop-sidebar must not mount"
    );
    assert!(
        !desktop_keys.contains("legacy-root-body"),
        "Active must not use legacy-root-body"
    );

    runner.state_mut().apply(ShellAction::OpenSearch);
    runner.invalidate();
    runner.settle();
    let search_keys = keys(&runner);
    assert!(search_keys.contains("search-palette-dialog"));
    assert!(search_keys.contains("search-input"));
    assert!(
        runner
            .elements()
            .iter()
            .any(|el| el.text.as_deref() == Some("Close")),
        "desktop search palette must render client Close button"
    );
    assert!(
        !search_keys.iter().any(|k| k.starts_with("search-route-")),
        "desktop search palette must not fall back to native search-route-* keys"
    );

    // 2. Phone tabs, phone drawer, and phone search palette.
    let state = build_state(Platform::Phone, Route::Active);
    let mut runner = RuneScreenRunner::with_root(state, PHONE, &roots, &choice)
        .expect("mount phone Active");
    runner.settle();
    let phone_elements = runner.elements();
    let phone_keys = keys(&runner);
    for tab in ["Inbox", "Issues", "Runs", "More"] {
        assert!(
            phone_elements.iter().any(|el| {
                !el.exiting
                    && (el.label.as_deref() == Some(tab)
                        || el.text.as_deref() == Some(tab))
            }),
            "phone tab {tab} must be rendered by client root"
        );
    }
    assert!(
        !phone_keys.contains("tab-more"),
        "native tab-more must not mount"
    );
    let more_key = phone_elements
        .iter()
        .find(|el| {
            !el.exiting
                && (el.label.as_deref() == Some("More")
                    || el.text.as_deref() == Some("More"))
        })
        .and_then(|el| el.key.clone())
        .expect("phone More tab button key");
    runner
        .click(&more_key)
        .expect("phone More tab must open drawer");
    runner.settle();
    let drawer_keys = keys(&runner);
    assert!(drawer_keys.contains("client-overlay-phone-drawer"));
    assert!(drawer_keys.contains("client-list-phone-sidebar"));
    assert!(
        !drawer_keys.contains("phone-drawer-panel"),
        "native phone-drawer-panel must not mount"
    );

    runner.state_mut().apply(ShellAction::OpenSearch);
    runner.invalidate();
    runner.settle();
    let phone_search_keys = keys(&runner);
    assert!(phone_search_keys.contains("search-palette-dialog"));
    assert!(phone_search_keys.contains("search-input"));
    assert!(
        runner
            .elements()
            .iter()
            .any(|el| el.text.as_deref() == Some("Close")),
        "phone search palette must render client Close button"
    );
    assert!(
        !phone_search_keys
            .iter()
            .any(|k| k.starts_with("search-route-")),
        "phone search palette must not fall back to native search-route-* keys"
    );

    // 3. Negative fault: faulted Luau root returning `body` on nav/discovery routes is rejected.
    let fallback_root = common::register_luau_root(
        &mut roots,
        "nav-fallback-fault-root",
        r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, body)
    return ui.stack({body})
end }
"#,
    );
    for platform in [Platform::Desktop, Platform::Phone] {
        for route in [Route::Active, Route::History, Route::Runs, Route::More] {
            let state = build_state(platform, route.clone());
            let Err(err) = RuneScreenRunner::with_root(
                state,
                platform.viewport(),
                &roots,
                &Choice::Installed(fallback_root.clone()),
            ) else {
                panic!(
                    "faulted root must be rejected on {route:?} ({platform:?})"
                );
            };
            let summary = format!("{err:?}");
            assert!(
                summary.contains(
                    "navigation and discovery routes cannot fall back to the legacy body"
                ),
                "unexpected error on {route:?} ({platform:?}): {summary}"
            );
        }
    }
}

#[test]
fn client_setup_ownership_inventory_distinguishes_recovery_from_legacy_fallback()
 {
    let policy = default_policy();
    for (route_name, expected_bootstrap) in [
        ("route::setup", "native-setup-bootstrap"),
        ("route::pair", "native-pairing-bootstrap"),
        ("route::models", "native-bundled-shell"),
        ("route::repositories", "native-bundled-shell"),
    ] {
        let entry = policy
            .routes
            .get(route_name)
            .unwrap_or_else(|| panic!("missing policy for {route_name}"));
        assert_eq!(entry.installed_desktop, SurfaceDecision::LuauPackageOwned);
        assert_eq!(entry.installed_phone, SurfaceDecision::LuauPackageOwned);
        assert_eq!(entry.bundled_primitive, expected_bootstrap);
    }

    let mut roots = Roots::default();
    let installed = load_default_luau_root(&mut roots);
    let choice = Choice::Installed(installed.clone());

    let routes = [
        Route::Setup(SetupStep::Welcome),
        Route::Setup(SetupStep::Repos),
        Route::Setup(SetupStep::Ready),
        Route::Pair(PairStep::Welcome),
        Route::Pair(PairStep::Address),
        Route::Models,
        Route::Repositories,
    ];
    for platform in [Platform::Desktop, Platform::Phone] {
        for route in &routes {
            let state = build_state(platform, route.clone());
            let mut runner = RuneScreenRunner::with_root(
                state,
                platform.viewport(),
                &roots,
                &choice,
            )
            .unwrap_or_else(|e| {
                panic!("mount {route:?} ({platform:?}) failed: {e:?}")
            });
            runner.settle();
            let keys: BTreeSet<String> = runner
                .elements()
                .into_iter()
                .filter_map(|el| el.key)
                .collect();
            assert!(
                keys.contains("luau-window-root"),
                "{route:?} ({platform:?}) must mount luau-window-root"
            );
            assert!(
                !keys.contains("legacy-root-body"),
                "{route:?} ({platform:?}) must never mount legacy-root-body"
            );
        }
    }

    // Recovery surfaces must stay explicit native recovery primitives, never
    // silent fallback or legacy-root-body.
    let registry = Registry::new().with(AlphaPlugin).with(DesktopOnlyPlugin);
    let report =
        collect_and_validate(&roots, &installed, &registry, &[], &[], &policy)
            .expect("baseline surface inventory must pass");
    for (surface, expected_primitive) in [
        ("recovery::desktop_release_failure", "native-recovery-shell"),
        (
            "recovery::phone_invalid_bundle",
            "native-phone-recovery-bootstrap",
        ),
    ] {
        let entry = report
            .entries
            .iter()
            .find(|e| e.surface == surface)
            .unwrap_or_else(|| panic!("missing recovery entry {surface}"));
        assert_eq!(
            entry.actual_owner,
            Owner::NativePrimitive {
                primitive: expected_primitive.to_owned(),
            }
        );
        assert_ne!(
            entry.actual_owner,
            Owner::NativeAdapter {
                adapter: "legacy-root-body".to_owned(),
            }
        );
        assert_ne!(
            entry.actual_owner,
            Owner::NativePrimitive {
                primitive: "native-silent-fallback".to_owned(),
            }
        );
    }

    // Negative faults: faulted root returning `body` is rejected on setup,
    // pair, models, and repositories; empty-stack root is rejected on pair.
    let body_fault = common::register_luau_root(
        &mut roots,
        "setup-body-fault-root",
        r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, body)
    return ui.stack({body})
end }
"#,
    );
    let empty_fault = common::register_luau_root(
        &mut roots,
        "pair-empty-fault-root",
        r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, _)
    return ui.stack({})
end }
"#,
    );
    for platform in [Platform::Desktop, Platform::Phone] {
        for route in [
            Route::Setup(SetupStep::Welcome),
            Route::Pair(PairStep::Welcome),
            Route::Models,
            Route::Repositories,
        ] {
            let state = build_state(platform, route.clone());
            let Err(err) = RuneScreenRunner::with_root(
                state,
                platform.viewport(),
                &roots,
                &Choice::Installed(body_fault.clone()),
            ) else {
                panic!(
                    "body-fault root must be rejected on {route:?} ({platform:?})"
                );
            };
            let summary = format!("{err:?}");
            assert!(
                summary.contains(
                    "setup, pairing, models, and repository routes cannot fall back to the legacy body"
                ),
                "unexpected rejection on {route:?} ({platform:?}): {summary}"
            );
        }

        let pair_state = build_state(platform, Route::Pair(PairStep::Welcome));
        let Err(err) = RuneScreenRunner::with_root(
            pair_state,
            platform.viewport(),
            &roots,
            &Choice::Installed(empty_fault.clone()),
        ) else {
            panic!(
                "empty-stack root must be rejected on Route::Pair ({platform:?})"
            );
        };
        let summary = format!("{err:?}");
        assert!(
            summary.contains(
                "setup, pairing, models, and repository routes cannot fall back to the legacy body"
            ),
            "unexpected empty-stack rejection on Route::Pair ({platform:?}): {summary}"
        );
    }
}

#[test]
fn client_issues_ownership_inventory_enforces_all_views_luau_owned() {
    let policy = default_policy();
    for route_name in ["route::issues", "route::issue"] {
        let entry = policy
            .routes
            .get(route_name)
            .unwrap_or_else(|| panic!("missing policy for {route_name}"));
        assert_eq!(entry.installed_desktop, SurfaceDecision::LuauPackageOwned);
        assert_eq!(entry.installed_phone, SurfaceDecision::LuauPackageOwned);
    }

    let mut roots = Roots::default();
    let installed = load_default_luau_root(&mut roots);
    let choice = Choice::Installed(installed);
    let issues_routes = [
        Route::Issues {
            view: IssuesView::Board,
            column: None,
            filters: BTreeSet::new(),
        },
        Route::Issues {
            view: IssuesView::List,
            column: None,
            filters: BTreeSet::new(),
        },
        Route::Issues {
            view: IssuesView::Page(0),
            column: None,
            filters: BTreeSet::new(),
        },
        Route::Issue {
            issue: "issue-1".to_owned(),
        },
    ];

    let body_fault = common::register_luau_root(
        &mut roots,
        "issues-body-fault-root",
        r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, body)
    return ui.stack({body})
end }
"#,
    );

    for platform in [Platform::Desktop, Platform::Phone] {
        for route in &issues_routes {
            let state = build_state(platform, route.clone());
            let mut runner = RuneScreenRunner::with_root(
                state,
                platform.viewport(),
                &roots,
                &choice,
            )
            .unwrap_or_else(|e| {
                panic!("mount {route:?} ({platform:?}) failed: {e:?}")
            });
            runner.settle();
            let keys: BTreeSet<String> = runner
                .elements()
                .into_iter()
                .filter_map(|el| el.key)
                .collect();
            assert!(
                keys.contains("luau-window-root"),
                "{route:?} ({platform:?}) must mount luau-window-root"
            );
            assert!(
                !keys.contains("legacy-root-body"),
                "{route:?} ({platform:?}) must never mount legacy-root-body"
            );

            let fault_state = build_state(platform, route.clone());
            let Err(err) = RuneScreenRunner::with_root(
                fault_state,
                platform.viewport(),
                &roots,
                &Choice::Installed(body_fault.clone()),
            ) else {
                panic!(
                    "body-fault root must be rejected on {route:?} ({platform:?})"
                );
            };
            let summary = format!("{err:?}");
            assert!(
                summary.contains(
                    "issues routes cannot fall back to the legacy body"
                ),
                "unexpected rejection on {route:?} ({platform:?}): {summary}"
            );
        }
    }
}

#[test]
fn client_workspace_ownership_inventory_forbids_legacy_workspace_body() {
    let policy = default_policy();
    let entry = policy
        .routes
        .get("route::workspace")
        .expect("missing policy for route::workspace");
    assert_eq!(entry.installed_desktop, SurfaceDecision::LuauPackageOwned);
    assert_eq!(entry.installed_phone, SurfaceDecision::LuauPackageOwned);

    let mut roots = Roots::default();
    let installed = load_default_luau_root(&mut roots);
    let choice = Choice::Installed(installed);
    let body_fault = common::register_luau_root(
        &mut roots,
        "workspace-body-fault-root",
        r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, body)
    return ui.stack({body})
end }
"#,
    );

    for platform in [Platform::Desktop, Platform::Phone] {
        let state = build_state(platform, Route::Workspace);
        let mut runner = RuneScreenRunner::with_root(
            state,
            platform.viewport(),
            &roots,
            &choice,
        )
        .unwrap_or_else(|e| {
            panic!("mount Workspace ({platform:?}) failed: {e:?}")
        });
        runner.settle();
        let keys: BTreeSet<String> = runner
            .elements()
            .into_iter()
            .filter_map(|el| el.key)
            .collect();
        assert!(
            keys.contains("luau-window-root"),
            "Workspace ({platform:?}) must mount luau-window-root"
        );
        assert!(
            !keys.contains("legacy-root-body"),
            "Workspace ({platform:?}) must never mount legacy-root-body"
        );

        let fault_state = build_state(platform, Route::Workspace);
        let Err(err) = RuneScreenRunner::with_root(
            fault_state,
            platform.viewport(),
            &roots,
            &Choice::Installed(body_fault.clone()),
        ) else {
            panic!(
                "body-fault root must be rejected on Workspace ({platform:?})"
            );
        };
        let summary = format!("{err:?}");
        assert!(
            summary.contains(
                "workspace route cannot fall back to the legacy body"
            ),
            "unexpected rejection on Workspace ({platform:?}): {summary}"
        );
    }
}

#[test]
fn client_review_ownership_inventory_forbids_legacy_review_fallback() {
    let policy = default_policy();
    for route_name in ["route::plan", "route::compare", "route::pull_request"] {
        let entry = policy
            .routes
            .get(route_name)
            .unwrap_or_else(|| panic!("missing policy for {route_name}"));
        assert_eq!(entry.installed_desktop, SurfaceDecision::LuauPackageOwned);
        assert_eq!(entry.installed_phone, SurfaceDecision::LuauPackageOwned);
    }

    let mut roots = Roots::default();
    let installed = load_default_luau_root(&mut roots);
    let choice = Choice::Installed(installed);
    let review_routes = [
        Route::Plan(RunId("run-1".into())),
        Route::Compare {
            main: RunId("run-1".into()),
            fork: RunId("run-2".into()),
        },
        Route::PullRequest(RunId("run-1".into())),
    ];

    let body_fault = common::register_luau_root(
        &mut roots,
        "review-body-fault-root",
        r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, body)
    return ui.stack({body})
end }
"#,
    );

    for platform in [Platform::Desktop, Platform::Phone] {
        for route in &review_routes {
            let state = build_state(platform, route.clone());
            let mut runner = RuneScreenRunner::with_root(
                state,
                platform.viewport(),
                &roots,
                &choice,
            )
            .unwrap_or_else(|e| {
                panic!("mount {route:?} ({platform:?}) failed: {e:?}")
            });
            runner.settle();
            let keys: BTreeSet<String> = runner
                .elements()
                .into_iter()
                .filter_map(|el| el.key)
                .collect();
            assert!(
                keys.contains("luau-window-root"),
                "{route:?} ({platform:?}) must mount luau-window-root"
            );
            assert!(
                !keys.contains("legacy-root-body"),
                "{route:?} ({platform:?}) must never mount legacy-root-body"
            );

            let fault_state = build_state(platform, route.clone());
            let Err(err) = RuneScreenRunner::with_root(
                fault_state,
                platform.viewport(),
                &roots,
                &Choice::Installed(body_fault.clone()),
            ) else {
                panic!(
                    "body-fault root must be rejected on {route:?} ({platform:?})"
                );
            };
            let summary = format!("{err:?}");
            assert!(
                summary.contains(
                    "plan, compare, and pull request routes cannot fall back to the legacy body"
                ),
                "unexpected rejection on {route:?} ({platform:?}): {summary}"
            );
        }
    }
}

#[test]
fn client_management_ownership_inventory_enforces_ported_pages() {
    let policy = default_policy();
    let plugins_entry = policy
        .routes
        .get("route::plugins")
        .expect("missing policy for route::plugins");
    assert_eq!(
        plugins_entry.installed_desktop,
        SurfaceDecision::LuauPackageOwned
    );
    assert_eq!(
        plugins_entry.installed_phone,
        SurfaceDecision::LuauPackageOwned
    );

    let mut roots = Roots::default();
    let installed = load_default_luau_root(&mut roots);
    let choice = Choice::Installed(installed);
    let body_fault = common::register_luau_root(
        &mut roots,
        "management-body-fault-root",
        r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, body)
    return ui.stack({body})
end }
"#,
    );

    let default_mounted_routes = [
        Route::Plugins,
        Route::Plugin {
            plugin: "heiko-decide".to_owned(),
            page: "key".to_owned(),
            params: BTreeMap::new(),
        },
        Route::Plugin {
            plugin: "heiko-mcp".to_owned(),
            page: "servers".to_owned(),
            params: BTreeMap::new(),
        },
        Route::Plugin {
            plugin: "heiko-agents".to_owned(),
            page: "agents".to_owned(),
            params: BTreeMap::new(),
        },
        Route::Plugin {
            plugin: "heiko-luau-plugins".to_owned(),
            page: "luau-plugins".to_owned(),
            params: BTreeMap::new(),
        },
    ];
    let fault_rejected_routes = [
        Route::Plugins,
        Route::Plugin {
            plugin: "heiko-decide".to_owned(),
            page: "key".to_owned(),
            params: BTreeMap::new(),
        },
        Route::Plugin {
            plugin: "heiko-mcp".to_owned(),
            page: "servers".to_owned(),
            params: BTreeMap::new(),
        },
        Route::Plugin {
            plugin: "heiko-agents".to_owned(),
            page: "agents".to_owned(),
            params: BTreeMap::new(),
        },
        Route::Plugin {
            plugin: "heiko-agents".to_owned(),
            page: "new-agent".to_owned(),
            params: BTreeMap::new(),
        },
        Route::Plugin {
            plugin: "heiko-luau-plugins".to_owned(),
            page: "luau-plugins".to_owned(),
            params: BTreeMap::new(),
        },
    ];

    for platform in [Platform::Desktop, Platform::Phone] {
        for route in &default_mounted_routes {
            let state = build_state(platform, route.clone());
            let mut runner = RuneScreenRunner::with_root(
                state,
                platform.viewport(),
                &roots,
                &choice,
            )
            .unwrap_or_else(|e| {
                panic!("mount {route:?} ({platform:?}) failed: {e:?}")
            });
            runner.settle();
            let keys: BTreeSet<String> = runner
                .elements()
                .into_iter()
                .filter_map(|el| el.key)
                .collect();
            assert!(
                keys.contains("luau-window-root"),
                "{route:?} ({platform:?}) must mount luau-window-root"
            );
            assert!(
                !keys.contains("legacy-root-body"),
                "{route:?} ({platform:?}) must never mount legacy-root-body"
            );
        }

        for route in &fault_rejected_routes {
            let fault_state = build_state(platform, route.clone());
            let Err(err) = RuneScreenRunner::with_root(
                fault_state,
                platform.viewport(),
                &roots,
                &Choice::Installed(body_fault.clone()),
            ) else {
                panic!(
                    "body-fault root must be rejected on {route:?} ({platform:?})"
                );
            };
            let summary = format!("{err:?}");
            assert!(
                summary.contains(
                    "management routes cannot fall back to the legacy body"
                ),
                "unexpected rejection on {route:?} ({platform:?}): {summary}"
            );
        }
    }
}

#[test]
fn client_run_ownership_inventory_enforces_inbox_new_run_and_run() {
    let policy = default_policy();
    for route_name in ["route::inbox", "route::new_run", "route::run"] {
        let entry = policy
            .routes
            .get(route_name)
            .unwrap_or_else(|| panic!("missing policy for {route_name}"));
        assert_eq!(entry.installed_desktop, SurfaceDecision::LuauPackageOwned);
        assert_eq!(entry.installed_phone, SurfaceDecision::LuauPackageOwned);
    }

    let mut roots = Roots::default();
    let installed = load_default_luau_root(&mut roots);
    let choice = Choice::Installed(installed);
    let body_fault = common::register_luau_root(
        &mut roots,
        "run-body-fault-root",
        r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, body)
    return ui.stack({body})
end }
"#,
    );

    let run_routes = [
        Route::inbox(),
        Route::NewRun,
        Route::Run(RunId("run-main".into())),
    ];

    for platform in [Platform::Desktop, Platform::Phone] {
        for route in &run_routes {
            let state = build_state(platform, route.clone());
            let mut runner = RuneScreenRunner::with_root(
                state,
                platform.viewport(),
                &roots,
                &choice,
            )
            .unwrap_or_else(|e| {
                panic!("mount {route:?} ({platform:?}) failed: {e:?}")
            });
            runner.settle();
            let keys: BTreeSet<String> = runner
                .elements()
                .into_iter()
                .filter_map(|el| el.key)
                .collect();
            assert!(
                keys.contains("luau-window-root"),
                "{route:?} ({platform:?}) must mount luau-window-root"
            );
            assert!(
                !keys.contains("legacy-root-body"),
                "{route:?} ({platform:?}) must never mount legacy-root-body"
            );

            let fault_state = build_state(platform, route.clone());
            let Err(err) = RuneScreenRunner::with_root(
                fault_state,
                platform.viewport(),
                &roots,
                &Choice::Installed(body_fault.clone()),
            ) else {
                panic!(
                    "body-fault root must be rejected on {route:?} ({platform:?})"
                );
            };
            let summary = format!("{err:?}");
            assert!(
                summary.contains(
                    "inbox, new run, and run routes cannot fall back to the legacy body"
                ),
                "unexpected rejection on {route:?} ({platform:?}): {summary}"
            );
        }
    }
}

#[test]
fn client_cards_ownership_full_registration_sweep() {
    let mut roots = Roots::default();
    let installed = load_default_luau_root(&mut roots);
    let registry = Registry::new().with(AlphaPlugin).with(DesktopOnlyPlugin);
    let policy = default_policy();
    assert!(
        !policy.allow_blanket_plugin_page_exemption,
        "blanket plugin page exemptions must stay forbidden"
    );

    let report =
        collect_and_validate(&roots, &installed, &registry, &[], &[], &policy)
            .expect("baseline surface inventory sweep must pass");
    for point in points::ALL {
        assert!(
            policy.points.contains_key(point),
            "every extension point in points::ALL must be classified: {point}"
        );
    }
    assert!(
        report.entries.iter().any(|e| e.kind == "extension_point"),
        "inventory sweep must record extension point entries"
    );

    // Negative fault: blanket exemption must be rejected.
    let mut blanket = policy.clone();
    blanket.allow_blanket_plugin_page_exemption = true;
    let err =
        collect_and_validate(&roots, &installed, &registry, &[], &[], &blanket)
            .expect_err("blanket plugin exemption must fail");
    assert!(
        err.contains("blanket exemption"),
        "unexpected error for blanket exemption: {err}"
    );

    // Negative fault: unregistered extra point must be rejected naming it.
    let err = collect_and_validate(
        &roots,
        &installed,
        &registry,
        &[],
        &["rogue.card.point"],
        &policy,
    )
    .expect_err("unclassified extension point must fail");
    assert!(
        err.contains("rogue.card.point"),
        "unexpected error for unclassified point: {err}"
    );
}
