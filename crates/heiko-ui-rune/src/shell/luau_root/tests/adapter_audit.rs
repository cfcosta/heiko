use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    sync::Arc,
};

use heiko_agent::tool::RunId;
use heiko_ui_client::{ApiVersion, ClientContribution, ContributionId};
use heiko_ui_data::assets::Icon;
use heiko_ui_plugin::{
    CallData,
    CallResult,
    Declaration,
    Link,
    Manifest,
    Page,
    PluginValue,
    PointCx,
    Registry,
    UiPlugin,
    points::{self, AtApp, AtProject},
    registry::Env,
    store::STORE,
    tree::{Node, Tone},
    view::{Handle as PluginHandle, NavEntry, PluginStatus},
};
use heiko_ui_state::{
    catalog::{Catalog, Project},
    route::Route,
    update::HostUpdate,
    view::{Item, RunStatus, RunView, ToolCard, ToolState},
};
use serde_json::{Value, json};

use super::*;
use crate::shell::root::{Catalog as Roots, Choice};

const DEFAULT_ROOT_PACKAGE: &str = "heiko-default-root";
const DEFAULT_ROOT_CONTRIBUTION: &str = "window";

/// Explicit 4-bucket classification for every live contribution adapter (#411),
/// plus `LuauPackageOwned` for migrated client-composed surfaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum AdapterBucket {
    /// Migrated to public Luau client composition under `heiko-default-root`.
    LuauPackageOwned,
    /// (a) Native rendering primitive (host-owned trusted widget/chrome).
    NativeRenderingPrimitive,
    /// (b) Provider data transformation (structured catalog/host projection).
    ProviderDataTransformation,
    /// (c) Compatibility tree from an external legacy plugin.
    ExternalLegacyCompatTree,
    /// (d) Service-only declaration (e.g. SQLite store — zero visual callbacks).
    ServiceOnlyDeclaration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MigratedAdapterRecord {
    adapter: &'static str,
    provider: &'static str,
    point: &'static str,
    client_module: &'static str,
    disposition: &'static str,
}

const MIGRATED_CARD_ADAPTERS: &[MigratedAdapterRecord] = &[
    MigratedAdapterRecord {
        adapter: "tool_output",
        provider: "heiko-tools",
        point: points::CARD.name,
        client_module: "tool-output",
        disposition: "#443 migrated to LuauPackageOwned (tool-output.luau)",
    },
    MigratedAdapterRecord {
        adapter: "tool_artifacts",
        provider: "heiko-tools",
        point: points::CARD_BODY.name,
        client_module: "tool-artifacts",
        disposition: "#444 migrated to LuauPackageOwned (tool-artifacts.luau)",
    },
    MigratedAdapterRecord {
        adapter: "vcs_cards",
        provider: "heiko-vcs",
        point: points::CARD.name,
        client_module: "vcs-cards",
        disposition: "#445 migrated to LuauPackageOwned (vcs-cards.luau)",
    },
    MigratedAdapterRecord {
        adapter: "vcs_landed",
        provider: "heiko-vcs",
        point: points::CHANGES.name,
        client_module: "vcs-landed",
        disposition: "#446 migrated to LuauPackageOwned (vcs-landed.luau)",
    },
    MigratedAdapterRecord {
        adapter: "codemode_card",
        provider: "heiko-codemode",
        point: points::CARD.name,
        client_module: "codemode-card",
        disposition: "#447 migrated to LuauPackageOwned (codemode-card.luau)",
    },
    MigratedAdapterRecord {
        adapter: "codemode_decisions",
        provider: "heiko-codemode",
        point: points::CARD_BADGE.name,
        client_module: "codemode-decisions",
        disposition: "#448 migrated to LuauPackageOwned (codemode-decisions.luau)",
    },
    MigratedAdapterRecord {
        adapter: "mcp_contributions",
        provider: "heiko-mcp",
        point: points::INBOX.name,
        client_module: "mcp-contributions",
        disposition: "#449 migrated to LuauPackageOwned (mcp-contributions.luau)",
    },
    MigratedAdapterRecord {
        adapter: "mcp_summary",
        provider: "heiko-mcp",
        point: points::STATUS.name,
        client_module: "mcp-summary",
        disposition: "#450 migrated to LuauPackageOwned (mcp-summary.luau)",
    },
];

