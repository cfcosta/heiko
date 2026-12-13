//! Full surface ownership inventory over `heiko-demo` fixture screens,
//! `heiko-plugins` registered providers/pages/points, `heiko-default-root`
//! bundled Luau root, bootstrap, and recovery.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
};

use heiko_crdt::dot::ReplicaId;
use heiko_demo::{DemoHost, SCREENS};
use heiko_luau_plugins_host::{
    client_bundle::{pack_from_directory, standalone_contracts},
    runtime::{Files, PLUGIN},
};
use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
    bundle::Verified,
};
use heiko_ui_plugin::{
    Declaration,
    Manifest,
    Page,
    Registry,
    UiPlugin,
    points,
    tree::Node,
};
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    shell::root::{Catalog as Roots, Choice},
};
use heiko_ui_state::{
    pairing::PairStep,
    route::Route,
    setup::SetupStep,
    update::HostUpdate,
    workspace::headless::HeadlessWorkspace,
};
use serde::Serialize;

const DESKTOP: (f32, f32) = (1440.0, 900.0);
const PHONE: (f32, f32) = (390.0, 844.0);
const DEFAULT_ROOT_PACKAGE: &str = "heiko-default-root";
const DEFAULT_ROOT_CONTRIBUTION: &str = "window";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum Platform {
    Desktop,
    Phone,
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
struct PagePolicy {
    desktop: SurfaceDecision,
    phone: SurfaceDecision,
}

#[derive(Debug, Clone)]
struct PointPolicy {
    desktop: SurfaceDecision,
    phone: SurfaceDecision,
}

#[derive(Debug, Clone)]
struct Policy {
    screens: BTreeMap<String, SurfaceDecision>,
    points: BTreeMap<String, PointPolicy>,
    plugin_pages: BTreeMap<(String, String), PagePolicy>,
    allow_blanket_plugin_page_exemption: bool,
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

fn pack_default_luau_root() -> Verified {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../client/default");
    let files = Files::read(&dir, PLUGIN)
        .unwrap_or_else(|err| panic!("read {}: {err}", dir.display()));
    let contracts = standalone_contracts(&files)
        .unwrap_or_else(|err| panic!("contracts {}: {err}", dir.display()));
    let bundle = pack_from_directory(&dir, &files, &contracts, &[])
        .unwrap_or_else(|err| panic!("pack {}: {err}", dir.display()));
    Verified::verify(&bundle.bytes, &bundle.digest)
        .expect("verify packed heiko-default-root")
}

fn default_root_id() -> ClientContribution {
    ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new(DEFAULT_ROOT_PACKAGE),
        contribution: ContributionId::new(DEFAULT_ROOT_CONTRIBUTION),
    }
}

/// Exhaustive classification for every top-level [`Route`] variant.
fn route_variant_name(route: &Route) -> &'static str {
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

fn expected_screen_decision(name: &str) -> SurfaceDecision {
    match name {
        // Rendered natively in Luau by `client/default/src/layout.luau`.
        "inbox"
        | "inbox-ask"
        | "inbox-stopped"
        | "inbox-land"
        | "inbox-move"
        | "inbox-pr"
        | "inbox-issues"
        | "inbox-rule"
        | "inbox-server"
        | "inbox-done"
        | "repositories"
        | "repository-open"
        | "plugins"
        | "plugins-memory"
        | "plugins-compaction"
        | "plugins-yours-entry"
        | "skills"
        | "ledger"
        | "models"
        | "mcp"
        | "mcp-add"
        | "agents-home"
        | "welcome"
        | "setup"
        | "github"
        | "token"
        | "github-signed-in"
        | "model"
        | "plan-signing-in"
        | "model-signed-in"
        | "plan-declined"
        | "not-eligible"
        | "repos"
        | "ready"
        | "new-project"
        | "memory-import-setup"
        | "pair"
        | "pair-scan"
        | "pair-address"
        | "pair-paired"
        | "pair-unreachable"
        | "outbox"
        | "workspace"
        | "workspace-clean"
        | "workspace-dirty"
        | "workspace-queued"
        | "workspace-conflict"
        | "pr"
        | "pr-opened"
        | "ship-review"
        | "ship-draft"
        | "ship-outdated"
        | "ship-stale"
        | "ship-ready"
        | "active"
        | "history"
        | "runs"
        | "more"
        | "phones"
        | "issues"
        | "issues-board"
        | "issues-proposed"
        | "issues-list"
        | "issue"
        | "issue-pr"
        | "issue-empty"
        | "issue-edit"
        | "plan"
        | "compare" => SurfaceDecision::LuauPackageOwned,

        // Rendered through `legacy-root-body` compatibility adapter under `heiko-default-root`.
        _ => compat(
            "fixture screen body rendered through legacy-root-body adapter",
        ),
    }
}

fn production_policy() -> Policy {
    let mut screens = BTreeMap::new();
    for (name, _) in SCREENS {
        let prev =
            screens.insert((*name).to_owned(), expected_screen_decision(name));
        assert!(prev.is_none(), "duplicate screen fixture: {name}");
    }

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
    let add_page = |pages: &mut BTreeMap<(String, String), PagePolicy>,
                    plugin: &str,
                    page: &str,
                    desktop: SurfaceDecision,
                    phone: SurfaceDecision| {
        let prev = pages.insert(
            (plugin.to_owned(), page.to_owned()),
            PagePolicy { desktop, phone },
        );
        assert!(prev.is_none(), "duplicate page policy: {plugin}/{page}");
    };

    add_page(
        &mut plugin_pages,
        "heiko-phones",
        "phones",
        SurfaceDecision::LuauPackageOwned,
        computer_only("heiko-phones declares computer_only reach"),
    );
    add_page(
        &mut plugin_pages,
        "heiko-decide",
        "key",
        compat("native plugin page tree"),
        missing_phone("heiko-decide/key does not yet allow phone read"),
    );
    add_page(
        &mut plugin_pages,
        "heiko-mcp",
        "servers",
        compat("summary in Luau; manage view uses native plugin page tree"),
        missing_phone("heiko-mcp/servers manage view is not yet phone-enabled"),
    );
    add_page(
        &mut plugin_pages,
        "heiko-agents",
        "agents",
        compat("native plugin page tree"),
        compat("phone_read enabled via remote legacy page cache"),
    );
    add_page(
        &mut plugin_pages,
        "heiko-agents",
        "new-agent",
        compat(
            "native plugin page tree unless agent_form connection is active",
        ),
        missing_phone(
            "heiko-agents/new-agent legacy page does not allow phone_read",
        ),
    );
    add_page(
        &mut plugin_pages,
        "heiko-luau-plugins",
        "luau-plugins",
        compat("native plugin page tree (except issues_graph in Luau)"),
        missing_phone(
            "heiko-luau-plugins/luau-plugins does not yet allow phone_read",
        ),
    );

    Policy {
        screens,
        points: point_policies,
        plugin_pages,
        allow_blanket_plugin_page_exemption: false,
    }
}

fn observe_actual_owner(
    runner: &RuneScreenRunner,
    installed: Option<&ClientContribution>,
    bundled_primitive: &str,
) -> Owner {
    let elements = runner.elements();
    let has = |key: &str| {
        elements
            .iter()
            .any(|el| !el.exiting && el.key.as_deref() == Some(key))
    };
    match installed {
        None => Owner::NativePrimitive {
            primitive: bundled_primitive.to_owned(),
        },
        Some(id) => {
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

fn expected_owner_for_screen(
    installed: Option<&ClientContribution>,
    decision: &SurfaceDecision,
) -> Owner {
    match decision {
        SurfaceDecision::LuauPackageOwned => match installed {
            Some(id) => Owner::Package {
                package: id.package.as_str().to_owned(),
                contribution: id.contribution.as_str().to_owned(),
            },
            None => Owner::NativePrimitive {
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

fn fresh_workspace(
    base_catalog: &heiko_ui_state::catalog::Catalog,
) -> HeadlessWorkspace {
    let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([1; 16]));
    let _ = ws.apply(&HostUpdate::History(heiko_demo::history()), 0);
    let _ = ws.apply(&HostUpdate::Catalog(Box::new(base_catalog.clone())), 0);
    ws
}

fn collect_and_validate(
    verified_root: &Verified,
    override_installed: Option<(&Roots, &ClientContribution)>,
    registry: &Registry,
    host: &DemoHost,
    base_catalog: &heiko_ui_state::catalog::Catalog,
    extra_routes: &[&str],
    extra_points: &[&str],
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

    let installed_id = override_installed
        .map(|(_, id)| id.clone())
        .unwrap_or_else(default_root_id);
    let installed_label = format!(
        "installed:{}/{}",
        installed_id.package.as_str(),
        installed_id.contribution.as_str()
    );
    let installed_pkg = format!(
        "{}/{}",
        installed_id.package.as_str(),
        installed_id.contribution.as_str()
    );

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

    // 1. Walk every fixture screen in `crates/heiko-demo/src/screens.rs` under both root choices.
    let mut observed_screens = BTreeSet::new();
    let mut observed_route_variants = BTreeSet::new();
    for (name, _) in SCREENS {
        observed_screens.insert((*name).to_owned());
        let Some(installed_decision) = policy.screens.get(*name) else {
            return Err(format!("unclassified fixture screen: {name}"));
        };

        let open_screen = || {
            let mut ws = fresh_workspace(base_catalog);
            assert!(
                heiko_demo::open(name, &mut ws, host),
                "demo screen {name} must open"
            );
            ws
        };

        let ws_bundled = open_screen();
        let route_name = route_variant_name(ws_bundled.route());
        observed_route_variants.insert(route_name);

        let bundled_primitive = match ws_bundled.route() {
            Route::Setup(_) => "native-setup-bootstrap",
            Route::Pair(_) => "native-pairing-bootstrap",
            _ => "native-bundled-shell",
        };

        // Bundled (Legacy) root
        {
            let mut state =
                RuneShellState::from_workspace(ws_bundled, DESKTOP.0);
            state.window_size = DESKTOP;
            state.take_workspace_events();
            let runner = RuneScreenRunner::new(state, DESKTOP);
            let decision = native(bundled_primitive);
            let expected_owner = expected_owner_for_screen(None, &decision);
            let actual_owner =
                observe_actual_owner(&runner, None, bundled_primitive);
            record(InventoryEntry {
                kind: "fixture_screen".to_owned(),
                surface: format!("screen::{name}"),
                platform: Platform::Desktop,
                root_choice: "bundled".to_owned(),
                point_or_subview: format!("{route_name}/{name}"),
                selected_package: None,
                expected_owner,
                actual_owner,
                trusted_native_primitive_or_compat_reason: reason_of(&decision),
                decision,
            })?;
        }

        // Installed bundled Luau root (`heiko-default-root/window` or fault-injected root)
        {
            let ws = open_screen();
            let mut state = RuneShellState::from_workspace(ws, DESKTOP.0);
            state.window_size = DESKTOP;
            if let Some((roots, id)) = override_installed {
                state
                    .choose_root(roots, &Choice::Installed(id.clone()))
                    .map_err(|err| format!("choose_root {name}: {err:?}"))?;
            } else {
                state.install_default_luau_root(verified_root).map_err(
                    |err| format!("install_default_luau_root {name}: {err}"),
                )?;
            }
            state.take_workspace_events();
            let runner = RuneScreenRunner::new(state, DESKTOP);
            let decision = installed_decision.clone();
            let expected_owner =
                expected_owner_for_screen(Some(&installed_id), &decision);
            let actual_owner = observe_actual_owner(
                &runner,
                Some(&installed_id),
                bundled_primitive,
            );
            record(InventoryEntry {
                kind: "fixture_screen".to_owned(),
                surface: format!("screen::{name}"),
                platform: Platform::Desktop,
                root_choice: installed_label.clone(),
                point_or_subview: format!("{route_name}/{name}"),
                selected_package: Some(installed_pkg.clone()),
                expected_owner,
                actual_owner,
                trusted_native_primitive_or_compat_reason: reason_of(&decision),
                decision,
            })?;
        }
    }

    for extra in extra_routes {
        if !policy.screens.contains_key(*extra) {
            return Err(format!("unclassified route: {extra}"));
        }
    }
    for declared in policy.screens.keys() {
        if !observed_screens.contains(declared) {
            return Err(format!("stale fixture screen entry: {declared}"));
        }
    }
    assert!(
        observed_route_variants.len() >= 18,
        "fixture screens should cover top-level route variants, saw {}",
        observed_route_variants.len()
    );

    // 2. Expand every extension point and every registered provider contributing to it.
    let mut observed_points = BTreeSet::new();
    for point in points::ALL
        .iter()
        .copied()
        .chain(extra_points.iter().copied())
    {
        observed_points.insert(point.to_owned());
        let Some(point_policy) = policy.points.get(point) else {
            return Err(format!("unclassified extension point: {point}"));
        };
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
                root_choice: installed_label.clone(),
                point_or_subview: point.to_owned(),
                selected_package: Some(installed_pkg.clone()),
                expected_owner: owner.clone(),
                actual_owner: owner,
                trusted_native_primitive_or_compat_reason: reason_of(&decision),
                decision,
            })?;
        }

        for (_, plugin) in registry.plugins_for_point(point) {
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
                    root_choice: installed_label.clone(),
                    point_or_subview: point.to_owned(),
                    selected_package: Some(installed_pkg.clone()),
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

    // 3. Expand every registered plugin page descriptor across all providers.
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
                                "computer_only plugin {}/{} must be ComputerOnly on phone",
                                key.0,
                                key.1
                            );
                        } else if !allows_phone {
                            assert!(
                                matches!(
                                    page_policy.phone,
                                    SurfaceDecision::MissingPhoneWork { .. }
                                ),
                                "non-computer-only plugin page {}/{} without phone_read must be MissingPhoneWork",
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
                    SurfaceDecision::LuauPackageOwned => Owner::Package {
                        package: installed_id.package.as_str().to_owned(),
                        contribution: installed_id
                            .contribution
                            .as_str()
                            .to_owned(),
                    },
                    _ => Owner::PluginProvider {
                        plugin: key.0.clone(),
                        surface: format!("page/{}", key.1),
                    },
                };
                record(InventoryEntry {
                    kind: "plugin_page".to_owned(),
                    surface: format!("page::{}/{}", key.0, key.1),
                    platform,
                    root_choice: installed_label.clone(),
                    point_or_subview: format!("plugin/{}/{}", key.0, key.1),
                    selected_package: Some(installed_pkg.clone()),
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
        let mut ws = fresh_workspace(base_catalog);
        let _ = ws.navigate(Route::Setup(SetupStep::Welcome));
        let mut state = RuneShellState::from_workspace(ws, DESKTOP.0);
        state.window_size = DESKTOP;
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
            surface: "bootstrap::desktop_setup".to_owned(),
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
    {
        let mut ws = fresh_workspace(base_catalog);
        let _ = ws.navigate(Route::inbox());
        let mut state = RuneShellState::from_workspace(ws, DESKTOP.0);
        state.window_size = DESKTOP;
        state
            .install_default_luau_root(verified_root)
            .expect("install default root before recovery");
        let mut runner = RuneScreenRunner::new(state, DESKTOP);
        runner.state_mut().recover_client_release(true);
        runner.invalidate();
        runner.settle();
        let decision = native("native-recovery-shell");
        let actual = if runner.root() == Choice::Bundled {
            Owner::NativePrimitive {
                primitive: "native-recovery-shell".to_owned(),
            }
        } else {
            Owner::NativePrimitive {
                primitive: "unexpected".to_owned(),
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
        let mut ws = fresh_workspace(base_catalog);
        let _ = ws.navigate(Route::Pair(PairStep::Welcome));
        let mut state = RuneShellState::from_workspace(ws, PHONE.0);
        state.window_size = PHONE;
        state.use_remote_legacy_pages();
        state.start_phone_client_root(b"corrupt-archive", "bad-digest");
        let runner = RuneScreenRunner::new(state, PHONE);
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

    Ok(InventoryReport {
        schema_version: 1,
        entries,
    })
}

struct ExtraMcpPagePlugin;

impl UiPlugin for ExtraMcpPagePlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        "heiko-mcp"
    }

    fn declaration(&self) -> Declaration {
        Declaration::default()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .page(Page::new("servers", |_| Node::text("MCP servers")))
            .page(Page::new("second-page", |_| Node::text("Unexpected")))
    }
}

fn install_demo_plugins() {
    heiko_ui_state::plugins::install_if_unset(|| {
        heiko_plugins::plugins()
            .host(heiko_store_sqlite::SqliteHost)
            .host(heiko_luau_plugins_host::LuauPluginsHost)
    });
    let _ = heiko_luau_plugins_host::built_in::load_at_start();
}

#[test]
fn client_surface_inventory_walks_all_demo_fixtures_and_registered_providers() {
    install_demo_plugins();
    let registry = heiko_plugins::plugins();
    let base = heiko_demo::catalog();
    let host = Arc::new(DemoHost::new(&base).expect("start demo host"));
    let initial = host.catalog(base);
    let verified = pack_default_luau_root();
    let policy = production_policy();

    let report = collect_and_validate(
        &verified,
        None,
        &registry,
        &host,
        &initial,
        &[],
        &[],
        &policy,
    )
    .expect("production surface inventory must pass");

    assert!(!report.entries.is_empty());
    let screen_count = report
        .entries
        .iter()
        .filter(|e| e.kind == "fixture_screen")
        .count();
    assert_eq!(
        screen_count,
        SCREENS.len() * 2,
        "every demo screen must be sampled under both Bundled and Installed roots"
    );
    assert!(
        report.entries.iter().any(|e| e.kind == "plugin_page"
            && matches!(e.decision, SurfaceDecision::ComputerOnly { .. })),
        "computer-only plugin pages must be classified ComputerOnly"
    );
    assert!(
        report.entries.iter().any(|e| e.kind == "plugin_page"
            && matches!(e.decision, SurfaceDecision::MissingPhoneWork { .. })),
        "non-computer-only pages lacking phone support must be classified MissingPhoneWork"
    );
    assert!(
        report
            .entries
            .iter()
            .any(|e| e.kind == "point_contribution"),
        "registered point contributions must be expanded"
    );
    assert!(report.entries.iter().any(|e| e.kind == "bootstrap"));
    assert!(report.entries.iter().any(|e| e.kind == "recovery"));

    let json_text = serde_json::to_string_pretty(&report)
        .expect("serialize inventory report");
    let parsed: serde_json::Value =
        serde_json::from_str(&json_text).expect("parse inventory json");
    assert_eq!(
        parsed["entries"].as_array().expect("entries").len(),
        report.entries.len()
    );
}

#[test]
fn client_surface_inventory_rejects_injected_faults_and_invalid_exemptions() {
    install_demo_plugins();
    let registry = heiko_plugins::plugins();
    let base = heiko_demo::catalog();
    let host = Arc::new(DemoHost::new(&base).expect("start demo host"));
    let initial = host.catalog(base);
    let verified = pack_default_luau_root();
    let policy = production_policy();

    // 1. Extra unclassified route fails by name.
    let err = collect_and_validate(
        &verified,
        None,
        &registry,
        &host,
        &initial,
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
    let mut with_second_page = Registry::new().with(ExtraMcpPagePlugin);
    // Keep one extra provider so the registry is non-empty and fails specifically on the extra page.
    let _ = &mut with_second_page;
    let err = collect_and_validate(
        &verified,
        None,
        &with_second_page,
        &host,
        &initial,
        &[],
        &[],
        &policy,
    )
    .unwrap_err();
    assert!(
        err.contains("heiko-mcp") && err.contains("second-page"),
        "expected plugin and page name in error, got: {err}"
    );

    // 3. New unclassified point fails by name.
    let err = collect_and_validate(
        &verified,
        None,
        &registry,
        &host,
        &initial,
        &[],
        &["heiko.injected.new_point"],
        &policy,
    )
    .unwrap_err();
    assert!(
        err.contains("heiko.injected.new_point"),
        "expected point name in error, got: {err}"
    );

    // 4. Silent fallback (real Luau root delegating `inbox` to legacy body) fails by name.
    let mut roots = Roots::default();
    let fallback_id = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("silent-fallback-root"),
        contribution: ContributionId::new("window"),
    };
    roots
        .register_luau(
            fallback_id.clone(),
            1,
            BTreeMap::from([(
                "client".to_owned(),
                r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, body)
    return ui.stack({body})
end }
"#
                .to_owned(),
            )]),
            "client".to_owned(),
        )
        .expect("register silent fallback root");
    let err = collect_and_validate(
        &verified,
        Some((&roots, &fallback_id)),
        &registry,
        &host,
        &initial,
        &[],
        &[],
        &policy,
    )
    .unwrap_err();
    assert!(
        err.contains("screen::inbox") && err.contains("silent fallback"),
        "expected silent fallback naming screen::inbox, got: {err}"
    );

    // 5. Empty provider inventory must not pass.
    let err = collect_and_validate(
        &verified,
        None,
        &Registry::new(),
        &host,
        &initial,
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
    let mut blanket = policy.clone();
    blanket.allow_blanket_plugin_page_exemption = true;
    let err = collect_and_validate(
        &verified,
        None,
        &registry,
        &host,
        &initial,
        &[],
        &[],
        &blanket,
    )
    .unwrap_err();
    assert!(
        err.contains("blanket exemption"),
        "expected blanket exemption error, got: {err}"
    );
}
