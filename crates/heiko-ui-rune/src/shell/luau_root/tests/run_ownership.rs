use std::collections::{BTreeMap, BTreeSet};

use heiko_agent::tool::RunId;
use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
    bundle::{HEADER, Metadata, Verified, bundle_digest},
    composer::Mode,
    composer_submit::Action as ComposerAction,
    direnv_settings::{
        PLUGIN_NAME as DIRENV_PLUGIN,
        SETTINGS_PAGE as DIRENV_SETTINGS_PAGE,
    },
    outputs_destination::{Connection, SaveRowStatus},
};
use heiko_ui_client_luau::bundle::Approval;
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
    super::{
        composer_submit::ComposerSubmit,
        outputs_destination::{OutputsDestination, finish_save},
    },
    *,
};
use crate::shell::root::{Catalog as Roots, Choice};

const LEGACY_BODY_PROHIBITION: &str =
    "inbox, new run, and run routes cannot fall back to the legacy body";

const CUSTOM_COMPOSER_SOURCE: &str = r#"
local ui = require("heiko").ui
return ui.replace.composer({
    id = "composer",
    render = function(props, base)
        local spacing = if props.compact or props.mode == "preview" then "small" else "normal"
        return ui.style(ui.stack({ base }), { spacing = spacing })
    end,
})
"#;

fn load_default_root(roots: &mut Roots) -> ClientContribution {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let src_dir = manifest_dir.join("../../client/default/src");
    let mut modules = BTreeMap::new();
    for entry in std::fs::read_dir(&src_dir).expect("read client/default/src") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("luau") {
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .expect("module stem")
                .to_owned();
            let source = std::fs::read_to_string(&path).expect("read luau");
            modules.insert(name, source);
        }
    }
    let id = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("heiko-default-root"),
        contribution: ContributionId::new("window"),
    };
    roots
        .register_luau(id.clone(), 1, modules, "client".to_owned())
        .expect("register heiko-default-root");
    id
}

fn verified_bundle(package: &str, source: &str) -> Verified {
    let metadata = Metadata {
        package: PackageId::new(package),
        api: ApiVersion::V1,
        version: "0.1.0".into(),
        entry: "src/client.luau".into(),
        imports: BTreeMap::new(),
    };
    let digest = bundle_digest(source.as_bytes());
    let digest = (0..digest.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digest[i..i + 2], 16).unwrap())
        .collect::<Vec<_>>();
    let mut bytes = HEADER.to_vec();
    for field in [
        serde_json::to_vec(&metadata).unwrap().as_slice(),
        b"{}",
        &1u64.to_be_bytes(),
        metadata.entry.as_bytes(),
        &digest,
        source.as_bytes(),
    ] {
        bytes.extend((field.len() as u64).to_be_bytes());
        bytes.extend(field);
    }
    Verified::verify(&bytes, &bundle_digest(&bytes)).unwrap()
}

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
fn client_run_ownership_dual_root_inbox_new_run_and_run_reject_legacy_body() {
    let mut roots = Roots::default();
    let installed = load_default_root(&mut roots);
    let body_fault = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("faulted-run-root"),
        contribution: ContributionId::new("window"),
    };
    roots
        .register_luau(
            body_fault.clone(),
            1,
            [(
                "client".to_owned(),
                r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, body)
    return ui.stack({ body })
end }
"#
                .to_owned(),
            )]
            .into(),
            "client".to_owned(),
        )
        .expect("register faulted run root");

    let routes = [
        Route::Inbox {
            done: false,
            item: None,
        },
        Route::Inbox {
            done: false,
            item: Some("run-b".to_owned()),
        },
        Route::NewRun,
        Route::Run(RunId("run-b".into())),
    ];

    for (width, height, phone) in [(1280.0, 800.0, false), (390.0, 844.0, true)]
    {
        for route in &routes {
            let mut bundled_state = seeded_run_state(width, height, phone);
            bundled_state.navigate_workspace(route.clone());
            bundled_state.take_workspace_events();
            let mut bundled = RuneScreenRunner::with_root(
                bundled_state,
                (width, height),
                &roots,
                &Choice::Bundled,
            )
            .expect("mount bundled inbox/new-run/run route");
            bundled.settle();

            let mut luau_state = seeded_run_state(width, height, phone);
            luau_state.navigate_workspace(route.clone());
            luau_state.take_workspace_events();
            let mut luau = RuneScreenRunner::with_root(
                luau_state,
                (width, height),
                &roots,
                &Choice::Installed(installed.clone()),
            )
            .expect("mount luau inbox/new-run/run route");
            luau.settle();

            let keys: BTreeSet<String> =
                luau.elements().into_iter().filter_map(|e| e.key).collect();
            assert!(
                keys.contains("luau-window-root"),
                "{route:?} must mount luau-window-root"
            );
            assert!(
                !keys.contains("legacy-root-body"),
                "{route:?} must never mount legacy-root-body"
            );
            assert_eq!(
                bundled.state().with_workspace(|ws| ws.route().clone()),
                luau.state().with_workspace(|ws| ws.route().clone()),
            );

            let mut fault_state = seeded_run_state(width, height, phone);
            fault_state.navigate_workspace(route.clone());
            let Err(err) = RuneScreenRunner::with_root(
                fault_state,
                (width, height),
                &roots,
                &Choice::Installed(body_fault.clone()),
            ) else {
                panic!("faulted run root must be rejected on {route:?}");
            };
            let summary = format!("{err:?}");
            assert!(
                summary.contains(LEGACY_BODY_PROHIBITION),
                "unexpected rejection on {route:?}: {summary}"
            );
        }
    }
}

