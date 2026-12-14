use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    plugin_directory::Action as PluginDirectoryAction,
};
use heiko_ui_plugin::PluginValue;
use heiko_ui_state::{catalog::SlotInfo, models::ModelChoice};
use serde_json::json;

use super::*;
use crate::shell::root::{Catalog as Roots, Choice};

const MANAGEMENT_LEGACY_BODY_REASON: &str =
    "management routes cannot fall back to the legacy body";
const SECRET_CANARY: &str = "ts-synthetic-canary-406-never-leak";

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
        package: PackageId::new("heiko-default-root"),
        contribution: ContributionId::new("window"),
    };
    roots
        .register_luau(id.clone(), 1, modules, "client".to_owned())
        .expect("register heiko-default-root");
    id
}

fn management_catalog(digest: &str) -> Catalog {
    let mut catalog = Catalog {
        projects: vec![Project::new("work", "Work layout", [])],
        slots: vec![SlotInfo {
            name: "heiko.provider".into(),
            candidates: vec!["provider-one".into(), "provider-two".into()],
        }],
        ..Catalog::default()
    };
    catalog.models.settings.set_default(
        "coder",
        ModelChoice::new(
            "model-to-keep",
            heiko_ui_state::models::Effort::Medium,
        ),
    );
    catalog.plugin_data.insert(
        "heiko-decide".into(),
        PluginValue::from_json(json!({ "keyed": false })),
    );
    catalog.plugin_data.insert(
        "heiko-mcp".into(),
        PluginValue::from_json(json!({
            "servers": [
                {
                    "name": "files",
                    "defined": "settings",
                    "enabled": true,
                    "state": "connected",
                }
            ]
        })),
    );
    catalog.plugin_data.insert(
        "heiko-luau-plugins".into(),
        PluginValue::from_json(json!({
            "plugins": [
                {
                    "name": "waiting-plugin",
                    "version": "1.0.0",
                    "approval_digest": digest,
                    "standing": { "state": "waiting", "grown": ["ui"] }
                },
                {
                    "name": "alpha",
                    "version": "1.0.0",
                    "approval_digest": digest,
                    "standing": { "state": "active" }
                }
            ]
        })),
    );
    catalog
}

fn seeded_management_state(
    width: f32,
    height: f32,
    phone: bool,
    digest: &str,
) -> RuneShellState {
    let mut state = workspace(width);
    state.window_size = (width, height);
    state.phone_preview = phone;
    state.apply_host_update(
        &HostUpdate::Catalog(Box::new(management_catalog(digest))),
        0,
    );
    state.select_workspace_project(&"work".into());
    state.take_workspace_events();
    state
}

fn assert_canary_absent(runner: &RuneScreenRunner, canary: &str) {
    let (input, _) = Input::capture(
        runner.state(),
        runner.viewport(),
        None,
        &PackageId::new("heiko-default-root"),
        None,
    );
    assert!(
        !input.props().to_string().contains(canary),
        "secret canary leaked into Luau props"
    );
    assert!(
        !runner.accessibility_json().to_string().contains(canary),
        "secret canary leaked into accessibility tree"
    );
    assert!(
        !format!("{:?}", runner.elements()).contains(canary),
        "secret canary leaked into rendered elements"
    );
    assert!(
        runner.state().synced_plugin_inputs.is_empty(),
        "trusted secret input must never enter synced_plugin_inputs"
    );
}

