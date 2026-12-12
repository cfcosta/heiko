//! Add existing Git and Jujutsu folders through the desktop picker and host.

#![allow(
    clippy::disallowed_methods,
    reason = "tests are synchronous entry points"
)]

use std::{fs, path::Path, process::Command};

use heiko_agent::agent::Agent;
use heiko_testing::{git::git, scripted::ScriptedModel};
use heiko_ui::{
    accounts::Credentials,
    host::{Host, HostConfig, HostOut},
    mirror,
};
use heiko_ui_state::{
    phones::PhoneUp,
    route::Route,
    setup::SetupUpdate,
    update::HostUpdate,
    workspace::WorkspaceEvent,
};

use crate::common::screen::{HostScreen, shows_text};

fn make_checkout(path: &Path, colocated: bool) {
    fs::create_dir(path).unwrap();
    git(path, &["init", "--quiet"]);
    fs::write(path.join("tracked"), "original\n").unwrap();
    git(path, &["add", "tracked"]);
    git(path, &["commit", "--quiet", "-m", "initial"]);
    if colocated {
        let output = Command::new("jj")
            .args([
                "--config",
                "user.name=Fixture",
                "--config",
                "user.email=fixture@example.com",
                "git",
                "init",
                "--colocate",
            ])
            .env("JJ_CONFIG", "")
            .current_dir(path)
            .output()
            .expect("jj runs");
        assert!(output.status.success(), "{output:?}");
    }
    fs::write(path.join("tracked"), "staged\n").unwrap();
    git(path, &["add", "tracked"]);
    fs::write(path.join("tracked"), "unstaged\n").unwrap();
    fs::write(path.join("untracked"), "untracked\n").unwrap();
}

fn add_answer(ui: &mut HostScreen, folder: &Path) -> Result<String, String> {
    ui.screen.click("add-local-folder").unwrap();
    ui.screen
        .resolve_file_dialog(Some(folder.to_owned()))
        .unwrap();
    assert!(shows_text(&ui.screen, "Adding local repository…"));
    let events = ui.screen.state_mut().take_workspace_events();
    let [
        WorkspaceEvent::AddLocalRepo {
            request,
            folder: chosen,
            ..
        },
    ] = events.as_slice()
    else {
        panic!("expected a single local event: {events:?}");
    };
    assert_eq!(chosen, folder);
    assert!(
        mirror::from_phone(
            heiko_crdt::canonical::encode(&PhoneUp::Event(events[0].clone()),)
                .unwrap()
        )
        .is_none()
    );
    ui.send(events.clone());
    ui.wait_for(|_, output| match output {
        HostOut::Update(HostUpdate::Setup(SetupUpdate::LocalRepoAdded {
            request: answered,
            result,
        })) if answered == request => Some(result.clone()),
        _ => None,
    })
}

#[test]
fn add_local_folder_preserves_git_state_and_recovers_from_catalog_failure() {
    let data = tempfile::tempdir().unwrap();
    let project_list = data.path().join("projects.json");
    let config = HostConfig {
        credentials: Credentials::new(data.path().join("credentials")),
        model: None,
        store: data.path().join("runs.db"),
        repos: data.path().join("repos"),
        settings: data.path().join("models.json"),
        project_list: project_list.clone(),
        home: None,
        services: Default::default(),
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
    heiko::install();
    let (host, events) = Host::with_agent(
        runtime,
        Agent::new(ScriptedModel::new()).name("coder"),
        store,
        config,
    );
    let other = host.block_on(host.create_project("Other")).unwrap();
    let project = host.block_on(host.create_project("Local work")).unwrap();
    let mut ui = HostScreen::new(host, events, Route::Repositories);
    ui.screen.state_mut().update_workspace(|ws| {
        let mut events = ws.select_project(&project);
        events.extend(ws.navigate(Route::Repositories));
        ((), events)
    });
    ui.screen.invalidate();
    ui.screen.settle();
    ui.screen.state_mut().take_workspace_events();

    ui.screen.click("add-local-folder").unwrap();
    ui.screen.resolve_file_dialog(None).unwrap();
    assert!(ui.screen.state_mut().take_workspace_events().is_empty());
    assert_eq!(ui.screen.state().route_debug(), "Repositories");
    ui.screen.resize(390.0, 844.0);
    assert!(
        !ui.screen
            .elements()
            .iter()
            .any(|element| element.key.as_deref() == Some("add-local-folder"))
    );
    ui.screen.resize(1440.0, 900.0);

    assert!(add_answer(&mut ui, data.path()).is_err());
    for (name, colocated) in [("git folder", false), ("jj folder", true)] {
        let folder = data.path().join(name);
        make_checkout(&folder, colocated);
        let head = git(&folder, &["rev-parse", "HEAD"]);
        let branch = git(&folder, &["symbolic-ref", "HEAD"]);
        let index = fs::read(folder.join(".git/index")).unwrap();
        let assert_preserved = || {
            assert_eq!(git(&folder, &["rev-parse", "HEAD"]), head);
            assert_eq!(git(&folder, &["symbolic-ref", "HEAD"]), branch);
            assert_eq!(fs::read(folder.join(".git/index")).unwrap(), index);
            assert_eq!(
                fs::read(folder.join("tracked")).unwrap(),
                b"unstaged\n"
            );
            assert_eq!(
                fs::read(folder.join("untracked")).unwrap(),
                b"untracked\n"
            );
        };

        if !colocated {
            let backup = project_list.with_extension("backup");
            fs::rename(&project_list, &backup).unwrap();
            fs::create_dir(&project_list).unwrap();
            assert!(add_answer(&mut ui, &folder).is_err());
            assert_preserved();
            assert!(ui.host.catalog_now().repos_of(&project).is_empty());
            fs::remove_dir(&project_list).unwrap();
            fs::rename(&backup, &project_list).unwrap();
        }

        let added = add_answer(&mut ui, &folder).unwrap();
        assert!(shows_text(&ui.screen, &format!("Added {added}")));
        assert!(folder.join(".jj").is_dir());
        assert_preserved();
        assert!(
            add_answer(&mut ui, &folder)
                .unwrap_err()
                .contains("listed already")
        );
        assert_preserved();

        let catalog = ui.host.catalog_now();
        let repo = catalog.listed().find(|repo| repo.name == added).unwrap();
        assert_eq!(repo.project, project);
        assert_eq!(
            std::path::PathBuf::from(&repo.path),
            folder.canonicalize().unwrap()
        );
        assert!(catalog.repos_of(&other).is_empty());
    }
    assert_eq!(ui.host.catalog_now().repos_of(&project).len(), 2);
}