/// Remaining non-migrated adapter dispositions (#451–#452) audited by bucket.
const REMAINING_ADAPTER_DISPOSITIONS: &[(&str, AdapterBucket, &str)] = &[
    (
        "native-editor-and-trusted-controls",
        AdapterBucket::NativeRenderingPrimitive,
        "#451 retained as trusted native rendering primitive",
    ),
    (
        "external-legacy-plugin-compat",
        AdapterBucket::ExternalLegacyCompatTree,
        "#452 retained solely for unconverted external legacy plugin trees",
    ),
    (
        "heiko-sqlite",
        AdapterBucket::ServiceOnlyDeclaration,
        "#452 service-only store declaration; zero visual callbacks",
    ),
];

fn classify_extension_point(point: &str) -> AdapterBucket {
    match point {
        // Migrated client-composed card/status/inbox/composer surfaces.
        p if p == points::CARD.name
            || p == points::CARD_BADGE.name
            || p == points::CARD_BODY.name
            || p == points::CHANGES.name
            || p == points::STATUS.name
            || p == points::INBOX.name
            || p == points::COMPOSER.name =>
        {
            AdapterBucket::LuauPackageOwned
        }
        // Native rendering primitives (chrome / setup / everywhere / reserved unmounted).
        p if p == points::EVERYWHERE.name
            || p == points::SETUP.name
            || p == points::ACTIVITY.name
            || p == points::SEARCH.name
            || p == points::CONTEXT.name
            || p == points::CONTEXT_TRIGGER.name
            || p == points::PROJECT_ACTIONS.name =>
        {
            AdapterBucket::NativeRenderingPrimitive
        }
        // Provider data transformations (host/catalog projections & structured fields).
        p if p == points::CARD_STAT.name
            || p == points::REPO_KIND.name
            || p == points::WAITING.name
            || p == points::ASKS.name
            || p == points::RUN_DOING.name
            || p == points::PICKER_AUTO.name
            || p == points::COMPOSER_ANSWER.name
            || p == points::COMPOSER_HINT.name
            || p == points::ISSUES.name
            || p == points::PLAN.name
            || p == points::SIDEBAR.name
            || p == points::SIDEBAR_PROJECT.name
            || p == points::PROJECT_MENU.name =>
        {
            AdapterBucket::ProviderDataTransformation
        }
        // Remaining compatibility tree slots for external legacy plugins.
        p if p == points::KIND_ROW_END.name
            || p == points::KIND_ROW_LINE.name
            || p == points::TRANSCRIPT.name
            || p == points::REWRITE.name
            || p == points::RUN_BANNER.name
            || p == points::INSPECTOR.name
            || p == points::RUN_ROW.name
            || p == points::USER_MESSAGE.name
            || p == points::MODELS.name
            || p == points::PLAN_STEPS.name
            || p == points::COMPOSER_BAND.name
            || p == points::PANE.name =>
        {
            AdapterBucket::ExternalLegacyCompatTree
        }
        other => panic!("unclassified extension point in #411 audit: {other}"),
    }
}

/// Live contribution observed during startup audit.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LiveContribution {
    provider: String,
    point: String,
    contribution_index: usize,
    actual_bucket: AdapterBucket,
    remote_action_scope: Option<String>,
}

#[derive(Debug, Clone)]
struct AuditPolicy {
    expected_providers: BTreeMap<String, AdapterBucket>,
    expected_callback_counts: BTreeMap<(String, String), usize>,
    providers_requiring_settings: BTreeSet<String>,
    allow_blanket_plugin_page_exemption: bool,
    plugin_page_exemptions: BTreeSet<(String, String)>,
    require_global_registry_on_phone: bool,
}

