use std::collections::BTreeMap;

use heiko_ui_client::PackageId;
use heiko_ui_client_luau::{Program, root::Root};

use super::{
    RuneShellState,
    harness::{client_control_id, desktop_runner, has_text, has_text_substr},
};
use crate::ShellRoute;

#[test]
fn direct_bridge_reads_window_state_and_dispatches_button_events() {
    let script = r#"
local ui = require("heiko").ui
return ui.root {
    id = "window",
    render = function(window)
        local state = window.state
        local summary = tostring(state.route.route)
            .. ":" .. tostring(state.viewport.width)
            .. ":" .. tostring(state.viewport.compact)
            .. ":" .. tostring(state.capabilities.direct_dispatch)
        return ui.stack({
            ui.text(summary, "state-summary"),
            ui.button("Open Models", { kind = "navigate", route = "models" }, "open-models"),
            ui.button("Go Back", { kind = "back" }, "go-back"),
        })
    end,
}
"#;

    let mut state = RuneShellState::new(1280.0);
    let initial_route = state.route.clone();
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
        has_text_substr(&runner, ":1280:false:true"),
        "expected window.state summary to be rendered"
    );

    let open_models_id =
        client_control_id(&runner, "open-models").expect("open-models control");
    runner.click(&open_models_id).unwrap();
    assert_eq!(runner.state().route, ShellRoute::Models);
    assert!(
        has_text(&runner, "models:1280:false:true"),
        "window.state.route should update to models"
    );

    let go_back_id =
        client_control_id(&runner, "go-back").expect("go-back control");
    runner.click(&go_back_id).unwrap();
    assert_eq!(runner.state().route, initial_route);
}
