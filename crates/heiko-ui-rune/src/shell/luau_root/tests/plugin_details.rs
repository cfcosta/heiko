use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::plugin_details::{Action, StandingKind};
use heiko_ui_plugin::PluginValue;
use heiko_ui_state::{
    catalog::Catalog,
    route::Route,
    update::HostUpdate,
    workspace::WorkspaceEvent,
};
use serde_json::{Value, json};

use super::*;

const PLUGIN_DETAILS_ROOT: &str = r#"
local ui = require("heiko").ui
local plugin_details = require("plugin-details")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.plugin_details then
        return plugin_details.render(window.plugin_details, window, nav, children)
    end
    return ui.stack({ body })
end }
"#;

fn install_plugin_details_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("plugin-details-fixture"),
            [
                ("client".into(), PLUGIN_DETAILS_ROOT.into()),
                (
                    "plugin-details".into(),
                    include_str!(
                        "../../../../../../client/default/src/plugin-details.luau"
                    )
                    .into(),
                ),
                (
                    "plugin-chats".into(),
                    include_str!(
                        "../../../../../../client/default/src/plugin-chats.luau"
                    )
                    .into(),
                ),
            ]
            .into(),
        ),
        "client".into(),
    )
    .unwrap();
    state.install_local_root(root).unwrap();
}

fn catalog_with_luau(overview: Value) -> Catalog {
    let mut catalog = Catalog {
        projects: vec![Project::new("work", "Work", [])],
        ..Catalog::default()
    };
    catalog.plugin_data.insert(
        "heiko-luau-plugins".into(),
        PluginValue::from_json(overview),
    );
    catalog
}

fn overview_route() -> Route {
    Route::Plugin {
        plugin: "heiko-luau-plugins".into(),
        page: "luau-plugins".into(),
        params: BTreeMap::new(),
    }
}

fn entry_route(entry: &str) -> Route {
    Route::Plugin {
        plugin: "heiko-luau-plugins".into(),
        page: "luau-plugins".into(),
        params: BTreeMap::from([("entry".into(), entry.into())]),
    }
}

fn all_visible_text(runner: &RuneScreenRunner) -> Vec<String> {
    runner
        .elements()
        .into_iter()
        .filter(|el| !el.exiting)
        .flat_map(|el| [el.text, el.label].into_iter().flatten())
        .collect()
}

fn has_text_containing(runner: &RuneScreenRunner, needle: &str) -> bool {
    all_visible_text(runner)
        .iter()
        .any(|text| text.contains(needle))
}

