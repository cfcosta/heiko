use std::collections::BTreeMap;

use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
};
use heiko_ui_plugin::{
    Declaration,
    Handle,
    Manifest,
    PluginValue,
    Registry,
    UiPlugin,
    ViewCx,
    points::{self, SetupAt, SetupView},
    tree::{ButtonSize, Kind, Node},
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
    workspace::WorkspaceEvent,
};
use rune::{Key, KeyEvent, Mods};
use serde_json::{Value, json};

const FIRST: &str = "setup-first";
const SECOND: &str = "setup-second";
const STEP: &str = "sign-in";
const INPUT: &str = "plugin-input-setup-first-callback.draft";

struct Provider(&'static str);

impl UiPlugin for Provider {
    type State = ();
    type Data = bool;
    type ProjectData = ();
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
                        Node::Input {
                            id: "callback".into(),
                            placeholder: Some("Paste code".into()),
                            multiline: false,
                            submit: Some("complete".into()),
                            keep: false,
                            secret: true,
                            local: false,
                            focus: None,
                        },
                        Node::button(
                            "Connect",
                            Kind::Primary,
                            ButtonSize::Medium,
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
    Route::Setup(SetupStep::Plugin { plugin, step: STEP })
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

fn route(runner: &RuneScreenRunner) -> Route {
    runner.state().with_workspace(|ws| ws.route().clone())
}

fn reply(
    runner: &mut RuneScreenRunner,
    provider: &str,
    scope: &str,
    payload: Value,
) {
    runner.state_mut().apply_host_update(
        &HostUpdate::PluginReply {
            plugin: provider.into(),
            reply: payload,
            asker: None,
            setup_scope: Some(scope.into()),
        },
        1,
    );
    runner.invalidate();
    runner.settle();
}

fn connect(runner: &mut RuneScreenRunner, expected: &str) -> String {
    click(runner, "Connect");
    let events = runner.state_mut().take_workspace_events();
    let [
        WorkspaceEvent::PluginAct {
            plugin,
            action,
            setup_scope: Some(scope),
            asker: None,
            request: None,
        },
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
    let identity = ClientContribution {
        package: PackageId::new("setup-test"),
        contribution: ContributionId::new("window"),
        api: ApiVersion::V1,
    };
    let mut roots = Catalog::default();
    roots.register_luau(identity.clone(), 1, BTreeMap::from([("client".into(), r#"
local ui = require("heiko").ui
local unknown = { kind = "plugin", package = "setup-first", step = "unknown" }
return ui.root { id = "window", render = function(window, nav, body, children)
    local setup = window.setup
    if not setup then return body end
    local bar = { ui.button("Try unknown route", nav.go({route = "setup", step = unknown}), "unknown") }
    for _, row in setup.providers do
        table.insert(bar, ui.button(row.label, nav.setup({kind = "select", step = row.step}), row.label))
    end
    if setup.skip then table.insert(bar, ui.button(setup.skip, nav.setup({kind = "skip"}), "skip")) end
    local child = if setup.slot then children[setup.slot] else ui.text("Contribution removed")
    return ui.with_header(ui.stack(bar), child)
end }
"#.into())]), "client".into()).unwrap();

    let invalid = ClientContribution {
        package: PackageId::new("unknown-setup-test"),
        ..identity.clone()
    };
    roots
        .register_luau(
            invalid.clone(),
            1,
            BTreeMap::from([(
                "client".into(),
                r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav)
    return ui.button("Unknown", nav.setup({kind = "select", step = {
        kind = "plugin", package = "setup-first", step = "unknown"
    }}), "unknown")
end }
"#
                .into(),
            )]),
            "client".into(),
        )
        .unwrap();

    let legacy = ClientContribution {
        package: PackageId::new("legacy-setup-test"),
        ..identity.clone()
    };
    roots
        .register_luau(
            legacy.clone(),
            1,
            BTreeMap::from([(
                "client".into(),
                r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav, body)
    return ui.stack({ui.text("Outer chrome"), body})
end }
"#
                .into(),
            )]),
            "client".into(),
        )
        .unwrap();

    let viewport = (1440., 900.);
    let mut state = RuneShellState::new_workspace(viewport.0);
    state.navigate_workspace(setup(FIRST));
    let choice = Choice::Installed(identity);
    let mut runner =
        RuneScreenRunner::with_root(state, viewport, &roots, &choice).unwrap();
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
    runner.send_key(KeyEvent {
        key: Key::Text("old-secret".into()),
        mods: Mods::default(),
    });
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
    runner.send_key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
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
    assert!(
        runner
            .elements()
            .iter()
            .any(|el| el.text.as_deref() == Some("Contribution removed"))
    );
    click(&mut runner, "Continue");
    assert_ne!(route(&runner), setup(FIRST));

    runner.state_mut().navigate_workspace(setup(SECOND));
    runner
        .choose_root(&roots, &Choice::Installed(legacy))
        .unwrap();
    let elements = runner.elements();
    assert!(
        elements
            .iter()
            .any(|el| !el.exiting && el.key.as_deref() == Some("setup-root"))
    );
    assert!(
        elements
            .iter()
            .all(|el| el.exiting || el.text.as_deref() != Some("Outer chrome"))
    );
}