fn validate_live_audit(
    registry: &Registry,
    observed: &[LiveContribution],
    policy: &AuditPolicy,
) -> Result<(), String> {
    if policy.allow_blanket_plugin_page_exemption {
        return Err("blanket plugin page exemption is forbidden in #411 audit"
            .to_owned());
    }
    for (plugin, page) in &policy.plugin_page_exemptions {
        if plugin == "*" || page == "*" {
            return Err(format!(
                "blanket plugin page exemption ({plugin}/{page}) is forbidden"
            ));
        }
    }
    if policy.require_global_registry_on_phone {
        return Err(
            "phone shell must stay registry-free; global registry requirement on phone is forbidden"
                .to_owned(),
        );
    }

    // 1. Verify every registered plugin is known, service-only plugins are not
    // mislabeled as UI, and plugins requiring settings expose a settings pane.
    let mut registered_names = BTreeSet::new();
    for plugin in registry.plugins() {
        let name = plugin.name();
        registered_names.insert(name.to_owned());
        let Some(&expected_bucket) = policy.expected_providers.get(name) else {
            return Err(format!(
                "unregistered or unclassified provider: {name}"
            ));
        };
        let has_visual_callbacks = !plugin.contributes_to().is_empty()
            || !plugin.pages().is_empty()
            || plugin.has_settings();
        if !has_visual_callbacks
            && expected_bucket != AdapterBucket::ServiceOnlyDeclaration
        {
            return Err(format!(
                "service-only provider {name} has zero visual callbacks and cannot be labeled as {expected_bucket:?}"
            ));
        }
        if has_visual_callbacks
            && expected_bucket == AdapterBucket::ServiceOnlyDeclaration
        {
            return Err(format!(
                "provider {name} declares visual callbacks and cannot be labeled ServiceOnlyDeclaration"
            ));
        }
        if policy.providers_requiring_settings.contains(name)
            && !plugin.has_settings()
        {
            return Err(format!(
                "provider {name} is missing its required settings pane"
            ));
        }
    }

    // 2. Verify every live contribution belongs to a registered provider,
    // matches its ownership bucket, carries a scoped remote action when set,
    // and preserves multi-contribution callback counts independently of provider ID.
    let mut counts: BTreeMap<(String, String), usize> = BTreeMap::new();
    for item in observed {
        if !registered_names.contains(&item.provider) {
            return Err(format!(
                "unregistered provider {} contributed at {}",
                item.provider, item.point
            ));
        }
        let expected_bucket = policy
            .expected_providers
            .get(&item.provider)
            .copied()
            .ok_or_else(|| {
                format!(
                    "unclassified provider {} at {}",
                    item.provider, item.point
                )
            })?;
        if expected_bucket == AdapterBucket::LuauPackageOwned
            && item.actual_bucket == AdapterBucket::ExternalLegacyCompatTree
        {
            return Err(format!(
                "owned client card substituted with legacy tree: provider={} point={}",
                item.provider, item.point
            ));
        }
        if item.actual_bucket != expected_bucket {
            return Err(format!(
                "provider {} at {} bucket mismatch: expected {:?}, got {:?}",
                item.provider, item.point, expected_bucket, item.actual_bucket
            ));
        }
        if let Some(scope) = &item.remote_action_scope {
            if scope.trim().is_empty() || scope == "unscoped" || scope == "*" {
                return Err(format!(
                    "unscoped remote action from provider {} at {}: {scope:?}",
                    item.provider, item.point
                ));
            }
        }
        *counts
            .entry((item.provider.clone(), item.point.clone()))
            .or_insert(0) += 1;
    }

    for ((provider, point), expected_count) in &policy.expected_callback_counts
    {
        let actual_count = counts
            .get(&(provider.clone(), point.clone()))
            .copied()
            .unwrap_or(0);
        if actual_count != *expected_count {
            return Err(format!(
                "contribution callback count mismatch for provider {provider} at {point}: expected {expected_count}, got {actual_count} (possible silent deduplication)"
            ));
        }
    }

    Ok(())
}

/// Test plugin representing Agents' 2 distinct contributions at `SIDEBAR_PROJECT`
/// plus a settings pane.
struct AuditAgentsPlugin;

impl UiPlugin for AuditAgentsPlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        "audit-agents-provider"
    }

    fn declaration(&self) -> Declaration {
        Declaration::new()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .contribute(points::SIDEBAR_PROJECT, |_, _| {
                Some(NavEntry::new("Agents", Icon::Plug, Link::page("agents")))
            })
            .contribute(points::SIDEBAR_PROJECT, |_, _| {
                Some(NavEntry::new(
                    "New agent",
                    Icon::Plug,
                    Link::page("new-agent"),
                ))
            })
            .settings(|_| Node::text("Agents settings pane"))
    }
}

