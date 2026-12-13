use std::collections::BTreeMap;

use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
};
use heiko_ui_state::{
    catalog::{Catalog as HostCatalog, Project},
    route::Route,
    setup::SetupUpdate,
    update::HostUpdate,
    workspace::WorkspaceEvent,
};

use super::*;
use crate::shell::root::{Catalog, Choice};

#[test]
fn client_repository_add_installed_folder_action_owns_one_native_result() {
    let identity = ClientContribution {
        package: PackageId::new("repository-add-test"),
        contribution: ContributionId::new("window"),
        api: ApiVersion::V1,
    };
    let mut roots = Catalog::default();
    roots.register_luau(identity.clone(), 1, BTreeMap::from([("client".into(), r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav, body)
    local entry = window.repository_add
    if not entry then return body end
    local items = {ui.text(entry.project or "No destination")}
    for key, value in entry do
        if type(value) == "string" and string.find(value, "canary checkout", 1, true) then
            error("folder path leaked in " .. key)
        end
    end
    if entry.status then table.insert(items, ui.text(entry.status)) end
    if entry.can_choose_folder then
        table.insert(items, ui.button("Choose native folder", nav.repository_add({kind = "choose_folder"}), "chooser"))
    end
    return ui.stack(items)
end }
"#.into())]), "client".into()).unwrap();
    let choice = Choice::Installed(identity);
    let mut state = RuneShellState::new_workspace(1440.);
    state.apply_host_update(
        &HostUpdate::Catalog(Box::new(HostCatalog {
            projects: vec![
                Project::new("alpha", "Alpha", []),
                Project::new("beta", "Beta", []),
                Project::new("gamma", "Gamma", []),
            ],
            ..HostCatalog::default()
        })),
        1,
    );
    state.update_workspace(|workspace| {
        let mut events = workspace.select_project(&"gamma".into());
        events.extend(workspace.navigate(Route::Repositories));
        ((), events)
    });
    let mut runner =
        RuneScreenRunner::with_root(state, (1440., 900.), &roots, &choice)
            .unwrap();
    assert_eq!(runner.root(), choice);
    runner.state_mut().take_workspace_events();
    let click = |runner: &mut RuneScreenRunner| {
        let key = runner
            .elements()
            .into_iter()
            .find(|entry| {
                !entry.exiting
                    && entry.role == "button"
                    && entry.label.as_deref() == Some("Choose native folder")
            })
            .unwrap()
            .key
            .unwrap();
        runner.click(&key).unwrap();
    };
    let path = std::path::PathBuf::from("/tmp/canary checkout");
    click(&mut runner);
    runner.state_mut().update_workspace(|workspace| {
        let mut events = workspace.select_project(&"beta".into());
        events.extend(workspace.navigate(Route::Repositories));
        ((), events)
    });
    runner.state_mut().take_workspace_events();
    runner.resolve_file_dialog(Some(path.clone())).unwrap();
    let events = runner.state_mut().take_workspace_events();
    let [
        WorkspaceEvent::AddLocalRepo {
            request,
            folder,
            project,
        },
    ] = events.as_slice()
    else {
        panic!("expected one native folder request, got {events:?}");
    };
    assert_eq!(folder, &path);
    assert_eq!(project.as_str(), "gamma");

    let failed = HostUpdate::Setup(SetupUpdate::LocalRepoAdded {
        request: request.clone(),
        result: Err(format!("could not import {}", path.display())),
    });
    runner.state_mut().apply_host_update(&failed, 1);
    runner.invalidate();
    runner.settle();
    assert_eq!(runner.root(), choice);
    assert!(
        runner
            .elements()
            .iter()
            .any(|entry| entry.text.as_deref() == Some("import_failed"))
    );
    click(&mut runner);
    runner.state_mut().local_repo_folders_available = false;
    assert!(runner.resolve_file_dialog(Some(path.clone())).is_ok());
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert!(
        runner
            .elements()
            .iter()
            .any(|entry| entry.text.as_deref() == Some("access_revoked"))
    );

    runner.state_mut().local_repo_folders_available = true;
    runner.invalidate();
    runner.settle();
    click(&mut runner);
    runner
        .state_mut()
        .choose_root(&roots, &Choice::Bundled)
        .unwrap();
    runner.resolve_file_dialog(Some(path)).unwrap();
    assert!(runner.state_mut().take_workspace_events().is_empty());
}
