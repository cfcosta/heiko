use heiko_ui_data::diff::ChangeKind;
use heiko_ui_plugin::ProjectId;
use heiko_ui_state::project_workspace::{
    ProjectWorkspaceCombinedFile,
    ProjectWorkspaceSnapshot,
    ProjectWorkspaceViewModel,
};

use super::*;

const ROOT: &str = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav, body)
    local view = window.workspace_repositories
    if not view then return body end
    local buttons = { ui.button("All repositories", nav.workspace_repository(), "all") }
    for _, repo in ipairs(view.repositories) do
        local control = ui.button("Filter " .. repo, nav.workspace_repository(repo), "repo:" .. repo)
        table.insert(buttons, ui.style(control, { selected = repo == view.selected }))
    end
    return ui.stack(buttons)
end }
"#;

fn refresh(state: &mut RuneShellState, revision: u64, repositories: &[&str]) {
    state.apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(ProjectWorkspaceSnapshot {
            project: "work".into(),
            revision,
            repo_names: repositories
                .iter()
                .map(|repo| (*repo).to_owned())
                .collect(),
            combined_files: repositories
                .iter()
                .map(|repo| ProjectWorkspaceCombinedFile {
                    repo: (*repo).to_owned(),
                    path: "main.rs".to_owned(),
                    kind: ChangeKind::Modified,
                    added: 1,
                    removed: 2,
                    touched_by: Vec::new(),
                })
                .collect(),
            ..Default::default()
        })),
        0,
    );
}

fn disconnected(width: f32) -> RuneShellState {
    let mut state = workspace(width);
    state.use_remote_legacy_pages();
    state.navigate_workspace(Route::Workspace);
    refresh(&mut state, 10, &["api", "web"]);
    state.take_workspace_events();
    state
}

fn selected(runner: &RuneScreenRunner) -> ProjectWorkspaceViewModel {
    runner.state().with_workspace(|workspace| {
        workspace.project_workspace_view_model(&ProjectId("work".to_owned()))
    })
}

fn filter_dispatches(runner: &mut RuneScreenRunner) -> Vec<Option<String>> {
    runner
        .state_mut()
        .take_events()
        .into_iter()
        .filter_map(|event| match event {
            crate::state::ShellEvent::WorkspaceRepositoryFiltered {
                repository,
            } => Some(repository),
            _ => None,
        })
        .collect()
}

#[test]
fn client_workspace_intent_reuses_the_actual_workspace_filter_on_disconnected_windows()
 {
    for width in [390.0, 1440.0] {
        let mut roots = Roots::default();
        roots
            .register_luau(
                identity("workspace-filter"),
                1,
                [("client".to_owned(), ROOT.to_owned())].into(),
                "client".to_owned(),
            )
            .unwrap();
        let mut client = RuneScreenRunner::with_root(
            disconnected(width),
            (width, 900.0),
            &roots,
            &choice("workspace-filter"),
        )
        .unwrap();
        let mut native =
            RuneScreenRunner::new(disconnected(width), (width, 900.0));
        let ActiveRoot::Installed {
            client: Some(live), ..
        } = &client.state().window_root
        else {
            panic!("installed root");
        };
        let live = Arc::clone(live);
        let binding = |key: &str| {
            let live = live.lock().unwrap();
            let current = live.rendered.as_ref().unwrap();
            live.registry
                .handle(
                    current.mount,
                    &heiko_ui_client::binding::LocalControl {
                        key: NodeKey(key.to_owned()),
                        entity: None,
                    },
                )
                .unwrap()
        };
        assert_eq!(selected(&client), selected(&native));
        for (native_key, label) in [
            ("ws-filter-repo-api", "Filter api"),
            ("ws-filter-repo-web", "Filter web"),
            ("ws-filter-repo-all", "All repositories"),
        ] {
            native.click(native_key).unwrap();
            click(&mut client, label);
            assert_eq!(selected(&client), selected(&native));
            let applied = [selected(&native).repo_filter];
            assert_eq!(filter_dispatches(&mut native), applied);
            assert_eq!(filter_dispatches(&mut client), applied);
            assert!(native.state_mut().take_workspace_events().is_empty());
            assert!(client.state_mut().take_workspace_events().is_empty());
        }
        let older = binding("repo:api");
        refresh(client.state_mut(), 11, &["api", "web"]);
        live.lock().unwrap().press(client.state_mut(), older);
        assert!(
            selected(&client).repo_filter.is_none(),
            "the old view was still authorized"
        );
        client.invalidate();
        client.settle();
        let old_project = binding("repo:api");
        client.state_mut().select_workspace_project(&"home".into());
        client.state_mut().take_workspace_events();
        live.lock().unwrap().press(client.state_mut(), old_project);
        assert!(selected(&client).repo_filter.is_none());
        assert!(filter_dispatches(&mut client).is_empty());
        assert!(client.state_mut().take_workspace_events().is_empty());
    }
}

#[test]
fn client_workspace_intent_rejects_a_host_command_in_the_local_filter() {
    let mut roots = Roots::default();
    let invalid = ROOT.replace(
        "nav.workspace_repository(repo)",
        r#"nav.workspace_repository({ kind = "open_terminal", repo = repo })"#,
    );
    roots
        .register_luau(
            identity("fake-command"),
            1,
            [("client".to_owned(), invalid)].into(),
            "client".to_owned(),
        )
        .unwrap();
    let mut runner = RuneScreenRunner::new(disconnected(1200.), (1200., 900.));
    assert!(runner.choose_root(&roots, &choice("fake-command")).is_err());
    assert_eq!(runner.root(), Choice::Bundled);
    assert!(filter_dispatches(&mut runner).is_empty());
    assert!(runner.state_mut().take_workspace_events().is_empty());
}