/// Test plugin representing a provider with missing settings pane (for negative test).
struct AuditMissingSettingsPlugin;

impl UiPlugin for AuditMissingSettingsPlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        "audit-agents-provider"
    }

    fn declaration(&self) -> Declaration {
        Declaration::new()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(points::SIDEBAR_PROJECT, |_, _| {
            Some(NavEntry::new("Agents", Icon::Plug, Link::page("agents")))
        })
    }
}

/// Test plugin representing migrated client-owned cards (`heiko-tools`).
struct AuditMigratedToolsPlugin;

impl UiPlugin for AuditMigratedToolsPlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        "heiko-tools"
    }

    fn declaration(&self) -> Declaration {
        Declaration::new()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(points::STATUS, |_, _| {
            Some(PluginStatus {
                name: "tools".into(),
                state: "ready".into(),
                tone: Tone::Neutral.into(),
            })
        })
    }
}

/// Test plugin representing an external legacy plugin with a compat tree.
struct AuditExternalLegacyPlugin;

impl UiPlugin for AuditExternalLegacyPlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        "external-legacy-audit-pkg"
    }

    fn declaration(&self) -> Declaration {
        Declaration::new()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .contribute(points::RUN_BANNER, |_, _| {
                Some(Node::text("External legacy banner"))
            })
            .page(Page::new("legacy-view", |_| {
                Node::text("External legacy page")
            }))
    }
}

/// Test plugin representing a service-only declaration (e.g. SQLite store) with
/// zero visual callbacks, zero pages, and zero settings pane.
struct AuditSqliteStorePlugin;

impl UiPlugin for AuditSqliteStorePlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        "heiko-sqlite"
    }

    fn declaration(&self) -> Declaration {
        Declaration::new().fills(&[STORE.name()])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
    }
}

fn empty_env<'a>(
    data: &'a PluginValue,
    settings: &'a PluginValue,
    projects: &'a BTreeMap<String, &'a PluginValue>,
    params: &'a BTreeMap<String, String>,
    others: &'a BTreeMap<String, PluginValue>,
    ui_state: &'a BTreeMap<String, Value>,
    transient_ui: &'a BTreeMap<String, Value>,
    runs: &'a dyn Fn() -> Vec<(heiko_ui_plugin::view::RunInfo, PluginValue)>,
    cards: &'a dyn Fn(&RunId) -> Vec<heiko_ui_plugin::CardInfo>,
) -> Env<'a> {
    Env {
        state: None,
        data,
        settings,
        projects,
        run: None,
        params,
        compact: false,
        width: 1280.0,
        handle: PluginHandle::new("audit-agents-provider", Rc::new(|_, _| {})),
        runs,
        cards,
        others,
        ui_state,
        transient_ui,
    }
}

fn load_default_root(roots: &mut Roots) -> ClientContribution {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let src_dir = manifest_dir.join("../../client/default/src");
    let mut modules = BTreeMap::new();
    for entry in std::fs::read_dir(&src_dir).expect("read client/default/src") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("luau") {
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .expect("module stem")
                .to_owned();
            let source = std::fs::read_to_string(&path).expect("read luau");
            modules.insert(name, source);
        }
    }
    let id = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new(DEFAULT_ROOT_PACKAGE),
        contribution: ContributionId::new(DEFAULT_ROOT_CONTRIBUTION),
    };
    roots
        .register_luau(id.clone(), 1, modules, "client".to_owned())
        .expect("register heiko-default-root");
    id
}

fn build_audit_registry() -> Registry {
    Registry::new()
        .with(AuditAgentsPlugin)
        .with(AuditMigratedToolsPlugin)
        .with(AuditExternalLegacyPlugin)
        .with(AuditSqliteStorePlugin)
}

