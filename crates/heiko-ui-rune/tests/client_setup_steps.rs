mod common;

use common::{DESKTOP, apply_update, has_text, key, register_luau_root, route};
use heiko_ui_plugin::{
    Declaration,
    Handle,
    Manifest,
    PluginValue,
    Registry,
    UiPlugin,
    ViewCx,
    points::{self, SetupAt, SetupView},
    tree::Node,
};
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    shell::root::{Catalog, Choice},
};
use heiko_ui_state::{
    route::Route,
    setup::SetupStep,
    update::HostUpdate,
    workspace::{HostCommand, WorkspaceEvent},
};
use rune::Key;
use serde_json::{Value, json};

const FIRST: &str = "setup-first";
const SECOND: &str = "setup-second";
const STEP: &str = "sign-in";
const INPUT: &str =
    "plugin-input-setup-first-secret/setup-first/callback.draft";

struct Provider(&'static str);

struct Forge(&'static str);

impl UiPlugin for Forge {
    type State = ();
    type Data = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        self.0
    }

    fn declaration(&self) -> Declaration {
        Declaration::default()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(
            points::SETUP,
            |_, _view: &mut ViewCx<'_, Self>| {
                Some(SetupView {
                    step: STEP,
                    at: SetupAt::Forge,
                    title: "GitHub".into(),
                    heading: "Sign in with GitHub".into(),
                    detail: "Clone repositories, push changes, and open pull requests.".into(),
                    body: Node::button(
                        "Continue",
                        heiko_ui_client::plan::ButtonVariant::Primary,
                        "finish",
                        json!({}),
                    ),
                    disabled: None,
                })
            },
        )
    }

    fn on_action(
        &self,
        action: &str,
        _args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        if action == "finish" {
            view.handle.setup_done();
        }
    }
}

impl UiPlugin for Provider {
    type State = ();
    type Data = bool;
    type Settings = ();

    fn name(&self) -> &'static str {
        self.0
    }

    fn declaration(&self) -> Declaration {
        Declaration::default()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(
            points::SETUP,
            |_, view: &mut ViewCx<'_, Self>| {
                (!*view.data).then(|| SetupView {
                    step: STEP,
                    at: SetupAt::Extension,
                    title: view.plugin.0.into(),
                    heading: format!("Provider {}", view.plugin.0),
                    detail: String::new(),
                    body: Node::stack([
                        Node::secret(
                            heiko_ui_plugin::credentials::PluginKey {
                                package: view.plugin.0.to_owned(),
                                name: "callback".parse().unwrap(),
                            },
                            Some("Paste code".into()),
                        ),
                        Node::button(
                            "Connect",
                            heiko_ui_client::plan::ButtonVariant::Primary,
                            "connect",
                            json!({}),
                        ),
                    ]),
                    disabled: None,
                })
            },
        )
    }

    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        view.handle.act(json!({"action": action, "args": args}));
    }

    fn reply(&self, reply: Value, handle: &Handle) {
        if let Some(code) = reply["copy"].as_str() {
            handle.copy(code);
        }
        if reply["advance"] == true {
            handle.open_url("https://example.invalid/verify");
            handle.act(json!({"action": "approve"}));
            handle.setup_done();
        }
    }
}

fn setup(plugin: &'static str) -> Route {
    Route::Setup(SetupStep::Plugin(heiko_ui_state::setup::SetupPage {
        plugin,
        step: STEP,
        at: SetupAt::Extension,
    }))
}

fn click(runner: &mut RuneScreenRunner, label: &str) {
    let [element] = runner
        .elements()
        .into_iter()
        .filter(|el| {
            !el.exiting
                && (el.key.as_deref() == Some(label)
                    || el.label.as_deref() == Some(label))
        })
        .collect::<Vec<_>>()
        .try_into()
        .unwrap_or_else(|elements: Vec<_>| {
            panic!("Expected one {label}: {elements:?}")
        });
    runner.click(element.key.as_deref().unwrap()).unwrap();
}