#[test]
fn client_run_ownership_shared_composer_owner_single_dispatch_and_draft_isolation()
 {
    let mut roots = Roots::default();
    let installed = load_default_root(&mut roots);

    let mut state = seeded_run_state(1280.0, 800.0, false);
    let custom_owner = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("custom-run-composer"),
        contribution: ContributionId::new("composer"),
    };
    let archive =
        verified_bundle("custom-run-composer", CUSTOM_COMPOSER_SOURCE);
    let pins = BTreeMap::new();
    state
        .mount_client_child_package(
            &archive,
            &Approval {
                package: &archive.metadata().package,
                digest: archive.digest(),
                pins: &pins,
            },
        )
        .expect("mount custom ui.replace.composer child");
    state
        .set_client_composer_override(Some(custom_owner.clone()))
        .expect("select custom ui.replace.composer child");
    state.navigate_workspace(Route::Run(RunId("run-b".into())));
    state.take_workspace_events();

    let mut runner = RuneScreenRunner::with_root(
        state,
        (1280.0, 800.0),
        &roots,
        &Choice::Installed(installed),
    )
    .expect("mount installed default root with custom composer");
    runner.settle();

    // User ui.replace.composer child owns the shared composer without a hidden
    // legacy body behind it.
    assert_eq!(
        runner.state().active_composer_owner(),
        Some(custom_owner.clone())
    );
    let keys: BTreeSet<String> = runner
        .elements()
        .into_iter()
        .filter_map(|e| e.key)
        .collect();
    assert!(!keys.contains("legacy-root-body"));

    // Type draft on run-b, resize desktop -> phone -> desktop, and submit once.
    runner.click("composer-input").expect("focus composer");
    runner.ime(Ime::Commit("Steer run B once".into()));
    runner.state_mut().take_workspace_events();

    runner.resize(390.0, 844.0);
    runner.settle();
    assert_eq!(runner.state().composer_text(), "Steer run B once");
    assert_eq!(
        runner.state().active_composer_owner(),
        Some(custom_owner.clone())
    );

    runner.resize(1280.0, 800.0);
    runner.settle();

    // Single submit through ComposerSubmit::apply produces exactly 1 Say;
    // re-applying the same binding is rejected (catches double dispatch from a
    // hidden native composer behind the replacement).
    let run_cap = ComposerSubmit::capture(runner.state(), false).unwrap();
    assert_eq!(run_cap.view.mode, Mode::Run);
    assert_eq!(run_cap.view.target_run.as_deref(), Some("run-b"));
    let send = run_cap
        .view
        .bind(ComposerAction::Send {
            draft_key: run_cap.view.draft_key.clone(),
            draft_version: run_cap.view.draft_version.clone(),
            revision: run_cap.view.revision.clone(),
        })
        .expect("bind current run send");
    assert!(run_cap.clone().apply(runner.state_mut(), &send).is_some());
    assert!(
        run_cap.apply(runner.state_mut(), &send).is_none(),
        "second dispatch for same click/binding must be rejected"
    );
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

    // Switch to NewRun: composer child owner stays active and Enter emits
    // exactly 1 NewRun.
    runner.state_mut().navigate_workspace(Route::NewRun);
    runner.invalidate();
    runner.settle();
    assert_eq!(runner.state().active_composer_owner(), Some(custom_owner));
    runner
        .state_mut()
        .set_composer_text("Launch from shared composer");
    runner.state_mut().take_workspace_events();
    let launched = ComposerSubmit::submit_from_enter(runner.state_mut(), false)
        .expect("Enter on NewRun submits through public ComposerSubmit");
    assert_eq!(launched.text, "Launch from shared composer");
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
fn client_run_ownership_rejects_failed_offline_output_save_and_legacy_direnv_pane()
 {
    let mut roots = Roots::default();
    let installed = load_default_root(&mut roots);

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

        let keys: BTreeSet<String> = direnv_runner
            .elements()
            .into_iter()
            .filter_map(|e| e.key)
            .collect();
        assert!(
            keys.contains("luau-window-root"),
            "{route:?} must mount luau-window-root"
        );
        assert!(
            !keys.contains("legacy-root-body"),
            "{route:?} must not mount legacy-root-body"
        );
        assert!(
            !keys.contains("plugin-settings-child"),
            "{route:?} must not fall back to legacy plugin-settings-child"
        );
    }

    // 3. Faulted root combining legacy body with settings::SLOT on direnv
    //    settings is rejected by the owned_by_legacy guard.
    let legacy_settings_fault = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("faulted-direnv-settings-root"),
        contribution: ContributionId::new("window"),
    };
    roots
        .register_luau(
            legacy_settings_fault.clone(),
            1,
            [(
                "client".to_owned(),
                r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, body, children)
    local slot = children["native/settings-slot"]
    if slot then
        return ui.stack({ body, slot })
    end
    return ui.stack({ body })
end }
"#
                .to_owned(),
            )]
            .into(),
            "client".to_owned(),
        )
        .expect("register faulted direnv settings root");

    let mut fault_state = workspace(1280.0);
    fault_state.window_size = (1280.0, 800.0);
    fault_state
        .apply_host_update(&HostUpdate::Catalog(Box::new(direnv_catalog())), 1);
    fault_state.select_workspace_project(&ProjectId::from("proj-alpha"));
    fault_state.navigate_workspace(direnv_settings_route(Some("proj-alpha")));
    let Err(err) = RuneScreenRunner::with_root(
        fault_state,
        (1280.0, 800.0),
        &roots,
        &Choice::Installed(legacy_settings_fault),
    ) else {
        panic!(
            "faulted root combining body with native/settings-slot must be rejected"
        );
    };
    let summary = format!("{err:?}");
    assert!(
        summary.contains(
            "direnv settings route cannot fall back to the legacy body"
        ) || summary
            .contains("the legacy body already owns this settings page"),
        "unexpected rejection for legacy direnv settings slot: {summary}"
    );
}