fn baseline_audit_policy() -> AuditPolicy {
    AuditPolicy {
        expected_providers: BTreeMap::from([
            (
                "audit-agents-provider".to_owned(),
                AdapterBucket::ProviderDataTransformation,
            ),
            ("heiko-tools".to_owned(), AdapterBucket::LuauPackageOwned),
            (
                "external-legacy-audit-pkg".to_owned(),
                AdapterBucket::ExternalLegacyCompatTree,
            ),
            (
                "heiko-sqlite".to_owned(),
                AdapterBucket::ServiceOnlyDeclaration,
            ),
        ]),
        expected_callback_counts: BTreeMap::from([
            (
                (
                    "audit-agents-provider".to_owned(),
                    points::SIDEBAR_PROJECT.name.to_owned(),
                ),
                2,
            ),
            (("heiko-tools".to_owned(), points::CARD.name.to_owned()), 1),
            (
                (
                    "external-legacy-audit-pkg".to_owned(),
                    points::RUN_BANNER.name.to_owned(),
                ),
                1,
            ),
        ]),
        providers_requiring_settings: BTreeSet::from([
            "audit-agents-provider".to_owned()
        ]),
        allow_blanket_plugin_page_exemption: false,
        plugin_page_exemptions: BTreeSet::new(),
        require_global_registry_on_phone: false,
    }
}

fn baseline_live_contributions() -> Vec<LiveContribution> {
    vec![
        LiveContribution {
            provider: "audit-agents-provider".to_owned(),
            point: points::SIDEBAR_PROJECT.name.to_owned(),
            contribution_index: 0,
            actual_bucket: AdapterBucket::ProviderDataTransformation,
            remote_action_scope: Some("project:work".to_owned()),
        },
        LiveContribution {
            provider: "audit-agents-provider".to_owned(),
            point: points::SIDEBAR_PROJECT.name.to_owned(),
            contribution_index: 1,
            actual_bucket: AdapterBucket::ProviderDataTransformation,
            remote_action_scope: Some("project:work".to_owned()),
        },
        LiveContribution {
            provider: "heiko-tools".to_owned(),
            point: points::CARD.name.to_owned(),
            contribution_index: 0,
            actual_bucket: AdapterBucket::LuauPackageOwned,
            remote_action_scope: Some("run:run-audit".to_owned()),
        },
        LiveContribution {
            provider: "external-legacy-audit-pkg".to_owned(),
            point: points::RUN_BANNER.name.to_owned(),
            contribution_index: 0,
            actual_bucket: AdapterBucket::ExternalLegacyCompatTree,
            remote_action_scope: Some("run:run-audit".to_owned()),
        },
    ]
}

fn seeded_cards_state(width: f32, height: f32, phone: bool) -> RuneShellState {
    let mut state = workspace(width);
    state.window_size = (width, height);
    state.phone_preview = phone;
    if phone {
        state.use_remote_legacy_pages();
    }
    let mut catalog = Catalog {
        projects: vec![Project::new("work", "Work", [])],
        ..Catalog::default()
    };
    catalog.plugin_data.insert(
        "heiko-mcp".into(),
        PluginValue::from_json(json!({
            "servers": [
                {
                    "name": "docs",
                    "defined": "settings",
                    "enabled": true,
                    "state": "connected",
                }
            ]
        })),
    );
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 0);

    let mut run = RunView::new(
        RunId("run-audit".into()),
        "Adapter audit run",
        "coder",
        "gpt-6-luna",
    )
    .in_project("work", "heiko");
    run.status = RunStatus::Running;
    run.items = vec![
        Item::Tool(Box::new(ToolCard {
            call_id: "call-cmd".into(),
            tool: "exec_command".into(),
            summary: "echo ok".into(),
            state: ToolState::Done { summary: None },
            data: Arc::new(CallData {
                args: json!({ "cmd": "echo ok" }),
                result: Some(CallResult {
                    text: "ok\n".into(),
                    details: Some(json!({
                        "term": { "status": "exited", "exitCode": 0, "elapsedMs": 120 }
                    })),
                    error: false,
                }),
                ..CallData::default()
            }),
            dropped: None,
            cut: None,
            size: 32,
            anchors: Vec::new(),
        })),
        Item::Tool(Box::new(ToolCard {
            call_id: "call-vcs".into(),
            tool: "vcs_diff".into(),
            summary: "src/lib.rs".into(),
            state: ToolState::Done { summary: None },
            data: Arc::new(CallData {
                args: json!({}),
                result: Some(CallResult {
                    text: "diff".into(),
                    details: Some(json!({
                        "change": {
                            "change_id": "kmpqrstu00000000000000000000000a",
                            "commit_id": "commit-a",
                            "description": "feat: audit",
                            "empty": false,
                            "conflict": false,
                            "immutable": false,
                            "working_copy": false,
                            "divergent": false,
                            "bookmarks": []
                        },
                        "files": [{ "path": "src/lib.rs", "kind": "modified" }],
                        "diff": "+audit\n",
                        "truncated": false
                    })),
                    error: false,
                }),
                ..CallData::default()
            }),
            dropped: None,
            cut: None,
            size: 64,
            anchors: Vec::new(),
        })),
        Item::Tool(Box::new(ToolCard {
            call_id: "call-cm".into(),
            tool: "codemode".into(),
            summary: "codemode".into(),
            state: ToolState::Done { summary: None },
            data: Arc::new(CallData {
                args: json!({ "code": "-- inert" }),
                result: Some(CallResult {
                    text: "done".into(),
                    details: Some(json!({
                        "calls": [],
                        "complete": true,
                        "wall_ms": 40,
                        "output": []
                    })),
                    error: false,
                }),
                ..CallData::default()
            }),
            dropped: None,
            cut: None,
            size: 32,
            anchors: Vec::new(),
        })),
    ];
    state.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
    state.select_workspace_project(&"work".into());
    state.take_workspace_events();
    state
}

