use heiko_ui_state::project_workspace::ProjectWorkspaceSnapshot;

use super::*;

const ROOT: &str = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav)
    local terminal = window.workspace_terminal
    if not terminal then return ui.text("Terminal unavailable") end
    local buttons = {
        ui.button("Open terminal", nav.workspace_terminal({ kind = "open" }), "open"),
    }
    if terminal.picker_open then
        for _, repo in ipairs(terminal.repositories) do
            table.insert(buttons, ui.button("Terminal " .. repo,
                nav.workspace_terminal({ kind = "launch", repository = repo }), "repo:" .. repo))
        end
        table.insert(buttons, ui.button("Workspace root",
            nav.workspace_terminal({ kind = "launch" }), "root"))
        table.insert(buttons, ui.button("Cancel terminal",
            nav.workspace_terminal({ kind = "cancel" }), "cancel"))
    end
    return ui.stack(buttons)
end }
"#;

fn refresh(state: &mut RuneShellState, revision: u64, names: &[&str]) {
    state.apply_host_update(
        &HostUpdate::ProjectWorkspace(Box::new(ProjectWorkspaceSnapshot {
            project: "work".into(),
            revision,
            repo_names: names.iter().map(|name| (*name).to_owned()).collect(),
            ..Default::default()
        })),
        0,
    );
}

fn prepared(
    width: f32,
    repos: &[&str],
    remote: bool,
) -> (RuneScreenRunner, Arc<Mutex<Live>>, Roots) {
    let mut roots = Roots::default();
    roots
        .register_luau(
            identity("workspace-terminal"),
            1,
            [("client".to_owned(), ROOT.to_owned())].into(),
            "client".to_owned(),
        )
        .unwrap();
    let mut state = workspace(width);
    if remote {
        state.use_remote_legacy_pages();
    }
    state.navigate_workspace(Route::Workspace);
    refresh(&mut state, 1, repos);
    state.take_workspace_events();
    let runner = RuneScreenRunner::with_root(
        state,
        (width, 900.),
        &roots,
        &choice("workspace-terminal"),
    )
    .unwrap();
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("the terminal root is installed")
    };
    let live = Arc::clone(live);
    (runner, live, roots)
}

fn handle(live: &Mutex<Live>, key: &str) -> Handle {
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
}

#[derive(Default)]
struct Launcher(Vec<String>);

impl Launcher {
    fn apply(
        &mut self,
        runner: &mut RuneScreenRunner,
        expected: Option<Option<&str>>,
        single: bool,
    ) {
        let events = runner.state_mut().take_workspace_events();
        let Some(repo) = expected else {
            assert!(events.is_empty(), "unexpected terminal event {events:?}");
            return;
        };
        let [
            WorkspaceEvent::OpenProjectTerminal {
                project,
                repo: actual,
            },
        ] = events.as_slice()
        else {
            panic!("expected one terminal request, got {events:?}")
        };
        assert_eq!(project.as_str(), "work");
        assert_eq!(actual.as_deref(), repo);

        // The fixture resolves only its known project and repository names.
        let cwd = match actual.as_deref() {
            Some("web") => "/fixture/work/web",
            None if single => "/fixture/work/api",
            None => "/fixture/work",
            actual => panic!("unexpected resolver input {actual:?}"),
        };
        self.0.push(cwd.to_owned());
    }
}

#[test]
fn client_terminal_launch_uses_the_native_picker_and_one_resolved_target() {
    let (mut runner, _, _) = prepared(1440.0, &["api", "web"], false);
    let mut launcher = Launcher::default();
    launcher.apply(&mut runner, None, false);

    click(&mut runner, "Open terminal");
    launcher.apply(&mut runner, None, false);
    runner.resize(980.0, 850.0);
    launcher.apply(&mut runner, None, false);
    click(&mut runner, "Cancel terminal");
    launcher.apply(&mut runner, None, false);
    assert!(
        !runner
            .elements()
            .iter()
            .any(|item| item.label.as_deref() == Some("Workspace root"))
    );

    click(&mut runner, "Open terminal");
    click(&mut runner, "Terminal web");
    launcher.apply(&mut runner, Some(Some("web")), false);
    click(&mut runner, "Open terminal");
    click(&mut runner, "Workspace root");
    launcher.apply(&mut runner, Some(None), false);

    let (mut one, _, _) = prepared(1440.0, &["api"], false);
    click(&mut one, "Open terminal");
    launcher.apply(&mut one, Some(None), true);
    assert_eq!(
        launcher.0,
        ["/fixture/work/web", "/fixture/work", "/fixture/work/api"]
    );

    for (width, repos, remote) in [
        (1440., &[][..], false),
        (390., &["api"][..], false),
        (1440., &["api"][..], true),
    ] {
        let (mut unavailable, _, _) = prepared(width, repos, remote);
        assert!(
            unavailable.elements().iter().any(
                |item| item.text.as_deref() == Some("Terminal unavailable")
            )
        );
        launcher.apply(&mut unavailable, None, false);
    }
}

#[test]
fn client_terminal_launch_expires_after_scope_changes_and_refuses_forged_paths()
{
    let (mut runner, live, mut roots) =
        prepared(1440.0, &["api", "web"], false);
    let mut launcher = Launcher::default();
    click(&mut runner, "Open terminal");
    let stale = handle(&live, "repo:web");
    refresh(runner.state_mut(), 2, &["api", "tools"]);
    live.lock().unwrap().press(runner.state_mut(), stale);
    launcher.apply(&mut runner, None, false);
    runner.invalidate();
    runner.settle();

    let phone = handle(&live, "root");
    runner.state_mut().apply(ShellAction::Resize(390.0));
    live.lock().unwrap().press(runner.state_mut(), phone);
    launcher.apply(&mut runner, None, false);
    runner.resize(1440.0, 900.);
    let other_project = handle(&live, "root");
    runner.state_mut().select_workspace_project(&"home".into());
    runner.state_mut().take_workspace_events();
    live.lock()
        .unwrap()
        .press(runner.state_mut(), other_project);
    launcher.apply(&mut runner, None, false);

    let invalid = ROOT.replace(
        r#"nav.workspace_terminal({ kind = "open" })"#,
        r#"nav.workspace_terminal({ kind = "open", path = "/tmp/elsewhere" })"#,
    );
    roots
        .register_luau(
            identity("forged-terminal"),
            1,
            [("client".to_owned(), invalid)].into(),
            "client".to_owned(),
        )
        .unwrap();
    runner.state_mut().select_workspace_project(&"work".into());
    runner.open(crate::ShellRoute::Workspace);
    runner.state_mut().take_workspace_events();
    assert!(
        runner
            .choose_root(&roots, &choice("forged-terminal"))
            .is_err()
    );
    assert_eq!(runner.root(), choice("workspace-terminal"));
    launcher.apply(&mut runner, None, false);
    assert!(launcher.0.is_empty());
}