#[test]
fn client_plugin_details_opens_equal_label_package_expands_failing_test_and_approves_candidate()
 {
    let overview = json!({
        "plugins": [
            {
                "name": "push-helper",
                "description": "Shared package label",
                "version": "1.0.0",
                "approval_digest": "digest-push-1",
                "standing": { "state": "active" },
                "keeps_earlier": false,
                "built_in": false,
                "overrides_built_in": false,
                "declaration": {
                    "name": "push-helper",
                    "hooks": { "before_tool": true },
                    "uses": { "tools": ["bash"] }
                },
                "tests": [
                    { "file": "tests/push.luau", "name": "push · allows safe branch", "passed": true }
                ]
            },
            {
                "name": "push-helper",
                "description": "Shared package label",
                "version": "2.0.0",
                "approval_digest": "digest-push-2",
                "standing": { "state": "failing" },
                "keeps_earlier": true,
                "built_in": false,
                "overrides_built_in": false,
                "declaration": {
                    "name": "push-helper",
                    "hooks": { "before_tool": true, "before_stop": true },
                    "uses": { "tools": ["bash"], "transcript": true }
                },
                "tests": [
                    { "file": "tests/push.luau", "name": "push · allows safe branch", "passed": true },
                    {
                        "file": "tests/push.luau",
                        "name": "push · blocks force push",
                        "passed": false,
                        "error": "expected force push to be blocked"
                    }
                ]
            },
            {
                "name": "net-reporter",
                "description": "Posts build summaries",
                "version": "1.2.0",
                "approval_digest": "digest-net-valid",
                "standing": { "state": "waiting", "grown": ["reaching `api.example`"] },
                "keeps_earlier": true,
                "built_in": false,
                "overrides_built_in": false,
                "declaration": {
                    "name": "net-reporter",
                    "hooks": { "run_end": true },
                    "uses": { "network": ["api.example"] }
                },
                "tests": [
                    { "file": "tests/net.luau", "name": "formats summary", "passed": true }
                ]
            }
        ]
    });

    for (width, height) in [(1440.0, 900.0), (390.0, 844.0)] {
        let mut state = workspace(width);
        state.window_size = (width, height);
        state.apply_host_update(
            &HostUpdate::Catalog(Box::new(catalog_with_luau(overview.clone()))),
            1,
        );
        state.navigate_workspace(overview_route());
        install_plugin_details_root(&mut state);

        let mut runner = RuneScreenRunner::new(state, (width, height));
        runner.settle();

        let ActiveRoot::Installed {
            client: Some(live), ..
        } = &runner.state().window_root
        else {
            panic!("expected installed Luau root");
        };
        let live = Arc::clone(live);
        {
            let guard = live.lock().unwrap();
            let rendered = guard.rendered.as_ref().expect("rendered frame");
            assert_eq!(
                rendered.owner.package.as_str(),
                "plugin-details-fixture"
            );
            assert_eq!(rendered.owner.contribution.as_str(), "window");
        }

        // Open the 2nd of the 2 equal-label `push-helper` packages (version 2.0.0).
        click(&mut runner, "Open push-helper 2.0.0");
        runner.settle();

        let captured = runner
            .state()
            .with_workspace(|ws| {
                super::super::plugin_details::PluginDetails::capture(
                    runner.state(),
                    ws,
                    &BTreeSet::new(),
                )
            })
            .expect("detail projection");
        let detail = captured.view.detail.as_ref().expect("detail view");
        let pkg = detail.package.as_ref().expect("matched 2.0.0 package");
        assert_eq!(pkg.name, "push-helper");
        assert_eq!(pkg.version.as_deref(), Some("2.0.0"));
        assert_eq!(pkg.standing, StandingKind::Failing);
        assert_eq!(pkg.passed_tests, 1);
        assert_eq!(pkg.failed_tests, 1);
        assert!(!pkg.is_verified());
        assert!(has_text_containing(
            &runner,
            "1 passed · 1 failed · unverified"
        ));
        assert!(!has_text_containing(
            &runner,
            "expected force push to be blocked"
        ));

        // Expand the failing test and assert its error becomes visible.
        click(
            &mut runner,
            "FAIL · tests/push.luau · push · blocks force push",
        );
        runner.settle();
        assert!(has_text_containing(
            &runner,
            "expected force push to be blocked"
        ));

        // Return to overview and open the distinct waiting candidate.
        click(&mut runner, "Your plugins");
        runner.settle();
        assert_eq!(route(runner.state()), overview_route());

        click(&mut runner, "Open net-reporter 1.2.0");
        runner.settle();
        assert!(has_text_containing(
            &runner,
            "Its new version wants reaching `api.example`."
        ));

        runner.state_mut().take_workspace_events();
        runner.click("plugin-details-allow").unwrap();
        let events = runner.state_mut().take_workspace_events();
        assert_eq!(
            events.len(),
            1,
            "expected exactly 1 Allow event: {events:?}"
        );
        match &events[0] {
            WorkspaceEvent::PluginAct { plugin, action, .. } => {
                assert_eq!(plugin, "heiko-luau-plugins");
                assert_eq!(
                    action,
                    &json!({
                        "act": "allow",
                        "plugin": "net-reporter",
                        "digest": "digest-net-valid",
                        "grown": ["reaching `api.example`"],
                    })
                );
            }
            other => {
                panic!("expected WorkspaceEvent::PluginAct, got {other:?}")
            }
        }
    }
}

