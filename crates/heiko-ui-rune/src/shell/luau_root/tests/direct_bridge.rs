use std::collections::BTreeMap;

use heiko_ui_client::PackageId;
use heiko_ui_client_luau::{Program, root::Root};

use super::{
    RuneShellState,
    harness::{client_control_id, desktop_runner, has_text, has_text_substr},
};
use crate::Route;

#[test]
fn direct_bridge_reads_window_state_and_dispatches_button_events() {
    let script = r#"
local ui = require("heiko").ui
return ui.root {
    id = "window",
    render = function(window)
        local state = window.state
        local summary = tostring(state.route.route)
            .. ":" .. tostring(window.viewport.width)
            .. ":" .. tostring(window.viewport.compact)
        return ui.stack({
            ui.text(summary, "state-summary"),
            ui.button("Open Models", { kind = "navigate_route", route = { route = "models" } }, "open-models"),
            ui.button("Go Back", { kind = "back" }, "go-back"),
        })
    end,
}
"#;

    let mut state = RuneShellState::new(1280.0);
    let initial_route = state.route();
    let root = Root::load(
        Program::v1(
            PackageId::new("direct-bridge-test"),
            BTreeMap::from([("main".into(), script.into())]),
        ),
        "main".into(),
    )
    .unwrap();
    state.install_local_root(root).unwrap();

    let mut runner = desktop_runner(state);

    assert!(
        has_text_substr(&runner, ":1280:false"),
        "expected window.state summary to be rendered"
    );

    let open_models_id =
        client_control_id(&runner, "open-models").expect("open-models control");
    runner.click(&open_models_id).unwrap();
    assert_eq!(runner.state().route(), Route::Models);
    assert!(
        has_text(&runner, "models:1280:false"),
        "window.state.route should update to models"
    );

    let go_back_id =
        client_control_id(&runner, "go-back").expect("go-back control");
    runner.click(&go_back_id).unwrap();
    assert_eq!(runner.state().route(), initial_route);
}

#[test]
fn default_client_preserves_account_order_and_plugin_availability() {
    use serde_json::json;
    let root = Root::load(
        Program::v1(
            PackageId::new("default"),
            super::harness::default_root_modules(),
        ),
        "client".into(),
    )
    .unwrap();
    let render = |state| {
        let frame = root
            .render(&json!({"state": state, "viewport": {"width": 390}}))
            .unwrap();
        serde_json::to_string(frame.plan.root()).unwrap()
    };
    let account = json!({
        "placement": "models", "phase": "idle", "summary": "Signed out",
        "accounts": [], "can_sign_in": true
    });
    let mut state = json!({
        "model_accounts": {"has_accounts": false, "selectors":[]},
        "google_account": account, "openrouter_account": account, "chatgpt_account": account
    });
    let plan = render(state.clone());
    let chat = plan.find("Continue with ChatGPT").unwrap();
    let router = plan.find("Sign in with OpenRouter").unwrap();
    let google = plan.find("Sign in with Google").unwrap();
    assert!(chat < router && router < google);

    state["enabled_plugins"] = json!(["heiko-google", "heiko-chatgpt"]);
    state["chatgpt_account"]["placement"] = json!("setup");
    let plan = render(state);
    assert!(plan.contains("Sign in with Google"));
    assert!(!plan.contains("OpenRouter") && !plan.contains("ChatGPT"));

    let plan = render(json!({"enabled_plugins": [], "agent_settings": {}}));
    assert!(plan.contains("This page is unavailable."));
}