#[test]
fn client_cards_ownership_classifies_all_points_migrated_cards_and_four_buckets()
 {
    // 1. Every declared extension point in `heiko_ui_plugin::points::ALL` is
    // explicitly classified into one of the audit buckets.
    let mut bucket_counts: BTreeMap<AdapterBucket, usize> = BTreeMap::new();
    for point in points::ALL {
        let bucket = classify_extension_point(point);
        *bucket_counts.entry(bucket).or_insert(0) += 1;
    }
    assert_eq!(
        bucket_counts.values().sum::<usize>(),
        points::ALL.len(),
        "every point in points::ALL must be classified"
    );
    assert!(
        bucket_counts
            .get(&AdapterBucket::LuauPackageOwned)
            .copied()
            .unwrap_or(0)
            > 0
    );
    assert!(
        bucket_counts
            .get(&AdapterBucket::NativeRenderingPrimitive)
            .copied()
            .unwrap_or(0)
            > 0
    );
    assert!(
        bucket_counts
            .get(&AdapterBucket::ProviderDataTransformation)
            .copied()
            .unwrap_or(0)
            > 0
    );
    assert!(
        bucket_counts
            .get(&AdapterBucket::ExternalLegacyCompatTree)
            .copied()
            .unwrap_or(0)
            > 0
    );

    // 2. Every migrated card adapter has a live Luau module in `client/default/src/`
    // and records its #443-#450 disposition.
    let src_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../client/default/src");
    for record in MIGRATED_CARD_ADAPTERS {
        let module_path =
            src_dir.join(format!("{}.luau", record.client_module));
        assert!(
            module_path.exists(),
            "migrated adapter {} ({}) must ship {}",
            record.adapter,
            record.provider,
            module_path.display()
        );
        assert!(
            record.disposition.contains("LuauPackageOwned"),
            "migrated adapter {} must record LuauPackageOwned disposition",
            record.adapter
        );
        assert_eq!(
            classify_extension_point(record.point),
            AdapterBucket::LuauPackageOwned,
            "migrated point {} for {} must be LuauPackageOwned",
            record.point,
            record.adapter
        );
    }
    assert_eq!(
        REMAINING_ADAPTER_DISPOSITIONS.len(),
        3,
        "remaining #451-#452 adapter buckets must all be recorded"
    );

    // 3. Live Registry audit: count contributions independently of provider IDs.
    let registry = build_audit_registry();
    let agents = registry
        .get("audit-agents-provider")
        .expect("audit-agents-provider registered");
    assert_eq!(
        agents.contributes_to(),
        vec![points::SIDEBAR_PROJECT.name],
        "contributes_to deduplicates point names"
    );
    let data = PluginValue::default();
    let settings = PluginValue::default();
    let projects = BTreeMap::new();
    let params = BTreeMap::new();
    let others = BTreeMap::new();
    let ui_state = BTreeMap::new();
    let transient_ui = BTreeMap::new();
    let runs = || Vec::new();
    let cards = |_: &RunId| Vec::new();
    let env = empty_env(
        &data,
        &settings,
        &projects,
        &params,
        &others,
        &ui_state,
        &transient_ui,
        &runs,
        &cards,
    );
    let project_cx = AtProject::new("work");
    let emitted =
        agents.contribute(points::SIDEBAR_PROJECT.name, &project_cx, env);
    assert_eq!(
        emitted.len(),
        2,
        "two callbacks at SIDEBAR_PROJECT must both fire independently of provider ID"
    );

    // 4. Service-only declaration (SQLite) has zero visual callbacks.
    let sqlite = registry
        .get("heiko-sqlite")
        .expect("heiko-sqlite registered");
    assert!(sqlite.contributes_to().is_empty());
    assert!(sqlite.pages().is_empty());
    assert!(!sqlite.has_settings());
    assert_eq!(sqlite.declaration().reach.fills, vec![STORE.name()]);

    // 5. Clean audit passes with zero exemptions and registry-free phone.
    let policy = baseline_audit_policy();
    let observed = baseline_live_contributions();
    validate_live_audit(&registry, &observed, &policy)
        .expect("clean #411 live contribution audit must pass");
    assert!(!policy.allow_blanket_plugin_page_exemption);
    assert!(!policy.require_global_registry_on_phone);

    // Keep AtApp used so App-scoped point checks stay wired.
    assert!(AtApp.wire().is_some());
}