#[test]
fn client_plugin_details_rejects_swapped_candidate_unverified_states_and_private_paths()
 {
    let initial_overview = json!({
        "error": "failed reading /Users/alice/private/repo/heiko.toml\nlocal secret = \"sk-live-999\"\nreturn heiko.plugin {}",
        "plugins": [
            {
                "name": "swap-pkg",
                "description": "Waiting candidate",
                "version": "1.0.0",
                "approval_digest": "digest-a",
                "standing": { "state": "waiting", "grown": ["reading the run's workspace"] },
                "keeps_earlier": true,
                "declaration": {
                    "name": "swap-pkg",
                    "uses": { "files": ["/home/alice/secret-dir", "workspace"] }
                },
                "tests": []
            },
            {
                "name": "empty-suite",
                "description": "Active but zero tests",
                "version": "0.1.0",
                "standing": { "state": "active" },
                "keeps_earlier": false,
                "tests": []
            },
            {
                "name": "broken-leaky",
                "description": "Has private path and source in diagnostics",
                "version": "0.2.0",
                "standing": {
                    "state": "broken",
                    "error": "[string \"local leaked_token = 'xyz'\"]:4: cannot open /home/bob/.ssh/id_ed25519\nfunction leak() end"
                },
                "keeps_earlier": false,
                "tests": [
                    {
                        "file": "/Users/alice/projects/secret/tests/bad.luau",
                        "name": "fails cleanly",
                        "passed": false,
                        "error": "read ~/private/token.txt failed\nlocal leaked_body = 42"
                    }
                ]
            }
        ]
    });

    let mut state = workspace(1440.0);
    state.window_size = (1440.0, 900.0);
    state.apply_host_update(
        &HostUpdate::Catalog(Box::new(catalog_with_luau(initial_overview))),
        1,
    );
    state.navigate_workspace(entry_route("swap-pkg"));
    install_plugin_details_root(&mut state);

    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    runner.settle();

    // Capture the open approval target while `digest-a` is shown.
    let before_swap = runner
        .state()
        .with_workspace(|ws| {
            super::super::plugin_details::PluginDetails::capture(
                runner.state(),
                ws,
                &BTreeSet::new(),
            )
        })
        .expect("swap-pkg projection");
    let old_approval = before_swap
        .approval_target()
        .expect("waiting approval target")
        .clone();
    assert_eq!(old_approval.digest, "digest-a");
    assert!(
        before_swap
            .view
            .detail
            .as_ref()
            .unwrap()
            .reaches
            .iter()
            .all(|item| !item.contains("/home/alice/secret-dir"))
    );

    // Swap candidate in catalog while approval is open -> new digest & expanded reach.
    let swapped_overview = json!({
        "plugins": [
            {
                "name": "swap-pkg",
                "description": "Waiting candidate",
                "version": "1.0.1",
                "approval_digest": "digest-b",
                "standing": { "state": "waiting", "grown": ["reaching `evil.example`"] },
                "keeps_earlier": true,
                "tests": []
            }
        ]
    });
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(catalog_with_luau(swapped_overview))),
        2,
    );
    runner.state_mut().take_workspace_events();

    // Old approval target MUST be rejected (no implicit reach grant).
    assert!(!super::super::plugin_details::approve_if_current(
        runner.state_mut(),
        &old_approval,
    ));
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Empty suite MUST NEVER present as verified.
    let empty_overview = json!({
        "plugins": [
            {
                "name": "empty-suite",
                "description": "Active but zero tests",
                "version": "0.1.0",
                "standing": { "state": "active" },
                "keeps_earlier": false,
                "tests": []
            }
        ]
    });
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(catalog_with_luau(empty_overview))),
        3,
    );
    runner
        .state_mut()
        .navigate_workspace(entry_route("empty-suite"));
    runner.settle();
    assert!(has_text_containing(&runner, "No tests · unverified"));
    assert!(!has_text_containing(&runner, "· verified"));

    // Missing entry MUST NEVER present as verified and has no approval slot.
    runner
        .state_mut()
        .navigate_workspace(entry_route("ghost-plugin"));
    runner.settle();
    let missing = runner
        .state()
        .with_workspace(|ws| {
            super::super::plugin_details::PluginDetails::capture(
                runner.state(),
                ws,
                &BTreeSet::new(),
            )
        })
        .expect("missing detail projection");
    let missing_detail = missing.view.detail.as_ref().unwrap();
    assert_eq!(
        missing_detail.missing_entry.as_deref(),
        Some("ghost-plugin")
    );
    assert!(missing_detail.package.is_none());
    assert!(!missing_detail.has_approval_slot);
    assert!(!has_text_containing(&runner, "· verified"));

    // Private paths & plugin source MUST NOT appear in diagnostics or rendered view.
    let leaky_overview = json!({
        "error": "failed reading /Users/alice/private/repo/heiko.toml\nlocal secret = \"sk-live-999\"\nreturn heiko.plugin {}",
        "plugins": [
            {
                "name": "broken-leaky",
                "description": "Diagnostic privacy check",
                "version": "0.2.0",
                "standing": {
                    "state": "broken",
                    "error": "[string \"local leaked_token = 'xyz'\"]:4: cannot open /home/bob/.ssh/id_ed25519\nfunction leak() end"
                },
                "keeps_earlier": false,
                "tests": [
                    {
                        "file": "/Users/alice/projects/secret/tests/bad.luau",
                        "name": "fails cleanly",
                        "passed": false,
                        "error": "read ~/private/token.txt failed\nlocal leaked_body = 42"
                    }
                ]
            }
        ]
    });
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(catalog_with_luau(leaky_overview))),
        4,
    );
    runner
        .state_mut()
        .navigate_workspace(entry_route("broken-leaky"));
    runner.settle();
    click(&mut runner, "FAIL · bad.luau · fails cleanly");
    runner.settle();

    let visible = all_visible_text(&runner).join("\n");
    for forbidden in [
        "/Users/alice",
        "/home/bob",
        "~/private",
        "sk-live-999",
        "leaked_token",
        "leaked_body",
        "return heiko.plugin",
        "function leak",
    ] {
        assert!(
            !visible.contains(forbidden),
            "private path or plugin source leaked: {forbidden:?} in:\n{visible}"
        );
    }

    // Stale action binding after catalog mutation is rejected.
    let stale_capture = runner
        .state()
        .with_workspace(|ws| {
            super::super::plugin_details::PluginDetails::capture(
                runner.state(),
                ws,
                &BTreeSet::new(),
            )
        })
        .unwrap();
    let stale_id = stale_capture.view.packages[0].id.clone();
    let stale_binding = stale_capture
        .view
        .bind(Action::SetEnabled {
            id: stale_id,
            enabled: false,
        })
        .unwrap();
    let mutated = json!({
        "plugins": [
            {
                "name": "broken-leaky",
                "description": "Now disabled",
                "version": "0.2.0",
                "standing": { "state": "disabled" },
                "keeps_earlier": false,
                "tests": []
            }
        ]
    });
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(catalog_with_luau(mutated))),
        5,
    );
    let fresh_capture = runner
        .state()
        .with_workspace(|ws| {
            super::super::plugin_details::PluginDetails::capture(
                runner.state(),
                ws,
                &BTreeSet::new(),
            )
        })
        .unwrap();
    assert!(!fresh_capture.admits(&stale_binding));
    runner.state_mut().take_workspace_events();
    let mut expanded = BTreeSet::new();
    fresh_capture.apply(runner.state_mut(), &stale_binding, &mut expanded);
    assert!(runner.state_mut().take_workspace_events().is_empty());
}