fn quiet(runner: &mut RuneScreenRunner) {
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert!(runner.state_mut().take_clipboard().is_empty());
    assert!(runner.state_mut().take_desktop_actions().is_empty());
}

fn reply(
    runner: &mut RuneScreenRunner,
    provider: &str,
    scope: &str,
    payload: Value,
) {
    apply_update(
        runner,
        &HostUpdate::PluginReply {
            plugin: provider.into(),
            reply: payload,
            request: None,
            setup_scope: Some(scope.into()),
        },
        1,
    );
}

fn connect(runner: &mut RuneScreenRunner, expected: &str) -> String {
    click(runner, "Connect");
    let events = runner.state_mut().take_workspace_events();
    let [
        WorkspaceEvent::Command(HostCommand::PluginAct {
            plugin,
            action,
            setup_scope: Some(scope),
            request: None,
        }),
    ] = events.as_slice()
    else {
        panic!("expected scoped native setup action");
    };
    assert_eq!(plugin, expected);
    assert_eq!(action, &json!({"action":"connect","args":{}}));
    scope.clone()
}

#[test]
fn client_setup_steps_retires_replies_and_secret_drafts_and_rejects_unknown_ids()
 {
    heiko_ui_state::plugins::install(
        Registry::new().with(Provider(FIRST)).with(Provider(SECOND)),
    );
    let mut roots = Catalog::default();
    let identity = register_luau_root(
        &mut roots,
        "setup-test",
        r#"
local ui = require("heiko").ui
local unknown = { kind = "plugin", package = "setup-first", step = "unknown" }
return ui.root { id = "window", render = function(window, nav, body, children)
    local setup = window.state and window.state.setup
    if not setup then return body end
    local bar = { ui.button("Try unknown route", nav.go({route = "setup", step = unknown}), "unknown") }
    if setup.skip then table.insert(bar, ui.button(setup.skip, {kind = "setup_skip"}, "skip")) end
    local child = if setup.slot then children[setup.slot] else ui.text("Contribution removed")
    return ui.with_header(ui.stack(bar), child)
end }
"#,
    );
    let invalid = register_luau_root(
        &mut roots,
        "unknown-setup-test",
        r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav)
    return ui.button("Unknown", nav.setup({kind = "select", step = {
        kind = "plugin", package = "setup-first", step = "unknown"
    }}), "unknown")
end }
"#,
    );
    let legacy = register_luau_root(
        &mut roots,
        "legacy-setup-test",
        r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav, body)
    return ui.stack({ui.text("Outer chrome"), body})
