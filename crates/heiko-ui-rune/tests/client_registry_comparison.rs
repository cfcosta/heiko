use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
};
use heiko_ui_plugin::{
    Declaration,
    Manifest,
    ProjectId,
    Registry,
    UiPlugin,
    points,
};
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    shell::root::{Catalog as Roots, Choice},
};
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    workspace::WorkspaceEvent,
};
use serde_json::json;

use crate::common::{
    DESKTOP,
    default_root_modules,
    has_key,
    has_text,
    make_catalog,
    register_luau_root,
};

fn check_providers(
    registry: &Registry,
    expected: &[&str],
) -> Result<(), String> {
    let mut installed: Vec<_> =
        registry.plugins().map(|plugin| plugin.name()).collect();
    installed.sort_unstable();
    let mut expected = expected.to_vec();
    expected.sort_unstable();
    if installed == expected {
        Ok(())
    } else {
        Err(format!(
            "Rune fixture registry mismatch. Expected providers {expected:?}, installed providers {installed:?}. Run independent fixtures through nextest."
        ))
    }
}

#[track_caller]
pub(crate) fn install(expected: &[&str], build: impl FnOnce() -> Registry) {
    heiko_ui_state::plugins::install_if_unset(build);
    check_providers(heiko_ui_state::plugins::registry(), expected)
        .unwrap_or_else(|error| panic!("{error}"));
}

struct InboxProvider(&'static str);

const PROVIDER: &str = "comparison-inbox";
const DECOY: &str = "different-inbox";
const ROW: &str = "One pending decision";

impl UiPlugin for InboxProvider {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        self.0
    }

    fn declaration(&self) -> Declaration {
        Declaration::default().fills(&[points::INBOX.name])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(points::INBOX, |_, _| Some(inbox_item()))
    }

    fn on_action(
        &self,
        action: &str,
        args: &serde_json::Value,
        view: &mut heiko_ui_plugin::ViewCx<'_, Self>,
    ) {
        view.handle.act(json!({"action": action, "args": args, "project": view.params.get("project")}));
    }
}

fn inbox_item() -> points::InboxItem {
    serde_json::from_value(json!({
        "id": "comparison",
        "title": ROW,
        "actions": [{
            "label": "Approve decision",
            "action": "approve",
            "args": {"id": "comparison"},
            "primary": true
        }]
    }))
    .unwrap()
}

#[test]
fn client_registry_comparison_rejects_missing_and_identical_label_providers() {
    let missing = check_providers(&Registry::new(), &[PROVIDER]).unwrap_err();
    assert!(missing.contains("installed providers []"), "{missing}");
    let decoy = Registry::new().with(InboxProvider(DECOY));
    let wrong = check_providers(&decoy, &[PROVIDER]).unwrap_err();
    assert!(wrong.contains(PROVIDER) && wrong.contains(DECOY), "{wrong}");
    assert_eq!(inbox_item().title, ROW);
}

#[test]
fn client_registry_comparison_checks_provider_and_intent_in_both_root_orders() {
    install(&[PROVIDER], || {
        Registry::new().with(InboxProvider(PROVIDER))
    });
    let mut roots = Roots::default();
    let default_id = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("heiko-default-root"),
        contribution: ContributionId::new("window"),
    };
    roots
        .register_luau(
            default_id.clone(),
            1,
            default_root_modules().clone(),
            "client".into(),
        )
        .unwrap();
    let default_root = Choice::Installed(default_id);
    let identity = register_luau_root(
        &mut roots,
        "comparison-root",
        r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(view, nav, body, children)
    local plugins = children["native/inbox-plugin-rows"] or ui.text("")
    return ui.stack({ui.text("Comparison Luau root"), plugins})
end }
"#,
    );
    let luau = Choice::Installed(identity);
    let project = ProjectId::from("heiko");
    let catalog = make_catalog(&[("heiko", "Heiko")]);
    for order in [
        [default_root.clone(), luau.clone()],
        [luau.clone(), default_root.clone()],
    ] {
        let mut results = Vec::new();
        for choice in order {
            check_providers(heiko_ui_state::plugins::registry(), &[PROVIDER])
                .unwrap();
            let mut state = RuneShellState::new_workspace(DESKTOP.0);
            state.apply_host_update(&HostUpdate::catalog(catalog.clone()), 1);
            state.select_workspace_project(&project);
            state.navigate_workspace(Route::inbox());
            state.take_workspace_events();
            let mut runner =
                RuneScreenRunner::with_root(state, DESKTOP, &roots, &choice)
                    .unwrap();
            assert_eq!(runner.root(), choice);
            assert_eq!(runner.state().attention_count(), 1);
            assert_eq!(
                has_text(&runner, "Comparison Luau root"),
                choice == luau
            );
            runner.click("inbox-plugin-act-comparison-0").unwrap();
            let actual = runner.state_mut().take_workspace_events();
            let [WorkspaceEvent::PluginAct { plugin, action, .. }] =
                actual.as_slice()
            else {
                panic!("expected one approval action, got {actual:?}");
            };
            assert_eq!(plugin, PROVIDER);
            assert_eq!(
                action,
                &json!({"action":"approve", "args":{"id":"comparison"}, "project":"heiko"})
            );
            results.push(actual);
        }
        assert_eq!(results[0], results[1]);
    }

    // Choice::Bundled renders the recovery shell without plugin inbox rows.
    let mut state = RuneShellState::new_workspace(DESKTOP.0);
    state.apply_host_update(&HostUpdate::catalog(catalog), 1);
    state.select_workspace_project(&project);
    state.navigate_workspace(Route::inbox());
    state.take_workspace_events();
    let runner =
        RuneScreenRunner::with_root(state, DESKTOP, &roots, &Choice::Bundled)
            .unwrap();
    assert_eq!(runner.root(), Choice::Bundled);
    assert!(has_key(&runner, "recovery-shell"));
    assert!(!has_key(&runner, "inbox-plugin-act-comparison-0"));
}