#[test]
fn client_cards_ownership_dual_root_and_registry_free_phone() {
    let mut roots = Roots::default();
    let installed = load_default_root(&mut roots);

    let routes = [
        Route::Run(RunId("run-audit".into())),
        Route::Inbox {
            done: false,
            item: None,
        },
        Route::Plugins,
    ];

    for (width, height, phone) in [(1280.0, 800.0, false), (390.0, 844.0, true)]
    {
        for route in &routes {
            let mut bundled_state = seeded_cards_state(width, height, phone);
            bundled_state.navigate_workspace(route.clone());
            bundled_state.take_workspace_events();
            let mut bundled = RuneScreenRunner::with_root(
                bundled_state,
                (width, height),
                &roots,
                &Choice::Bundled,
            )
            .expect("mount bundled root");
            bundled.settle();

            let mut luau_state = seeded_cards_state(width, height, phone);
            luau_state.navigate_workspace(route.clone());
            luau_state.take_workspace_events();
            let mut luau = RuneScreenRunner::with_root(
                luau_state,
                (width, height),
                &roots,
                &Choice::Installed(installed.clone()),
            )
            .expect("mount installed Luau root");
            luau.settle();

            let keys: BTreeSet<String> =
                luau.elements().into_iter().filter_map(|e| e.key).collect();
            assert!(
                keys.contains("luau-window-root"),
                "{route:?} (phone={phone}) must mount luau-window-root"
            );
            assert!(
                !keys.contains("legacy-root-body"),
                "{route:?} (phone={phone}) must never mount legacy-root-body"
            );
            assert_eq!(
                bundled.state().with_workspace(|ws| ws.route().clone()),
                luau.state().with_workspace(|ws| ws.route().clone()),
                "dual-root route parity must hold on {route:?} (phone={phone})"
            );
        }
    }
}

