use heiko_ui_data::diff::ChangeKind;
use heiko_ui_plugin::ProjectId;
use heiko_ui_state::project_workspace::{
    ProjectWorkspaceCombinedFile,
    ProjectWorkspaceSnapshot,
};

use super::{harness::*, *};

const ROOT: &str = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav)
    local view = window.workspace_repositories
    if not view then return ui.stack({}) end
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
    state.use_remote_shell();
    state.navigate_workspace(Route::Workspace);
    refresh(&mut state, 10, &["api", "web"]);
    state.take_workspace_events();
    state
}

fn selected_repo(runner: &RuneScreenRunner) -> Option<String> {
    runner
        .state()
        .workspace_selection_for(&ProjectId("work".to_owned()))
        .0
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
        let live = live_root(&client);
        assert!(selected_repo(&client).is_none());
        for (expected, label) in [
            (Some("api".to_owned()), "Filter api"),
            (Some("web".to_owned()), "Filter web"),
            (None, "All repositories"),
        ] {
            click(&mut client, label);
            assert_eq!(selected_repo(&client), expected);
            assert_eq!(filter_dispatches(&mut client), [expected]);
            assert!(client.state_mut().take_workspace_events().is_empty());
        }
        let older = control_handle(&live, "repo:api");
        refresh(client.state_mut(), 11, &["api", "web"]);
        live.lock().unwrap().press(client.state_mut(), older);
        assert!(
            selected_repo(&client).is_none(),
            "the old view was still authorized"
        );
        client.invalidate();
        client.settle();
        let old_project = control_handle(&live, "repo:api");
        client.state_mut().select_workspace_project(&"home".into());
        client.state_mut().take_workspace_events();
        live.lock().unwrap().press(client.state_mut(), old_project);
        assert!(selected_repo(&client).is_none());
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

#[test]
fn repository_rows_projects_active_runs_unpushed_counts_and_four_column_table()
{
    use heiko_agent::{event::StopReason, tool::RunId};
    use heiko_ui_plugin::RepoId;
    use heiko_ui_state::{
        attention::Forecast,
        catalog::{Catalog, Project, Repo},
        view::{
            Ending,
            Item,
            LandedCard,
            Origin,
            RepoLanding,
            RunStatus,
            RunView,
        },
    };

    let mut agent_repo =
        Repo::new("heiko-agent", "/tmp/heiko-agent").in_project("heiko-agent");
    agent_repo.trunk = Some("main".into());
    agent_repo.open_prs = 2;

    let mut plugins_repo = Repo::new("heiko-plugins", "/tmp/heiko-plugins")
        .in_project("heiko-agent");
    plugins_repo.trunk = Some("main".into());

    let catalog = Catalog {
        repos: vec![agent_repo.clone(), plugins_repo.clone()],
        projects: vec![Project::new(
            "heiko-agent",
            "heiko-agent",
            [agent_repo.id.clone(), plugins_repo.id.clone()],
        )],
        ..Catalog::default()
    };

    // 1. Live main run in heiko-agent with 3 landed commits on main.
    let mut main_run =
        RunView::new(RunId("retry-after".into()), "retry-after", "coder", "m")
            .in_project("heiko-agent", "heiko-agent");
    main_run.status = RunStatus::Running;
    let change = |id: &str| heiko_ui_plugin::vcs::ChangeInfo {
        change_id: id.into(),
        commit_id: id.into(),
        description: format!("commit {id}"),
        empty: false,
        conflict: false,
        immutable: false,
        working_copy: false,
        divergent: false,
        bookmarks: vec![],
    };
    main_run.items.push(Item::Landed(LandedCard {
        from: RunId("prev-fork".into()),
        title: "prev-fork".into(),
        changes: vec![change("c1"), change("c2"), change("c3")],
        conflicts: vec![],
        recovered: false,
        kept: false,
    }));

    // 2. Multi-repo fork ready to land in both heiko-agent and heiko-plugins.
    let mut multi_run = RunView::new(
        RunId("rotation-jitter".into()),
        "rotation-jitter",
        "coder",
        "m",
    )
    .in_project("heiko-agent", "heiko-agent");
    multi_run.status = RunStatus::Finished(StopReason::Stop);
    multi_run.enter(RepoId("heiko-plugins".into()));
    multi_run.landings = vec![
        RepoLanding {
            repo: RepoId("heiko-agent".into()),
            forecast: Some(Forecast {
                changes: 1,
                conflicts: vec![],
            }),
            ..Default::default()
        },
        RepoLanding {
            repo: RepoId("heiko-plugins".into()),
            forecast: Some(Forecast {
                changes: 1,
                conflicts: vec![],
            }),
            ..Default::default()
        },
    ];

    // 3. Failed run in heiko-agent.
    let mut failed_run =
        RunView::new(RunId("lane-audit".into()), "lane-audit", "coder", "m")
            .in_project("heiko-agent", "heiko-agent");
    failed_run.status = RunStatus::Finished(StopReason::Error("boom".into()));

    // 4. Ended (landed) run & sub-agent run — must NOT appear in active repo runs.
    let mut ended_run =
        RunView::new(RunId("old-landed".into()), "old-landed", "coder", "m")
            .in_project("heiko-agent", "heiko-agent");
    ended_run.ending = Some(Ending::Landed {
        on: RunId("retry-after".into()),
        changes: 1,
    });

    let mut subagent_run =
        RunView::new(RunId("sub-1".into()), "subagent-helper", "coder", "m")
            .in_project("heiko-agent", "heiko-agent")
            .with_origin(Origin::SubAgent {
                parent: RunId("retry-after".into()),
            });
    subagent_run.status = RunStatus::Running;

    const REPOS_ROOT: &str = r#"
local ui = require("heiko").ui
local repository_rows = require("repository-rows")
return ui.root { id = "window", render = function(window, nav, _, children)
    local page = window.state and window.state.repository_rows
    if not page then return ui.stack({}) end
    return repository_rows.render(page, window, nav, children)
end }
"#;

    for (width, height) in [DESKTOP_VIEWPORT, PHONE_VIEWPORT] {
        let mut state = RuneShellState::new_workspace(width);
        install_default_root_with(&mut state, REPOS_ROOT, &["repository-rows"]);
        state.apply_host_update(
            &HostUpdate::Catalog(Box::new(catalog.clone())),
            1,
        );
        for run in [
            &main_run,
            &multi_run,
            &failed_run,
            &ended_run,
            &subagent_run,
        ] {
            state.apply_host_update(&HostUpdate::Run(Box::new(run.clone())), 1);
        }
        state.select_workspace_project(&"heiko-agent".into());
        state.navigate_workspace(Route::Repositories);

        let nav = state
            .with_workspace(|ws| {
                ws.client_navigation(
                    std::num::NonZeroUsize::new(MAX_RUN_PAGE).unwrap(),
                    None,
                )
            })
            .expect("navigation");
        let ui_state = super::super::ui_state::capture(
            &state,
            &nav,
            (width, height),
            false,
        );
        let rows = ui_state.domain("repository_rows").expect("repository_rows")
            ["rows"]
            .as_array()
            .expect("repository_rows rows");
        assert_eq!(rows.len(), 2);

        let agent_row = rows
            .iter()
            .find(|r| r["name"].as_str() == Some("heiko-agent"))
            .expect("heiko-agent row");
        assert_eq!(agent_row["unpushed"].as_u64(), Some(3));
        assert_eq!(
            agent_row["runs"]
                .as_array()
                .expect("agent runs")
                .iter()
                .map(|r| (
                    r["title"].as_str().unwrap_or_default(),
                    r["status"].as_str().unwrap_or_default(),
                ))
                .collect::<Vec<_>>(),
            vec![
                ("lane-audit", "failed"),
                ("rotation-jitter", "ready"),
                ("retry-after", "working"),
            ]
        );

        let plugins_row = rows
            .iter()
            .find(|r| r["name"].as_str() == Some("heiko-plugins"))
            .expect("heiko-plugins row");
        assert_eq!(plugins_row["unpushed"].as_u64(), Some(0));
        assert_eq!(
            plugins_row["runs"]
                .as_array()
                .expect("plugins runs")
                .iter()
                .map(|r| (
                    r["title"].as_str().unwrap_or_default(),
                    r["status"].as_str().unwrap_or_default(),
                ))
                .collect::<Vec<_>>(),
            vec![("rotation-jitter", "ready")]
        );

        let mut runner = RuneScreenRunner::new(state, (width, height));
        runner.invalidate();
        runner.settle();

        assert!(has_text(&runner, "heiko-agent"));
        assert!(has_text(&runner, "heiko-plugins"));
        assert!(has_text(&runner, "retry-after"));
        assert!(has_text(&runner, "rotation-jitter"));
        assert!(has_text(&runner, "lane-audit"));
        assert!(has_text(&runner, "3"), "expected unpushed badge");
        assert!(
            !has_text(&runner, "old-landed")
                && !has_text(&runner, "subagent-helper"),
            "ended/subagent runs should not be rendered"
        );
        if width >= 720.0 {
            for heading in
                ["Repository", "Branch", "Runs working in it", "Not pushed"]
            {
                assert!(
                    has_text(&runner, heading),
                    "missing table header {heading:?}"
                );
            }
        }
    }
}
