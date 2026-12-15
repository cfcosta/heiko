use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{PluginValue, ProjectId, RepoId};
use heiko_ui_state::{
    catalog::{Catalog, Project, Repo},
    route::Route,
    update::HostUpdate,
    view::{RunStatus, RunView},
    workspace::WorkspaceEvent,
};
use rune::Ime;
use serde_json::json;

use super::{
    super::ui_state::cards::outputs_destination::{
        Connection,
        OutputsDestination,
        SaveRowStatus,
        finish_save,
    },
    harness::*,
    *,
};
use crate::shell::root::{Catalog as Roots, Choice};

const DIRENV_PLUGIN: &str = "heiko-direnv";
const DIRENV_SETTINGS_PAGE: &str = "settings";

fn seeded_run_state(width: f32, height: f32, phone: bool) -> RuneShellState {
    let mut state = workspace(width);
    state.window_size = (width, height);
    state.phone_preview = phone;
    let mut run_a = RunView::new(
        RunId("run-a".into()),
        "Inbox item A",
        "coder",
        "gpt-6-luna",
    )
    .in_project("work", "heiko");
    run_a.status = RunStatus::Running;
    let mut run_b = RunView::new(
        RunId("run-b".into()),
        "Inbox item B",
        "coder",
        "gpt-6-luna",
    )
    .in_project("work", "heiko");
    run_b.status = RunStatus::Finished(heiko_agent::event::StopReason::Stop);
    state.apply_host_update(&HostUpdate::History(vec![run_a, run_b]), 0);
    state.select_workspace_project(&"work".into());
    state.take_workspace_events();
    state
}

fn direnv_settings_route(project: Option<&str>) -> Route {
    let mut params = BTreeMap::new();
    if let Some(project) = project {
        params.insert("project".to_owned(), project.to_owned());
    }
    Route::Plugin {
        plugin: DIRENV_PLUGIN.to_owned(),
        page: DIRENV_SETTINGS_PAGE.to_owned(),
        params,
    }
}

fn direnv_catalog() -> Catalog {
    let mut catalog = Catalog::default();
    let mut alpha =
        Project::new("proj-alpha", "Alpha", [RepoId("repo-a".into())]);
    alpha.plugins.insert(
        DIRENV_PLUGIN.to_owned(),
        PluginValue::from_json(json!({
            "envrc": ["repo-a"],
            "direnv": true,
            "digests": { "repo-a": "digest-a1" },
            "labels": { "repo-a": "service" },
        })),
    );
    catalog.projects.push(alpha);
    catalog.repos.push(Repo {
        id: RepoId("repo-a".into()),
        project: ProjectId("proj-alpha".into()),
        name: "service".into(),
        ..Repo::default()
    });
    catalog.plugin_settings.insert(
        DIRENV_PLUGIN.to_owned(),
        PluginValue::from_json(json!({ "repos": { "repo-a": false } })),
    );
    catalog
}

#[test]
fn client_run_ownership_shared_composer_single_dispatch_and_draft_isolation() {
    let mut roots = Roots::default();
    let installed = register_default_root(&mut roots);

    let mut state = seeded_run_state(1280.0, 800.0, false);
    state.navigate_workspace(Route::Run(RunId("run-b".into())));
    state.take_workspace_events();

    let mut runner = RuneScreenRunner::with_root(
        state,
        (1280.0, 800.0),
        &roots,
        &Choice::Installed(installed),
    )
    .expect("mount installed default root");
    runner.settle();

    // Type draft on run-b, resize desktop -> phone -> desktop, and submit once.
    runner.click("composer-input").expect("focus composer");
    runner.ime(Ime::Commit("Steer run B once".into()));
    runner.state_mut().take_workspace_events();

    runner.resize(390.0, 844.0);
    runner.settle();
    assert_eq!(runner.state().composer_text(), "Steer run B once");

    runner.resize(1280.0, 800.0);
    runner.settle();

    // Single submit through ui_dispatch::apply produces exactly 1 Say;
    // re-applying with the same draft_version is rejected as stale.
    let capture_submit = |state: &RuneShellState| {
        let nav = state
            .with_workspace(|ws| {
                ws.client_navigation(
                    std::num::NonZeroUsize::new(MAX_RUN_PAGE).unwrap(),
                    None,
                )
            })
            .expect("nav");
        let ui_state =
            super::super::ui_state::capture(state, &nav, (1280.0, 800.0));
        let submit = &ui_state["composer_submit"];
        (
            submit["draft_key"].as_str().expect("draft_key").to_owned(),
            submit["draft_version"]
                .as_str()
                .expect("draft_version")
                .to_owned(),
        )
    };
    let (draft_key, draft_version) = capture_submit(runner.state());
    let send_payload = json!({
        "kind": "composer_submit_send",
        "draft_key": draft_key,
        "draft_version": draft_version,
    });
    super::super::ui_dispatch::apply(
        runner.state_mut(),
        None,
        send_payload.clone(),
    );
    super::super::ui_dispatch::apply(runner.state_mut(), None, send_payload);
    let say_events: Vec<_> = runner
        .state_mut()
        .take_workspace_events()
        .into_iter()
        .filter(|ev| {
            matches!(
                ev,
                WorkspaceEvent::Say { run, text, .. }
                    if run == &RunId("run-b".into())
                        && text == "Steer run B once"
            )
        })
        .collect();
    assert_eq!(
        say_events.len(),
        1,
        "1 submit on Run must emit exactly 1 Say targeting run-b"
    );

    // Switch to NewRun: Enter emits exactly 1 NewRun.
    runner.state_mut().navigate_workspace(Route::NewRun);
    runner.invalidate();
    runner.settle();
    runner
        .state_mut()
        .set_composer_text("Launch from shared composer");
    runner.state_mut().take_workspace_events();
    let (draft_key, draft_version) = capture_submit(runner.state());
    super::super::ui_dispatch::apply(
        runner.state_mut(),
        None,
        json!({
            "kind": "composer_submit_send",
            "draft_key": draft_key,
            "draft_version": draft_version,
        }),
    );
    let new_run_events: Vec<_> = runner
        .state_mut()
        .take_workspace_events()
        .into_iter()
        .filter(|ev| {
            matches!(
                ev,
                WorkspaceEvent::NewRun { prompt, .. }
                    if prompt == "Launch from shared composer"
            )
        })
        .collect();
    assert_eq!(
        new_run_events.len(),
        1,
        "1 Enter on NewRun must emit exactly 1 NewRun"
    );
}

