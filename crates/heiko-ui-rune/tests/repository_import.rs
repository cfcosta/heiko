//! Adding repositories from GitHub through the rendered shell.

use heiko_crdt::dot::ReplicaId;
use heiko_ui_rune::{RuneScreenRunner, RuneShellState};
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    workspace::{HostCommand, WorkspaceEvent, headless::HeadlessWorkspace},
};

use crate::common::{
    click_label,
    has_text_substr,
    install_default_root,
    make_owner_catalog,
};

#[test]
fn import_returns_to_the_repository_list_and_late_clones_say_nothing() {
    use heiko_ui_state::setup::{ImportOutcome, SetupUpdate};
    let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([4; 16]));
    ws.apply(
        &HostUpdate::Catalog(Box::new(make_owner_catalog(
            "agent-0199b283-f06a-722b-8c75-476700ee1000",
            "heiko",
            &["org/heiko", "org/docbert"],
        ))),
        1,
    );
    ws.navigate(Route::Repositories);
    ws.pick_repos(&[]);
    ws.setup.update(SetupUpdate::Repos(vec![
        heiko_ui_plugin::forge::ForgeRepo {
            name: "org/web".parse().unwrap(),
            branch: "main".into(),
            description: String::new(),
        },
    ]));
    ws.setup.toggle("org/web");
    let [WorkspaceEvent::Command(HostCommand::CloneRepo { request, .. })] =
        ws.clone_selected()[..]
    else {
        panic!("expected a clone");
    };
    let late = HostUpdate::Setup(SetupUpdate::CloneFinished {
        request,
        result: ImportOutcome::Added,
    });
    let mut state = RuneShellState::from_workspace(ws, 1440.0);
    install_default_root(&mut state);
    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    runner.state_mut().take_workspace_events();
    runner.settle();
    assert!(has_text_substr(&runner, "Fetching…"));
    click_label(&mut runner, "Back to repositories");
    runner.state_mut().apply_host_update(&late, 4);
    runner.invalidate();
    runner.settle();
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        Route::Repositories
    );
    assert!(!runner.state_mut().take_workspace_events().iter().any(
        |e| matches!(e, WorkspaceEvent::Command(HostCommand::Say { .. }))
    ));
}
