use std::collections::BTreeMap;

use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
};
use heiko_ui_state::{
    route::Route,
    setup::{RepoChoice, SetupStep, SetupUpdate},
    update::HostUpdate,
    workspace::{AddTo, WorkspaceEvent},
};

use super::*;
use crate::shell::root::{Catalog, Choice};

fn choice(name: &str, remote: &str) -> RepoChoice {
    RepoChoice {
        name: name.into(),
        remote: Some(remote.into()),
        description: String::new(),
        branch: "main".into(),
        selected: false,
        available: true,
        remote_fingerprint: None,
        pushed_at: String::new(),
    }
}

fn listing(runner: &mut RuneScreenRunner, repos: Vec<RepoChoice>) {
    let update = HostUpdate::Setup(SetupUpdate::Repos(repos));
    let update = if runner.viewport().0 < 720.0 {
        update
            .for_phones()
            .expect("repository choices reach the phone")
    } else {
        update
    };
    runner.state_mut().apply_host_update(&update, 1);
    runner.invalidate();
    runner.settle();
}

fn selected(runner: &RuneScreenRunner) -> Vec<(String, bool)> {
    runner.state().with_workspace(|workspace| {
        workspace
            .setup
            .selected()
            .map(|repo| (repo.name.clone(), repo.available))
            .collect()
    })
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
fn client_setup_repos_holds_exact_identity_across_pointer_and_host_updates() {
    let identity = ClientContribution {
        package: PackageId::new("setup-repos-test"),
        contribution: ContributionId::new("window"),
        api: ApiVersion::V1,
    };
    let mut roots = Catalog::default();
    roots.register_luau(identity.clone(), 1, BTreeMap::from([("client".into(), r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav, body, children)
    local picker = window.setup_repos
    if not picker then return body end
    local entries = {}
    if children["native/setup-project-name"] then
        table.insert(entries, children["native/setup-project-name"])
    end
    for _, row in picker.rows do
        table.insert(entries, ui.button(row.name, nav.setup_repos({kind = "toggle", row = row.id}), row.id))
    end
    table.insert(entries, ui.button(picker.submit, nav.setup_repos({kind = "submit"}), "submit"))
    return ui.stack(entries)
end }
"#.into())]), "client".into()).unwrap();
    for width in [390., 1440.] {
        exercise(&roots, &Choice::Installed(identity.clone()), width);
    }
}

fn exercise(roots: &Catalog, root: &Choice, width: f32) {
    let mut state = RuneShellState::new_workspace(width);
    state.update_workspace(|ws| {
        ws.adding_to = AddTo::New(String::new());
        ((), ws.navigate(Route::Setup(SetupStep::Repos)))
    });
    let mut runner =
        RuneScreenRunner::with_root(state, (width, 900.0), roots, root)
            .unwrap();
    assert_eq!(runner.root(), *root);
    runner.state_mut().take_workspace_events();

    let original = choice("team/alpha", "https://example.invalid/alpha");
    let replacement = choice("team/alpha", "https://different.invalid/alpha");
    let second = choice("team/beta", "https://example.invalid/beta");
    listing(&mut runner, vec![original.clone(), second.clone()]);
    let control = button(&runner, "team/alpha");
    let [x, y, width, height] = control.rect;
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    runner.runtime.pointer_move(x, y);
    runner.runtime.pointer_down(x, y);
    listing(&mut runner, vec![replacement, second.clone()]);
    runner.runtime.pointer_up(x, y);
    runner.settle();
    assert!(
        selected(&runner).is_empty(),
        "replacement cannot inherit the press"
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());

    listing(&mut runner, vec![original.clone(), second.clone()]);
    for label in ["team/alpha", "team/beta"] {
        let key = button(&runner, label).key.unwrap();
        runner.click(&key).unwrap();
    }
    assert_eq!(
        selected(&runner),
        [("team/alpha".into(), true), ("team/beta".into(), true)]
    );
    let submit = button(&runner, "Clone 2 repositories").key.unwrap();
    runner.click(&submit).unwrap();
    assert!(runner.state_mut().take_workspace_events().is_empty());

    runner.click("input-project-name").unwrap();
    runner.send_key(rune::KeyEvent {
        key: rune::Key::Text("team-tools".into()),
        mods: rune::Mods::default(),
    });
    listing(&mut runner, vec![second.clone()]);
    assert_eq!(runner.state().setup_project_name.text(), "team-tools");
    assert_eq!(
        selected(&runner),
        [("team/beta".into(), true), ("team/alpha".into(), false)]
    );
    let submit = button(&runner, "Clone 2 repositories").key.unwrap();
    runner.click(&submit).unwrap();

    assert!(runner.state_mut().take_workspace_events().is_empty());
    listing(&mut runner, vec![original, second]);
    let submit = button(&runner, "Clone 2 repositories").key.unwrap();
    runner.click(&submit).unwrap();
    let outbound = runner.state_mut().take_workspace_events();
    let clones = outbound
        .iter()
        .filter_map(|event| match event {
            WorkspaceEvent::CloneRepos { repos, into, .. } => {
                Some((repos.clone(), into.clone()))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        clones,
        [(
            vec!["team/alpha".into(), "team/beta".into()],
            AddTo::New("team-tools".into())
        )]
    );
}