#[test]
fn client_run_ownership_rejects_failed_offline_output_save_and_owns_direnv_pane()
 {
    let mut roots = Roots::default();
    let installed = register_default_root(&mut roots);

    // 1. Offline prior Output: Save is disabled offline and a failed save
    //    completion MUST NEVER mark the output as saved.
    let mut output_state = seeded_run_state(390.0, 844.0, true);
    let mut catalog = Catalog::default();
    let mut work = Project::new("work", "Work", []);
    work.plugins.insert(
        "heiko-outputs".into(),
        PluginValue::from_json(json!({
            "host_id": "host-desk-408",
            "host_label": "cfcosta-desk",
            "offline": true,
        })),
    );
    catalog.projects.push(work);
    output_state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 1);
    let mut run =
        RunView::new(RunId("run-out".into()), "run-out", "coder", "m");
    run.project = ProjectId::from("work");
    run.plugin_states.insert(
        "heiko-outputs".into(),
        PluginValue::from_json(json!({
            "outputs": [{
                "run": "run-out",
                "path": "reports/summary.md",
                "name": "summary.md",
                "title": "Summary report",
                "blob": { "id": "blob-408", "size_bytes": 1024 },
                "size": 1024,
                "at": 200,
                "version": 2,
                "state": "handed",
            }]
        })),
    );
    output_state.apply_host_update(&HostUpdate::Run(Box::new(run)), 2);
    output_state.select_workspace_project(&ProjectId::from("work"));
    output_state.navigate_workspace(Route::Plugin {
        plugin: "heiko-outputs".into(),
        page: "outputs".into(),
        params: [("project".into(), "work".into())].into(),
    });
    let mut output_runner = RuneScreenRunner::with_root(
        output_state,
        (390.0, 844.0),
        &roots,
        &Choice::Installed(installed.clone()),
    )
    .expect("mount outputs route");
    output_runner.settle();

    let captured = OutputsDestination::capture(output_runner.state())
        .expect("capture outputs view");
    assert_eq!(captured.view.connection, Connection::Offline);
    assert!(
        !captured.view.rows[0].can_save,
        "offline prior output must disable Save"
    );
    // Attempting to finish an unknown/failed offline save must not mark Saved.
    assert!(!finish_save(
        output_runner.state_mut(),
        "heiko-outputs",
        "offline-fake-op",
        Some("offline: host unreachable"),
    ));
    let after_fail = OutputsDestination::capture(output_runner.state())
        .expect("capture outputs view after failed offline save");
    assert!(
        !matches!(after_fail.view.rows[0].status, SaveRowStatus::Saved { .. }),
        "failed offline save must never mark output as Saved"
    );

    // 2. #442 direnv Settings pane: owned by Luau root across both project menu
    //    scope and global Settings scope without mounting legacy
    //    plugin-settings-child.
    for route in [
        direnv_settings_route(Some("proj-alpha")),
        direnv_settings_route(None),
    ] {
        let mut direnv_state = workspace(1280.0);
        direnv_state.window_size = (1280.0, 800.0);
        direnv_state.apply_host_update(
            &HostUpdate::Catalog(Box::new(direnv_catalog())),
            1,
        );
        direnv_state.select_workspace_project(&ProjectId::from("proj-alpha"));
        direnv_state.navigate_workspace(route.clone());
        direnv_state.take_workspace_events();

        let mut direnv_runner = RuneScreenRunner::with_root(
            direnv_state,
            (1280.0, 800.0),
            &roots,
            &Choice::Installed(installed.clone()),
        )
        .expect("mount direnv settings");
        direnv_runner.settle();

        assert_luau_owned(&direnv_runner);
        assert!(
            !has_key(&direnv_runner, "plugin-settings-child"),
            "{route:?} must not fall back to legacy plugin-settings-child"
        );
    }
}
