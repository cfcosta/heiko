use std::collections::BTreeMap;

use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
};
use heiko_ui_plugin::{ProjectId, RepoId};
use heiko_ui_state::{
    catalog::{Catalog as HostCatalog, Project, Repo},
    route::Route,
    update::HostUpdate,
    workspace::WorkspaceEvent,
};

use super::*;
use crate::shell::root::{Catalog, Choice};

fn publish(runner: &mut RuneScreenRunner, third: &str, moved: bool) {
    let repository = RepoId("stable-repository".into());
    let mut source = Repo::new("source-repo", "").in_project(if moved {
        third
    } else {
        "alpha"
    });
    source.id = repository.clone();
    let other = Repo::new("other-repo", "").in_project("alpha");
    let catalog = HostCatalog {
        repos: vec![other.clone(), source],
        projects: vec![
            Project::new("alpha", "Alpha", [other.id]),
            Project::new("beta", "Beta", []),
            Project::new(third, "Gamma", []),
        ],
        ..HostCatalog::default()
    };
    apply(runner, HostUpdate::Catalog(Box::new(catalog)));
}

fn apply(runner: &mut RuneScreenRunner, update: HostUpdate) {
    runner.state_mut().apply_host_update(&update, 1);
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
        .unwrap_or_else(|| panic!("missing {label}"))
}

fn click(runner: &mut RuneScreenRunner, label: &str) {
    runner.click(&button(runner, label).key.unwrap()).unwrap();
}

#[test]
fn client_repository_rows_held_destination_cannot_retarget() {
    let identity = ClientContribution {
        package: PackageId::new("repository-rows-test"),
        contribution: ContributionId::new("window"),
        api: ApiVersion::V1,
    };
    let mut roots = Catalog::default();
    roots.register_luau(identity.clone(), 1, BTreeMap::from([("client".into(), r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav, body)
    local page = window.repository_rows
    if not page then return body end
    local rows = {}
    if page.destinations then
        for _, project in page.destinations.projects do
            table.insert(rows, ui.button("Move to " .. project.name, nav.repository_rows({kind = "move", repository = page.selected.id, project = project.id}), project.id))
        end
    else
        for _, repo in page.rows do
            table.insert(rows, ui.button(repo.name, nav.repository_rows({kind = "toggle", repository = repo.id}), repo.id))
        end
        local selected = page.selected
        if selected then
            if selected.pending then table.insert(rows, ui.text(selected.pending))
            else
                table.insert(rows, ui.button("Update", nav.repository_rows({kind = "update", repository = selected.id}), "update"))
                table.insert(rows, ui.button("Move", nav.repository_rows({kind = "open_picker", repository = selected.id}), "picker"))
            end
        end
    end
    return ui.stack(rows)
end }
"#.into())]), "client".into()).unwrap();

    let root = Choice::Installed(identity);
    for width in [390., 1440.] {
        let mut state = RuneShellState::new_workspace(width);
        state.navigate_workspace(Route::Repositories);
        let mut runner =
            RuneScreenRunner::with_root(state, (width, 900.), &roots, &root)
                .unwrap();
        publish(&mut runner, "gamma", false);
        runner.state_mut().update_workspace(|workspace| {
            let mut events =
                workspace.select_project(&ProjectId::from("alpha"));
            events.extend(workspace.navigate(Route::Repositories));
            ((), events)
        });
        runner.invalidate();
        runner.settle();
        runner.state_mut().take_workspace_events();
        assert_eq!(runner.root(), root);

        click(&mut runner, "source-repo");
        click(&mut runner, "Move");
        let [x, y, w, h] = button(&runner, "Move to Gamma").rect;
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        runner.runtime.pointer_move(x, y);
        runner.runtime.pointer_down(x, y);
        publish(&mut runner, "replacement", false);
        runner.runtime.pointer_up(x, y);
        runner.settle();
        assert!(runner.state_mut().take_workspace_events().is_empty());

        publish(&mut runner, "gamma", false);
        click(&mut runner, "Move to Gamma");
        let events = runner.state_mut().take_workspace_events();
        let [
            WorkspaceEvent::MoveRepo {
                repo,
                project,
                scope: Some(moving),
            },
        ] = events.as_slice()
        else {
            panic!("expected one exact move, got {events:?}");
        };
        assert_eq!(repo, "source-repo");
        assert_eq!(project.as_str(), "gamma");
        assert_eq!(moving.repository.0, "stable-repository");
        assert_eq!(moving.owner.as_str(), "alpha");
        publish(&mut runner, "gamma", true);
        assert_eq!(
            runner.state().with_workspace(|ws| ws.active_project_id()),
            Some("alpha".into())
        );

        click(&mut runner, "Update");
        let events = runner.state_mut().take_workspace_events();
        let [
            WorkspaceEvent::UpdateRepo {
                repo,
                scope: Some(updating),
            },
        ] = events.as_slice()
        else {
            panic!("expected one exact update, got {events:?}");
        };
        assert_eq!(repo, "source-repo");
        assert_eq!(updating.repository, moving.repository);
        assert_eq!(updating.owner.as_str(), "gamma");
        assert_ne!(updating.request, moving.request);
        apply(
            &mut runner,
            HostUpdate::RepositoryFinished {
                scope: moving.clone(),
                error: Some("stale".into()),
            },
        );
        assert!(
            runner
                .elements()
                .iter()
                .any(|el| el.text.as_deref() == Some("Updating…"))
        );
        assert!(runner.state_mut().take_workspace_events().is_empty());
    }
}
