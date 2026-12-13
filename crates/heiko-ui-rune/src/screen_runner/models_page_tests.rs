use std::collections::BTreeMap;

use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
};
use heiko_ui_state::{
    catalog::Catalog as HostCatalog,
    models::{Effort, ModelChoice, ModelOption, ProviderAccess},
    route::Route,
    update::HostUpdate,
    workspace::WorkspaceEvent,
};

use super::*;
use crate::shell::root::{Catalog, Choice};

fn publish(
    runner: &mut RuneScreenRunner,
    ids: &[(&str, &str)],
    beta_signed_in: bool,
) {
    let mut catalog = HostCatalog {
        agent: "coder".into(),
        ..HostCatalog::default()
    };
    catalog.models.access.providers = ["Alpha", "Beta", "Gamma"]
        .into_iter()
        .map(|provider| ProviderAccess {
            id: provider.into(),
            label: provider.into(),
            signed_in: provider != "Beta" || beta_signed_in,
        })
        .collect();
    catalog.models.options = ids
        .iter()
        .map(|&(id, provider)| ModelOption {
            id: id.into(),
            name: Some("Shared label".into()),
            provider: provider.into(),
            context: 200_000,
            reasoning: false,
            efforts: Vec::new(),
            speeds: Vec::new(),
            provider_label: provider.into(),
            tier: None,
        })
        .collect();
    catalog
        .models
        .settings
        .set_default("coder", ModelChoice::new("first", Effort::Medium));
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 1);
    runner.invalidate();
    runner.settle();
}

fn button(runner: &RuneScreenRunner, label: &str) -> ElementInfo {
    runner
        .elements()
        .into_iter()
        .find(|el| {
            !el.exiting
                && el.role == "button"
                && el.label.as_deref() == Some(label)
        })
        .unwrap_or_else(|| panic!("missing button {label}"))
}

#[test]
fn client_models_page_installed_root_keeps_exact_pointer_identity() {
    let identity = ClientContribution {
        package: PackageId::new("models-page-test"),
        contribution: ContributionId::new("window"),
        api: ApiVersion::V1,
    };
    let mut roots = Catalog::default();
    roots.register_luau(identity.clone(), 1, BTreeMap::from([("client".into(), r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav, body)
    local models = window.models_page
    if not models then return body end
    local rows = {}
    for _, row in models.rows do
        table.insert(rows, ui.button(row.label .. " · " .. row.model, nav.models_page({kind = "select", row = row.id}), row.id))
    end
    return ui.stack(rows)
end }
"#.into())]), "client".into()).unwrap();
    let root = Choice::Installed(identity);
    for width in [390., 1440.] {
        let mut state = RuneShellState::new_workspace(width);
        state.navigate_workspace(Route::Models);
        let mut runner =
            RuneScreenRunner::with_root(state, (width, 900.0), &roots, &root)
                .unwrap();
        assert_eq!(runner.root(), root);
        const FIRST: (&str, &str) = ("first", "Alpha");
        const SECOND: (&str, &str) = ("second", "Beta");
        const REPLACEMENT: (&str, &str) = ("second", "Gamma");

        for (current, signed_in) in [
            (vec![FIRST], true),
            (vec![FIRST, SECOND], false),
            (vec![FIRST, REPLACEMENT], true),
        ] {
            publish(&mut runner, &[FIRST, SECOND], true);
            runner.state_mut().take_workspace_events();
            let [x, y, w, h] = button(&runner, "Shared label · second").rect;
            let (x, y) = (x + w / 2.0, y + h / 2.0);
            runner.runtime.pointer_move(x, y);
            runner.runtime.pointer_down(x, y);
            publish(&mut runner, &current, signed_in);
            runner.runtime.pointer_up(x, y);
            runner.settle();
            assert!(runner.state_mut().take_workspace_events().is_empty());
        }

        publish(&mut runner, &[SECOND, FIRST], true);
        runner.state_mut().take_workspace_events();
        let key = button(&runner, "Shared label · second").key.unwrap();
        runner.click(&key).unwrap();
        assert!(matches!(
            runner.state_mut().take_workspace_events().as_slice(),
            [WorkspaceEvent::SetDefaultModel {
                agent,
                choice,
                catalog_provider: Some(provider),
                class_a: None,
            }] if agent == "coder" && choice.model == "second" && provider == "Beta"
        ));
        assert_eq!(runner.state().active_model_choice().model, "first");
    }
}
