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
                    tab: None,
                    heading: "Sign in with GitHub".into(),
                    detail: "Clone repositories, push changes, and open pull requests.".into(),
                    body: Node::button(
                        "Continue",
                        heiko_ui_client::plan::ButtonVariant::Primary,
                        "finish",
                        json!({}),
                    ),
                    required: false,
                    link: None,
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
                    at: SetupAt::Model,
                    title: view.plugin.0.into(),
                    tab: None,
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
                    required: false,
                    link: None,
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
        at: SetupAt::Model,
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
    for _, row in setup.providers do
        table.insert(bar, ui.button(row.label, {kind = "setup_select", package = row.step.package, step = row.step.step}, row.label))
    end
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
    click(&mut runner, SECOND);
    assert_eq!(route(&runner), setup(SECOND));
    quiet(&mut runner);
    let late = json!({"copy":"STALE-CODE","advance":true});
    reply(&mut runner, FIRST, &old, late.clone());
    quiet(&mut runner);
    assert_eq!(route(&runner), setup(SECOND));

    click(&mut runner, FIRST);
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
fn forge_onboarding_step_follows_model_when_disconnected_and_can_be_skipped() {
    const FORGE: &str = "setup-forge";
    heiko_ui_state::plugins::install(
        Registry::new().with(Provider(FIRST)).with(Forge(FORGE)),
    );
    let mut roots = Catalog::default();
    let identity = register_luau_root(
        &mut roots,
        "setup-forge-test",
        r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav, body, children)
    local setup = window.state and window.state.setup
    if not setup then return body end
    if setup.current.kind == "welcome" then
        return ui.button("Get started", { kind = "setup_start" }, "start")
    end
    local bar = {}
    if setup.cancel then table.insert(bar, ui.button(setup.cancel, { kind = "setup_cancel" }, "cancel")) end
    if setup.skip then table.insert(bar, ui.button(setup.skip, { kind = "setup_skip" }, "skip")) end
    local child = if setup.slot then children[setup.slot] else ui.text("Missing")
    return ui.with_header(ui.stack(bar), child)
end }
"#,
    );
    let choice = Choice::Installed(identity);
    let forge_route =
        Route::Setup(SetupStep::Plugin(heiko_ui_state::setup::SetupPage {
            plugin: FORGE,
            step: STEP,
            at: SetupAt::Forge,
        }));

    let mut state = RuneShellState::new_workspace(DESKTOP.0);
    state.update_workspace(|ws| {
        ws.synced.catalog.pull_requests = false;
        ((), ws.start_setup(SetupStep::Welcome))
    });
    let mut runner =
        RuneScreenRunner::with_root(state, DESKTOP, &roots, &choice).unwrap();
    runner.state_mut().take_workspace_events();
    runner.settle();

    click(&mut runner, "Get started");
    assert_eq!(route(&runner), setup(FIRST));
    // Skipping the only model step advances to the GitHub/forge step.
    click(&mut runner, "Skip for now");
    assert_eq!(route(&runner), forge_route);
    assert!(
        runner
            .elements()
            .iter()
            .all(|el| el.exiting || el.label.as_deref() != Some("Cancel")),
        "first-launch GitHub onboarding must not show import Cancel button"
    );
    assert!(has_text(&runner, "Sign in with GitHub"));
    // Skipping GitHub advances straight to Inbox without requesting repos.
    click(&mut runner, "Skip for now");
    assert_eq!(route(&runner), Route::board());
    quiet(&mut runner);

    // Connecting GitHub during onboarding advances to Inbox without RefreshRepos.
    runner.state_mut().update_workspace(|ws| {
        ws.synced.catalog.pull_requests = false;
        ((), ws.start_setup(SetupStep::Welcome))
    });
    runner.settle();
    click(&mut runner, "Get started");
    click(&mut runner, "Skip for now");
    assert_eq!(route(&runner), forge_route);
    click(&mut runner, "Continue");
    assert_eq!(route(&runner), Route::board());
    quiet(&mut runner);

    // Already signed in to GitHub: onboarding skips the forge step automatically.
    runner.state_mut().update_workspace(|ws| {
        ws.synced.catalog.pull_requests = true;
        ((), ws.start_setup(SetupStep::Welcome))
    });
    runner.settle();
    click(&mut runner, "Get started");
    click(&mut runner, "Skip for now");
    assert_eq!(route(&runner), Route::board());
    quiet(&mut runner);
}