end }
"#,
    );

    let mut state = RuneShellState::new_workspace(DESKTOP.0);
    state.navigate_workspace(setup(FIRST));
    let choice = Choice::Installed(identity);
    let mut runner =
        RuneScreenRunner::with_root(state, DESKTOP, &roots, &choice).unwrap();
    assert!(
        runner
            .choose_root(&roots, &Choice::Installed(invalid))
            .is_err()
    );
    assert_eq!(runner.root(), choice);
    runner.state_mut().take_workspace_events();
    click(&mut runner, "Try unknown route");
    assert_eq!(route(&runner), setup(FIRST));
    quiet(&mut runner);

    let old = connect(&mut runner, FIRST);
    reply(&mut runner, FIRST, &old, json!({"copy":"ACTIVE-CODE"}));
    assert_eq!(runner.state_mut().take_clipboard(), ["ACTIVE-CODE"]);
    click(&mut runner, INPUT);
    assert!(
        runner
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some(INPUT) && el.focused)
    );
    runner.send_key(key(Key::Text("old-secret".into())));
    runner.state_mut().navigate_workspace(setup(SECOND));
    runner.settle();
    assert_eq!(route(&runner), setup(SECOND));
    quiet(&mut runner);
    let late = json!({"copy":"STALE-CODE","advance":true});
    reply(&mut runner, FIRST, &old, late.clone());
    quiet(&mut runner);
    assert_eq!(route(&runner), setup(SECOND));

    runner.state_mut().navigate_workspace(setup(FIRST));
    runner.settle();
    assert_eq!(route(&runner), setup(FIRST));
    let current = connect(&mut runner, FIRST);
    assert_ne!(old, current);
    reply(&mut runner, FIRST, &old, late.clone());
    quiet(&mut runner);
    click(&mut runner, INPUT);
    runner.send_key(key(Key::Enter));
    quiet(&mut runner);
    assert_eq!(route(&runner), setup(FIRST));

    runner.state_mut().update_workspace(|ws| {
        ws.synced
            .catalog
            .plugin_data
            .insert(FIRST.into(), PluginValue::typed(true));
        ((), Vec::new())
    });
    reply(&mut runner, FIRST, &current, late);
    quiet(&mut runner);
    assert_eq!(route(&runner), setup(FIRST));
    assert!(has_text(&runner, "Contribution removed"));
    click(&mut runner, "Continue");
    assert_ne!(route(&runner), setup(FIRST));

    runner.state_mut().navigate_workspace(setup(SECOND));
    assert!(
        runner
            .choose_root(&roots, &Choice::Installed(legacy))
            .is_err(),
        "setup route must reject a Luau root that falls back to legacy body"
    );
    assert_eq!(runner.root(), choice);
    assert!(
        runner
            .elements()
            .iter()
            .all(|el| el.exiting || el.text.as_deref() != Some("Outer chrome"))
    );

    runner.choose_root(&roots, &Choice::Bundled).unwrap();
    let elements = runner.elements();
    assert!(
        elements.iter().any(
            |el| !el.exiting && el.key.as_deref() == Some("recovery-shell")
        )
    );
    assert!(
        elements
            .iter()
            .all(|el| el.exiting || el.text.as_deref() != Some("Outer chrome"))
    );
}

#[test]
fn the_first_run_needs_a_model_then_offers_the_extensions_steps() {
    const FORGE: &str = "setup-forge";
    heiko_ui_state::plugins::install(
        Registry::new().with(Provider(FIRST)).with(Forge(FORGE)),
    );
    let mut roots = Catalog::default();
    let identity = register_luau_root(
        &mut roots,
        "setup-first-run-test",
        r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav, body, children)
    local setup = window.state and window.state.setup
    if not setup then return body end
    if setup.current.kind == "connect" then
        return ui.button("Go on", { kind = "connect_done" }, "go-on")
    end
    local bar = {}
    if setup.skip then table.insert(bar, ui.button(setup.skip, { kind = "setup_skip" }, "skip")) end
    local child = if setup.slot then children[setup.slot] else ui.text("Missing")
    return ui.with_header(ui.stack(bar), child)
end }
"#,
    );
    let mut state = RuneShellState::new_workspace(DESKTOP.0);
    state.update_workspace(|ws| ((), ws.start_setup(SetupStep::Connect)));
    let mut runner = RuneScreenRunner::with_root(
        state,
        DESKTOP,
        &roots,
        &Choice::Installed(identity),
    )
    .unwrap();
    runner.settle();
    runner.state_mut().take_workspace_events();

    click(&mut runner, "Go on");
    assert_eq!(
        route(&runner),
        Route::Setup(SetupStep::Connect),
        "nothing is connected yet"
    );
    runner.state_mut().update_workspace(|ws| {
        ws.synced.catalog.models.access.signed_in = true;
        ((), Vec::new())
    });
    runner.settle();
    click(&mut runner, "Go on");
    assert_eq!(route(&runner), setup(FIRST), "never the forge's step");
    click(&mut runner, "Skip for now");
    assert_eq!(route(&runner), Route::company());
    quiet(&mut runner);
}
