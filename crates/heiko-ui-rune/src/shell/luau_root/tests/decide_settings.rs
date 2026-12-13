use std::collections::BTreeMap;

use heiko_ui_client::decide_settings::{
    Action,
    KEY_PAGE,
    KeyStatus,
    PLUGIN_NAME,
    Placement,
};
use heiko_ui_plugin::PluginValue;
use serde_json::json;

use super::*;

const SYNTHETIC_KEY: &str = "ts-synthetic-canary-370-never-leak";
const INVALID_KEY: &str = "bad key with spaces 370";
const EXTRA_SECRET_CANARY: &str = "private-auth-decision-canary-370";

const DECIDE_ROOT: &str = r#"
local ui = require("heiko").ui
local decide = require("decide-settings")

return ui.root { id = "window", render = function(window, nav, body, children)
    if window.decide_settings then
        return decide.render(window.decide_settings, nav, children)
    end
    return body
end }
"#;

fn install_decide_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), DECIDE_ROOT.into()),
                (
                    "decide-settings".into(),
                    include_str!(
                        "../../../../../../client/default/src/decide-settings.luau"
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

fn publish_decide_data(
    runner: &mut RuneScreenRunner,
    data: Option<serde_json::Value>,
) {
    let state = runner.state_mut();
    let mut catalog =
        state.with_workspace(|workspace| workspace.synced.catalog.clone());
    match data {
        Some(value) => {
            catalog
                .plugin_data
                .insert(PLUGIN_NAME.into(), PluginValue::from_json(value));
        }
        None => {
            catalog.plugin_data.remove(PLUGIN_NAME);
        }
    }
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 0);
    runner.invalidate();
    runner.settle();
}

fn capture_view(
    runner: &RuneScreenRunner,
) -> Option<heiko_ui_client::decide_settings::View> {
    let (input, _) = Input::capture(
        runner.state(),
        runner.viewport(),
        None,
        &PackageId::new("heiko-default-root"),
        None,
    );
    input.decide_settings
}

fn assert_canary_absent(runner: &RuneScreenRunner, canary: &str) {
    let (input, _) = Input::capture(
        runner.state(),
        runner.viewport(),
        None,
        &PackageId::new("heiko-default-root"),
        None,
    );
    let props = input.props().to_string();
    assert!(!props.contains(canary), "canary leaked into Luau props");
    let a11y = runner.accessibility_json().to_string();
    assert!(
        !a11y.contains(canary),
        "canary leaked into accessibility tree"
    );
    assert!(
        !format!("{:?}", runner.elements()).contains(canary),
        "canary leaked into rendered elements"
    );
    assert!(
        runner.state().synced_plugin_inputs.is_empty(),
        "decide key input must never enter synced_plugin_inputs"
    );
}

#[test]
fn client_decide_settings_navigates_saves_observes_and_forgets_from_models_and_deeplink()
 {
    let mut state = workspace(1440.0);
    state.navigate_workspace(Route::Models);
    install_decide_root(&mut state);
    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));

    publish_decide_data(&mut runner, Some(json!({ "keyed": false })));
    let models_view = capture_view(&runner).expect("models decide view");
    assert_eq!(models_view.placement, Placement::Models);
    assert_eq!(models_view.status, KeyStatus::Unconfigured);
    assert!(models_view.can_enter_key);
    assert!(!models_view.can_forget);

    // Save synthetic key from Models placement.
    runner.state_mut().take_workspace_events();
    click(&mut runner, "Add TypeSafe key");
    runner.click("decide-key-input").unwrap();
    runner.send_key(rune::KeyEvent {
        key: rune::Key::Text(SYNTHETIC_KEY.into()),
        mods: rune::Mods::default(),
    });
    assert_canary_absent(&runner, SYNTHETIC_KEY);
    runner.click("decide-key-save").unwrap();

    let models_save = runner.state_mut().take_workspace_events();
    let [
        WorkspaceEvent::PluginAct {
            plugin,
            action: models_save_action,
            ..
        },
    ] = models_save.as_slice()
    else {
        panic!("expected single PluginAct on Models save, got {models_save:?}");
    };
    assert_eq!(plugin, PLUGIN_NAME);
    assert_eq!(
        *models_save_action,
        json!({ "do": "key", "key": SYNTHETIC_KEY })
    );
    assert_canary_absent(&runner, SYNTHETIC_KEY);

    // Observe configured status and safe usage summary line.
    publish_decide_data(
        &mut runner,
        Some(json!({
            "keyed": true,
            "stats": {
                "model": "jev-1.13",
                "requests": 4,
                "input_tokens": 1800,
                "spent": 0.0001,
                "latency_p50_ms": 190,
                "failed": 1
            }
        })),
    );
    let configured = capture_view(&runner).expect("configured models view");
    assert_eq!(configured.status, KeyStatus::Configured);
    assert_eq!(
        configured.stats_line.as_deref(),
        Some(
            "jev-1.13 · 4 requests · 1800 input tokens · p50 190 ms · 1 failed"
        )
    );
    assert!(!configured.can_enter_key);
    assert!(configured.can_forget);

    // Forget from Models placement.
    runner.state_mut().take_workspace_events();
    click(&mut runner, "Remove");
    let models_forget = runner.state_mut().take_workspace_events();
    let [
        WorkspaceEvent::PluginAct {
            plugin,
            action: models_forget_action,
            ..
        },
    ] = models_forget.as_slice()
    else {
        panic!(
            "expected single PluginAct on Models forget, got {models_forget:?}"
        );
    };
    assert_eq!(plugin, PLUGIN_NAME);
    assert_eq!(*models_forget_action, json!({ "do": "key", "key": null }));

    // Navigate from Models to the dedicated KeyPage.
    click(&mut runner, "Open key page");
    assert_eq!(
        route(runner.state()),
        Route::Plugin {
            plugin: PLUGIN_NAME.into(),
            page: KEY_PAGE.into(),
            params: BTreeMap::new(),
        }
    );

    // Also verify deep-link route with query params behaves identically.
    let mut deeplink_params = BTreeMap::new();
    deeplink_params.insert("from".into(), "agents".into());
    runner.state_mut().navigate_workspace(Route::Plugin {
        plugin: PLUGIN_NAME.into(),
        page: KEY_PAGE.into(),
        params: deeplink_params.clone(),
    });
    publish_decide_data(&mut runner, Some(json!({ "keyed": false })));
    let deeplink_view = capture_view(&runner).expect("deeplink view");
    assert_eq!(deeplink_view.placement, Placement::KeyPage);
    assert_eq!(deeplink_view.status, KeyStatus::Unconfigured);

    runner.state_mut().take_workspace_events();
    click(&mut runner, "Add TypeSafe key");
    runner.click("decide-key-input").unwrap();
    runner.send_key(rune::KeyEvent {
        key: rune::Key::Text(SYNTHETIC_KEY.into()),
        mods: rune::Mods::default(),
    });
    assert_canary_absent(&runner, SYNTHETIC_KEY);
    runner.click("decide-key-save").unwrap();

    let deeplink_save = runner.state_mut().take_workspace_events();
    let [
        WorkspaceEvent::PluginAct {
            plugin,
            action: deeplink_save_action,
            ..
        },
    ] = deeplink_save.as_slice()
    else {
        panic!(
            "expected single PluginAct on deep link save, got {deeplink_save:?}"
        );
    };
    assert_eq!(plugin, PLUGIN_NAME);
    assert_eq!(deeplink_save_action, models_save_action);

    publish_decide_data(
        &mut runner,
        Some(json!({
            "keyed": true,
            "stats": {
                "model": "jev-1.13",
                "requests": 4,
                "input_tokens": 1800,
                "spent": 0.0001,
                "latency_p50_ms": 190,
                "failed": 1
            }
        })),
    );
    assert_eq!(
        capture_view(&runner).unwrap().stats_line,
        configured.stats_line
    );

    runner.state_mut().take_workspace_events();
    click(&mut runner, "Remove");
    let deeplink_forget = runner.state_mut().take_workspace_events();
    let [
        WorkspaceEvent::PluginAct {
            plugin,
            action: deeplink_forget_action,
            ..
        },
    ] = deeplink_forget.as_slice()
    else {
        panic!(
            "expected single PluginAct on deep link forget, got {deeplink_forget:?}"
        );
    };
    assert_eq!(plugin, PLUGIN_NAME);
    assert_eq!(deeplink_forget_action, models_forget_action);
    assert_eq!(
        route(runner.state()),
        Route::Plugin {
            plugin: PLUGIN_NAME.into(),
            page: KEY_PAGE.into(),
            params: deeplink_params,
        }
    );
}