#[test]
fn client_management_ownership_dual_root_routes_and_fault_rejection() {
    let mut roots = Roots::default();
    let installed = load_default_root(&mut roots);
    let body_fault = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("faulted-management-body-root"),
        contribution: ContributionId::new("window"),
    };
    roots
        .register_luau(
            body_fault.clone(),
            1,
            [(
                "client".to_owned(),
                r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, body)
    return ui.stack({ body })
end }
"#
                .to_owned(),
            )]
            .into(),
            "client".to_owned(),
        )
        .expect("register faulted management body root");

    // 1. Dual-root parity on ported management routes owned by heiko-default-root
    // without legacy-root-body across desktop and phone.
    let ported_owned_routes = [
        Route::Plugins,
        Route::Plugin {
            plugin: "heiko-decide".into(),
            page: "key".into(),
            params: BTreeMap::new(),
        },
        Route::Plugin {
            plugin: "heiko-mcp".into(),
            page: "servers".into(),
            params: BTreeMap::new(),
        },
        Route::Plugin {
            plugin: "heiko-mcp".into(),
            page: "servers".into(),
            params: [("project".into(), "work".into())].into(),
        },
        Route::Plugin {
            plugin: "heiko-luau-plugins".into(),
            page: "luau-plugins".into(),
            params: [("entry".into(), "alpha".into())].into(),
        },
    ];

    for (width, height, phone) in [(1280.0, 800.0, false), (390.0, 844.0, true)]
    {
        for route in &ported_owned_routes {
            let mut bundled_state =
                seeded_management_state(width, height, phone, "v1");
            bundled_state.navigate_workspace(route.clone());
            bundled_state.take_workspace_events();
            let mut bundled = RuneScreenRunner::with_root(
                bundled_state,
                (width, height),
                &roots,
                &Choice::Bundled,
            )
            .expect("mount bundled management route");
            bundled.settle();

            let mut luau_state =
                seeded_management_state(width, height, phone, "v1");
            luau_state.navigate_workspace(route.clone());
            luau_state.take_workspace_events();
            let mut luau = RuneScreenRunner::with_root(
                luau_state,
                (width, height),
                &roots,
                &Choice::Installed(installed.clone()),
            )
            .expect("mount luau management route");
            luau.settle();

            let keys: BTreeSet<String> =
                luau.elements().into_iter().filter_map(|e| e.key).collect();
            assert!(
                keys.contains("luau-window-root"),
                "{route:?} must mount luau-window-root"
            );
            assert!(
                !keys.contains("legacy-root-body"),
                "{route:?} must never mount legacy-root-body"
            );
            assert_eq!(
                bundled.state().with_workspace(|ws| ws.route().clone()),
                luau.state().with_workspace(|ws| ws.route().clone()),
            );
        }

        // 2. Negative fault #1: faulted Luau root returning `body` is rejected on
        // Route::Plugins and every ported management Route::Plugin page.
        let forbidden_routes = [
            Route::Plugins,
            Route::Plugin {
                plugin: "heiko-agents".into(),
                page: "agents".into(),
                params: BTreeMap::new(),
            },
            Route::Plugin {
                plugin: "heiko-agents".into(),
                page: "new-agent".into(),
                params: BTreeMap::new(),
            },
            Route::Plugin {
                plugin: "heiko-mcp".into(),
                page: "servers".into(),
                params: BTreeMap::new(),
            },
            Route::Plugin {
                plugin: "heiko-luau-plugins".into(),
                page: "luau-plugins".into(),
                params: BTreeMap::new(),
            },
            Route::Plugin {
                plugin: "heiko-decide".into(),
                page: "key".into(),
                params: BTreeMap::new(),
            },
        ];

        for route in &forbidden_routes {
            let mut fault_state =
                seeded_management_state(width, height, phone, "v1");
            fault_state.navigate_workspace(route.clone());
            let Err(err) = RuneScreenRunner::with_root(
                fault_state,
                (width, height),
                &roots,
                &Choice::Installed(body_fault.clone()),
            ) else {
                panic!(
                    "faulted management body root must be rejected on {route:?}"
                );
            };
            let summary = format!("{err:?}");
            assert!(
                summary.contains(MANAGEMENT_LEGACY_BODY_REASON),
                "unexpected rejection on {route:?}: {summary}"
            );
        }

        // 3. Compatibility adapter is retained for unconverted external plugin pages.
        let mut compat_state =
            seeded_management_state(width, height, phone, "v1");
        compat_state.navigate_workspace(Route::Plugin {
            plugin: "external-compat-plugin".into(),
            page: "custom".into(),
            params: BTreeMap::new(),
        });
        let mut compat = RuneScreenRunner::with_root(
            compat_state,
            (width, height),
            &roots,
            &Choice::Installed(body_fault.clone()),
        )
        .expect("unconverted external plugin page retains compat adapter");
        compat.settle();
    }
}