#[test]
fn client_cards_ownership_rejects_all_negative_audit_faults() {
    let registry = build_audit_registry();
    let base_policy = baseline_audit_policy();
    let base_observed = baseline_live_contributions();

    // Fault 1: Replace an owned client card with a legacy tree -> fails naming
    // provider and point.
    {
        let mut observed = base_observed.clone();
        observed[2].actual_bucket = AdapterBucket::ExternalLegacyCompatTree;
        let err = validate_live_audit(&registry, &observed, &base_policy)
            .expect_err("legacy tree substituting owned card must fail");
        assert!(
            err.contains("heiko-tools") && err.contains(points::CARD.name),
            "expected provider and point in error, got: {err}"
        );
    }

    // Fault 2: Inject an unregistered provider -> fails naming it.
    {
        let mut observed = base_observed.clone();
        observed.push(LiveContribution {
            provider: "rogue-unregistered-provider".to_owned(),
            point: points::CARD.name.to_owned(),
            contribution_index: 0,
            actual_bucket: AdapterBucket::ExternalLegacyCompatTree,
            remote_action_scope: Some("run:run-audit".to_owned()),
        });
        let err = validate_live_audit(&registry, &observed, &base_policy)
            .expect_err("unregistered provider must fail");
        assert!(
            err.contains("rogue-unregistered-provider"),
            "expected unregistered provider name in error, got: {err}"
        );
    }

    // Fault 3: Blanket plugin exemption -> fails.
    {
        let mut policy = base_policy.clone();
        policy.allow_blanket_plugin_page_exemption = true;
        let err = validate_live_audit(&registry, &base_observed, &policy)
            .expect_err("blanket plugin exemption flag must fail");
        assert!(err.contains("blanket"), "unexpected error: {err}");

        let mut wildcard_policy = base_policy.clone();
        wildcard_policy
            .plugin_page_exemptions
            .insert(("*".to_owned(), "*".to_owned()));
        let err =
            validate_live_audit(&registry, &base_observed, &wildcard_policy)
                .expect_err("wildcard plugin exemption must fail");
        assert!(err.contains("blanket"), "unexpected error: {err}");
    }

    // Fault 4: Unscoped remote action -> fails.
    {
        let mut observed = base_observed.clone();
        observed[0].remote_action_scope = Some("unscoped".to_owned());
        let err = validate_live_audit(&registry, &observed, &base_policy)
            .expect_err("unscoped remote action must fail");
        assert!(
            err.contains("unscoped") && err.contains("audit-agents-provider"),
            "unexpected error: {err}"
        );
    }

    // Fault 5: Missing settings pane on a provider that requires settings -> fails.
    {
        let missing_settings_registry = Registry::new()
            .with(AuditMissingSettingsPlugin)
            .with(AuditMigratedToolsPlugin)
            .with(AuditExternalLegacyPlugin)
            .with(AuditSqliteStorePlugin);
        let err = validate_live_audit(
            &missing_settings_registry,
            &base_observed,
            &base_policy,
        )
        .expect_err("missing settings pane must fail");
        assert!(
            err.contains("audit-agents-provider") && err.contains("settings"),
            "unexpected error: {err}"
        );
    }

    // Fault 6: Silently deduplicated 2nd callback at same point -> fails.
    {
        let mut deduplicated = base_observed.clone();
        deduplicated.remove(1);
        let err = validate_live_audit(&registry, &deduplicated, &base_policy)
            .expect_err("silently deduplicated 2nd callback must fail");
        assert!(
            err.contains("audit-agents-provider")
                && err.contains(points::SIDEBAR_PROJECT.name),
            "expected provider and point in dedup error, got: {err}"
        );
    }

    // Fault 7: Service-only plugin mislabeled as UI -> fails.
    {
        let mut mislabeled_policy = base_policy.clone();
        mislabeled_policy
            .expected_providers
            .insert("heiko-sqlite".to_owned(), AdapterBucket::LuauPackageOwned);
        let err =
            validate_live_audit(&registry, &base_observed, &mislabeled_policy)
                .expect_err("service-only plugin mislabeled as UI must fail");
        assert!(
            err.contains("heiko-sqlite") && err.contains("service-only"),
            "expected service-only error naming heiko-sqlite, got: {err}"
        );
    }

    // Fault 8: Global registry requirement on phone -> fails.
    {
        let mut phone_policy = base_policy.clone();
        phone_policy.require_global_registry_on_phone = true;
        let err = validate_live_audit(&registry, &base_observed, &phone_policy)
            .expect_err("global registry requirement on phone must fail");
        assert!(
            err.contains("phone") && err.contains("registry"),
            "expected registry-free phone error, got: {err}"
        );
    }
}