#[test]
fn client_decide_settings_rejects_scope_change_stale_success_invalid_and_unreadable_key()
 {
    let mut state = workspace(1440.0);
    state.navigate_workspace(Route::Models);
    install_decide_root(&mut state);
    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    publish_decide_data(&mut runner, Some(json!({ "keyed": false })));

    // 1. Capture a valid RequestEntry handle before state transitions.
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("expected installed Luau root");
    };
    let live = Arc::clone(live);
    let stale_request = {
        let guard = live.lock().unwrap();
        let rendered = guard.rendered.as_ref().unwrap();
        assert_eq!(rendered.owner.package.as_str(), "heiko-default-root");
        let control = rendered
            .frame
            .base_controls
            .iter()
            .find(|control| {
                matches!(
                    &rendered.frame.targets[*control],
                    Effect::DecideSettings(binding)
                        if matches!(binding.action, Action::RequestEntry {})
                )
            })
            .expect("request_entry control");
        guard.registry.handle(rendered.mount, control).unwrap()
    };

    // 2. Invalid credential is rejected without echoing the input or emitting PluginAct.
    runner.state_mut().take_workspace_events();
    click(&mut runner, "Add TypeSafe key");
    runner.click("decide-key-input").unwrap();
    runner.send_key(rune::KeyEvent {
        key: rune::Key::Text(INVALID_KEY.into()),
        mods: rune::Mods::default(),
    });
    assert_canary_absent(&runner, INVALID_KEY);
    runner.click("decide-key-save").unwrap();
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert_canary_absent(&runner, INVALID_KEY);

    // 3. Scope change before confirm wipes the buffer and emits nothing.
    runner.click("decide-key-input").unwrap();
    runner.send_key(rune::KeyEvent {
        key: rune::Key::Text(SYNTHETIC_KEY.into()),
        mods: rune::Mods::default(),
    });
    assert_canary_absent(&runner, SYNTHETIC_KEY);
    runner.state_mut().navigate_workspace(Route::inbox());
    runner.invalidate();
    runner.settle();
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert!(
        !runner
            .state()
            .plugin_inputs
            .values()
            .any(|edit| edit.text.contains(SYNTHETIC_KEY)),
        "scope change must wipe pending key input"
    );

    // 4. Stale binding replay after state becomes Configured is rejected.
    runner.state_mut().navigate_workspace(Route::Models);
    publish_decide_data(&mut runner, Some(json!({ "keyed": true })));
    runner.state_mut().take_workspace_events();
    live.lock().unwrap().activate(
        runner.state_mut(),
        stale_request,
        Source::Pointer,
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // 5. Missing and malformed plugin_data map to Unreadable, disabling all ops
    //    and redacting any unexpected fields.
    for malformed in [
        None,
        Some(json!("not-an-object")),
        Some(json!({ "keyed": "yes", "secret": EXTRA_SECRET_CANARY })),
        Some(json!({
            "keyed": true,
            "stats": "corrupt",
            "authorization": EXTRA_SECRET_CANARY
        })),
    ] {
        publish_decide_data(&mut runner, malformed);
        let view = capture_view(&runner).expect("unreadable view");
        assert_eq!(view.status, KeyStatus::Unreadable);
        assert!(!view.can_enter_key);
        assert!(!view.can_forget);
        assert!(!view.has_key_slot);
        assert!(view.stats_line.is_none());
        assert_canary_absent(&runner, EXTRA_SECRET_CANARY);
        assert!(runner.state_mut().take_workspace_events().is_empty());
    }

    // 6. Phone preview cannot manage the computer's TypeSafe key.
    publish_decide_data(&mut runner, Some(json!({ "keyed": false })));
    runner.state_mut().phone_preview = true;
    runner.invalidate();
    runner.settle();
    let preview_view = capture_view(&runner).expect("preview view");
    assert!(!preview_view.can_enter_key);
    assert!(!preview_view.can_forget);
    assert!(!preview_view.has_key_slot);
}