#[test]
fn client_management_ownership_rejects_substituted_legacy_settings_tree_with_matching_heading()
 {
    let mut roots = Roots::default();
    let heading_spoof = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("faulted-heading-spoof-root"),
        contribution: ContributionId::new("window"),
    };
    roots
        .register_luau(
            heading_spoof.clone(),
            1,
            [(
                "client".to_owned(),
                r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, body)
    return ui.stack({
        ui.text("Plugins"),
        ui.text("TypeSafe key"),
        ui.text("MCP servers"),
        body,
    })
end }
"#
                .to_owned(),
            )]
            .into(),
            "client".to_owned(),
        )
        .expect("register heading spoof root");

    let routes = [
        Route::Plugins,
        Route::Plugin {
            plugin: "heiko-decide".into(),
            page: "key".into(),
            params: BTreeMap::new(),
        },
        Route::Plugin {
            plugin: "heiko-mcp".into(),
            page: "servers".into(),
            params: BTreeMap::new(),
        },
    ];

    for route in routes {
        let mut state = seeded_management_state(1280.0, 800.0, false, "v1");
        state.navigate_workspace(route.clone());
        let Err(err) = RuneScreenRunner::with_root(
            state,
            (1280.0, 800.0),
            &roots,
            &Choice::Installed(heading_spoof.clone()),
        ) else {
            panic!(
                "substituted legacy settings tree with matching heading must be rejected on {route:?}"
            );
        };
        let summary = format!("{err:?}");
        assert!(
            summary.contains(MANAGEMENT_LEGACY_BODY_REASON),
            "unexpected rejection for heading spoof on {route:?}: {summary}"
        );
    }
}

#[test]
fn client_management_ownership_rejects_stale_scope_and_preserves_trusted_secret_boundary()
 {
    let mut roots = Roots::default();
    let installed = load_default_root(&mut roots);

    // 1. Negative fault #2: stale action handle captured before a scope/digest
    // refresh is rejected with zero side effects.
    let mut state = seeded_management_state(1280.0, 800.0, false, "scope-a");
    state.navigate_workspace(Route::Plugins);
    state.take_workspace_events();
    let mut runner = RuneScreenRunner::with_root(
        state,
        (1280.0, 800.0),
        &roots,
        &Choice::Installed(installed.clone()),
    )
    .expect("mount Plugins under heiko-default-root");
    runner.settle();

    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("expected installed Luau root on Route::Plugins");
    };
    let live = Arc::clone(live);
    let stale_handle = {
        let live = live.lock().unwrap();
        let rendered = live.rendered.as_ref().unwrap();
        assert_eq!(rendered.owner.package.as_str(), "heiko-default-root");
        let control = rendered
            .frame
            .base_controls
            .iter()
            .find(|control| {
                matches!(
                    &rendered.frame.targets[*control],
                    Effect::PluginDirectory(binding)
                        if matches!(
                            binding.action,
                            PluginDirectoryAction::SetEnabled {
                                enabled: false,
                                ..
                            }
                        )
                )
            })
            .expect("SetEnabled(false) control on waiting-plugin");
        live.registry
            .handle(rendered.mount, control)
            .expect("handle for stale control")
    };

    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(management_catalog("scope-b"))),
        0,
    );
    runner.invalidate();
    runner.settle();
    runner.state_mut().take_workspace_events();

    live.lock().unwrap().activate(
        runner.state_mut(),
        stale_handle,
        Source::Pointer,
    );
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "stale scope handle must not emit WorkspaceEvent"
    );

    // 2. Negative fault #4: trusted secret entry on heiko-decide/key keeps
    // secret material out of Luau props/elements/synced_plugin_inputs and
    // cancels cleanly across scope changes without emitting PluginAct.
    let mut key_state =
        seeded_management_state(1280.0, 800.0, false, "scope-key");
    key_state.navigate_workspace(Route::Plugin {
        plugin: "heiko-decide".into(),
        page: "key".into(),
        params: BTreeMap::new(),
    });
    key_state.take_workspace_events();
    let mut key_runner = RuneScreenRunner::with_root(
        key_state,
        (1280.0, 800.0),
        &roots,
        &Choice::Installed(installed),
    )
    .expect("mount heiko-decide/key under heiko-default-root");
    key_runner.settle();

    click(&mut key_runner, "Add TypeSafe key");
    key_runner
        .click("decide-key-input")
        .expect("trusted decide-key-input slot must be mounted");
    key_runner.send_key(rune::KeyEvent {
        key: rune::Key::Text(SECRET_CANARY.into()),
        mods: rune::Mods::default(),
    });
    assert_canary_absent(&key_runner, SECRET_CANARY);

    // Scope change before confirm cancels key entry without emitting PluginAct.
    key_runner.state_mut().navigate_workspace(Route::Plugins);
    key_runner.invalidate();
    key_runner.settle();
    let events = key_runner.state_mut().take_workspace_events();
    assert!(
        !events.iter().any(|event| matches!(
            event,
            WorkspaceEvent::PluginAct { plugin, .. } if plugin == "heiko-decide"
        )),
        "scope change before confirm must not emit heiko-decide PluginAct: {events:?}"
    );
    assert_canary_absent(&key_runner, SECRET_CANARY);
}
