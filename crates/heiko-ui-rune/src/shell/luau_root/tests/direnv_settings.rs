use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_client::direnv_settings::{
    Action,
    PLUGIN_NAME,
    RepoSetting,
    SETTINGS_PAGE,
    View,
};
use heiko_ui_plugin::{PluginValue, ProjectId, RepoId};
use heiko_ui_state::{
    catalog::{Catalog, Project, Repo},
    route::Route,
    update::HostUpdate,
    view::{RunStatus, RunView},
    workspace::WorkspaceEvent,
};
use serde_json::json;

use super::*;

const SECRET_ENVRC_CANARY: &str = "DIRENV_SECRET_CANARY_442=hunter2-never-leak";
const ENVRC_V1: &str =
    "export DIRENV_SECRET_CANARY_442=hunter2-never-leak\nuse flake";
const ENVRC_V2: &str =
    "export DIRENV_SECRET_CANARY_442=hunter2-never-leak\nuse nix";

const DIRENV_SETTINGS_ROOT: &str = r#"
local ui = require("heiko").ui
local direnv_settings = require("direnv-settings")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.direnv_settings then
        return direnv_settings.render(window.direnv_settings, window, nav, children)
    end
    return ui.stack({ body })
end }
"#;

fn install_direnv_settings_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), DIRENV_SETTINGS_ROOT.into()),
                (
                    "direnv-settings".into(),
                    include_str!(
                        "../../../../../../client/default/src/direnv-settings.luau"
                    )
                    .into(),
                ),
            ]
            .into(),
        ),
        "client".into(),
    )
    .unwrap();
    state.install_local_root(root).unwrap();
}

fn settings_route(project: Option<&str>) -> Route {
    let mut params = BTreeMap::new();
    if let Some(project) = project {
        params.insert("project".to_owned(), project.to_owned());
    }
    Route::Plugin {
        plugin: PLUGIN_NAME.to_owned(),
        page: SETTINGS_PAGE.to_owned(),
        params,
    }
}

struct ProjectSpec<'a> {
    id: &'a str,
    direnv: bool,
    repos: &'a [(&'a str, &'a str)],
    digests: &'a [(&'a str, &'a str)],
}

fn make_catalog(
    projects: &[ProjectSpec<'_>],
    decisions: &BTreeMap<String, bool>,
) -> Catalog {
    let mut catalog = Catalog::default();
    for spec in projects {
        let mut project = Project::new(
            spec.id,
            spec.id,
            spec.repos.iter().map(|(id, _)| RepoId((*id).into())),
        );
        let envrc: Vec<&str> = spec.repos.iter().map(|(id, _)| *id).collect();
        let digests: BTreeMap<&str, &str> =
            spec.digests.iter().copied().collect();
        let labels: BTreeMap<&str, &str> = spec.repos.iter().copied().collect();
        project.plugins.insert(
            PLUGIN_NAME.to_owned(),
            PluginValue::from_json(json!({
                "envrc": envrc,
                "direnv": spec.direnv,
                "digests": digests,
                "labels": labels,
            })),
        );
        catalog.projects.push(project);
        for (repo_id, label) in spec.repos {
            catalog.repos.push(Repo {
                id: RepoId((*repo_id).into()),
                project: ProjectId(spec.id.into()),
                name: (*label).into(),
                ..Repo::default()
            });
        }
    }
    catalog.plugin_settings.insert(
        PLUGIN_NAME.to_owned(),
        PluginValue::from_json(json!({ "repos": decisions })),
    );
    catalog
}

fn make_asked_run(
    run_id: &str,
    project_id: &str,
    repo_id: &str,
    envrc: &str,
) -> RunView {
    let mut run = RunView::new(RunId(run_id.into()), run_id, "coder", "model");
    run.project = ProjectId(project_id.into());
    run.status = RunStatus::Running;
    run.plugin_states.insert(
        PLUGIN_NAME.to_owned(),
        PluginValue::from_json(json!({
            "now": {
                "kind": "asked",
                "repo": repo_id,
                "envrc": envrc,
            }
        })),
    );
    run
}

fn setup_runner(
    width: f32,
    scope: Option<&str>,
    catalog: Catalog,
    runs: Vec<RunView>,
) -> (RuneScreenRunner, Arc<Mutex<Live>>) {
    let mut state = RuneShellState::new_workspace(width);
    state.window_size = (width, 900.0);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 1);
    for run in runs {
        state.apply_host_update(&HostUpdate::Run(Box::new(run)), 2);
    }
    state.navigate_workspace(settings_route(scope));
    state.take_workspace_events();
    install_direnv_settings_root(&mut state);
    let mut runner = RuneScreenRunner::new(state, (width, 900.0));
    runner.settle();
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("direnv settings root should be installed");
    };
    let live = live.clone();
    (runner, live)
}

fn repo_control_key(project_id: &str, repo_id: &str) -> String {
    format!("direnv-settings-repo-{project_id}-{repo_id}")
}

fn control_handle(live: &Mutex<Live>, key: &str) -> Handle {
    let live = live.lock().unwrap();
    let current = live.rendered.as_ref().unwrap();
    assert_eq!(current.owner.package.as_str(), "heiko-default-root");
    live.registry
        .handle(
            current.mount,
            &LocalControl {
                key: NodeKey(key.to_owned()),
                entity: None,
            },
        )
        .unwrap_or_else(|| panic!("missing direnv settings control {key:?}"))
}

fn has_control(live: &Mutex<Live>, key: &str) -> bool {
    let live = live.lock().unwrap();
    let Some(current) = live.rendered.as_ref() else {
        return false;
    };
    live.registry
        .handle(
            current.mount,
            &LocalControl {
                key: NodeKey(key.to_owned()),
                entity: None,
            },
        )
        .is_some()
}

fn has_text(runner: &RuneScreenRunner, needle: &str) -> bool {
    runner
        .elements()
        .into_iter()
        .any(|el| !el.exiting && el.text.as_deref() == Some(needle))
}

fn has_native_settings_child(runner: &RuneScreenRunner) -> bool {
    runner.elements().into_iter().any(|el| {
        !el.exiting && el.key.as_deref() == Some("plugin-settings-child")
    })
}

fn capture_view(runner: &RuneScreenRunner) -> Option<View> {
    let (input, _) = Input::capture(
        runner.state(),
        runner.viewport(),
        None,
        &PackageId::new("heiko-default-root"),
        None,
    );
    input.direnv_settings.map(|d| d.view)
}

fn assert_no_secret_leak(runner: &RuneScreenRunner, canary: &str) {
    let (input, _) = Input::capture(
        runner.state(),
        runner.viewport(),
        None,
        &PackageId::new("heiko-default-root"),
        None,
    );
    assert!(
        !input.props().to_string().contains(canary),
        "secret .envrc content leaked into Luau props"
    );
    assert!(
        !runner.accessibility_json().to_string().contains(canary),
        "secret .envrc content leaked into accessibility tree"
    );
    assert!(
        !format!("{:?}", runner.elements()).contains(canary),
        "secret .envrc content leaked into rendered elements"
    );
}

fn take_decide_acts(runner: &mut RuneScreenRunner) -> Vec<(String, bool)> {
    runner
        .state_mut()
        .take_workspace_events()
        .into_iter()
        .filter_map(|event| match event {
            WorkspaceEvent::PluginAct { plugin, action, .. } => {
                assert_eq!(plugin, PLUGIN_NAME);
                assert_eq!(action["act"], "decide");
                Some((
                    action["repo"].as_str().unwrap().to_owned(),
                    action["load"].as_bool().unwrap(),
                ))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn client_direnv_settings_owns_pane_distinguishes_similar_names_and_honors_scopes()
 {
    let mut decisions = BTreeMap::from([
        ("repo-service-1".to_owned(), false),
        ("repo-service-2".to_owned(), true),
        ("repo-beta-1".to_owned(), false),
    ]);
    let projects = [
        ProjectSpec {
            id: "proj-alpha",
            direnv: true,
            repos: &[
                ("repo-service-1", "service"),
                ("repo-service-2", "service"),
            ],
            digests: &[
                ("repo-service-1", "digest-a1"),
                ("repo-service-2", "digest-a2"),
            ],
        },
        ProjectSpec {
            id: "proj-beta",
            direnv: true,
            repos: &[("repo-beta-1", "service")],
            digests: &[("repo-beta-1", "digest-b1")],
        },
    ];

    let (mut runner, live) = setup_runner(
        1440.0,
        Some("proj-alpha"),
        make_catalog(&projects, &decisions),
        vec![make_asked_run(
            "run-1",
            "proj-alpha",
            "repo-service-1",
            ENVRC_V1,
        )],
    );

    // Client owns the pane; legacy native settings_pane child must not mount.
    assert!(!has_native_settings_child(&runner));
    assert_no_secret_leak(&runner, SECRET_ENVRC_CANARY);

    let view = capture_view(&runner).expect("direnv settings view");
    assert_eq!(view.scope_project.as_deref(), Some("proj-alpha"));
    assert!(view.direnv_available);
    assert_eq!(view.rows.len(), 2);
    assert_eq!(view.rows[0].repo_id, "repo-service-1");
    assert_eq!(view.rows[1].repo_id, "repo-service-2");
    assert_eq!(view.rows[0].label, "service");
    assert_eq!(view.rows[1].label, "service");
    assert!(!has_control(
        &live,
        &repo_control_key("proj-beta", "repo-beta-1")
    ));

    // Toggle first similar-named repo ON -> exact decision for repo-service-1 only.
    let h1 = control_handle(
        &live,
        &repo_control_key("proj-alpha", "repo-service-1"),
    );
    live.lock()
        .unwrap()
        .activate(runner.state_mut(), h1, Source::Pointer);
    assert_eq!(
        take_decide_acts(&mut runner),
        vec![("repo-service-1".to_owned(), true)]
    );

    // Apply saved decision, reopen pane, and confirm saved value & neighbor unchanged.
    decisions.insert("repo-service-1".to_owned(), true);
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(make_catalog(&projects, &decisions))),
        3,
    );
    runner.state_mut().navigate_workspace(Route::inbox());
    runner.invalidate();
    runner.settle();
    runner
        .state_mut()
        .navigate_workspace(settings_route(Some("proj-alpha")));
    runner.invalidate();
    runner.settle();

    let reopened = capture_view(&runner).expect("reopened view");
    assert!(
        reopened
            .row("proj-alpha", "repo-service-1")
            .unwrap()
            .enabled
    );
    assert!(
        reopened
            .row("proj-alpha", "repo-service-2")
            .unwrap()
            .enabled
    );

    // Toggle second similar-named repo OFF -> exact decision for repo-service-2 only.
    let h2 = control_handle(
        &live,
        &repo_control_key("proj-alpha", "repo-service-2"),
    );
    live.lock()
        .unwrap()
        .activate(runner.state_mut(), h2, Source::Pointer);
    assert_eq!(
        take_decide_acts(&mut runner),
        vec![("repo-service-2".to_owned(), false)]
    );

    // All-project scope lists both proj-alpha and proj-beta repos.
    runner.state_mut().navigate_workspace(settings_route(None));
    runner.invalidate();
    runner.settle();
    let all_view = capture_view(&runner).expect("all-project view");
    assert_eq!(all_view.scope_project, None);
    assert_eq!(all_view.rows.len(), 3);
    assert!(has_control(
        &live,
        &repo_control_key("proj-beta", "repo-beta-1")
    ));

    // Missing direnv loader in any selected project disables toggles across pane.
    let missing_loader = [
        ProjectSpec {
            id: "proj-alpha",
            direnv: true,
            repos: &[("repo-service-1", "service")],
            digests: &[("repo-service-1", "digest-a1")],
        },
        ProjectSpec {
            id: "proj-beta",
            direnv: false,
            repos: &[("repo-beta-1", "service")],
            digests: &[("repo-beta-1", "digest-b1")],
        },
    ];
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(make_catalog(
            &missing_loader,
            &decisions,
        ))),
        4,
    );
    runner.invalidate();
    runner.settle();
    assert!(!capture_view(&runner).unwrap().direnv_available);
    assert!(has_text(&runner, "direnv is not installed."));
    assert!(!has_control(
        &live,
        &repo_control_key("proj-alpha", "repo-service-1")
    ));

    // Empty state when no repository has an .envrc.
    let empty_projects = [ProjectSpec {
        id: "proj-alpha",
        direnv: true,
        repos: &[],
        digests: &[],
    }];
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(make_catalog(
            &empty_projects,
            &decisions,
        ))),
        5,
    );
    runner.invalidate();
    runner.settle();
    assert!(capture_view(&runner).unwrap().rows.is_empty());
    assert!(has_text(&runner, "No repository has an .envrc."));
}

#[test]
fn client_direnv_settings_model_rejects_stale_changed_file_and_out_of_scope_decisions()
 {
    // Deterministic state-machine model covering scope, availability,
    // repo add/remove, .envrc file change, decline, delayed response, and retry.
    let mut decisions = BTreeMap::from([
        ("repo-a".to_owned(), false),
        ("repo-b".to_owned(), false),
    ]);
    let mut projects_v1 = vec![
        ProjectSpec {
            id: "proj-alpha",
            direnv: true,
            repos: &[("repo-a", "api"), ("repo-b", "api")],
            digests: &[],
        },
        ProjectSpec {
            id: "proj-beta",
            direnv: true,
            repos: &[("repo-c", "worker")],
            digests: &[],
        },
    ];

    let (mut runner, live) = setup_runner(
        1440.0,
        Some("proj-alpha"),
        make_catalog(&projects_v1, &decisions),
        vec![make_asked_run("run-1", "proj-alpha", "repo-a", ENVRC_V1)],
    );
    assert_no_secret_leak(&runner, SECRET_ENVRC_CANARY);

    let mut applied_count = 0usize;
    let mut rejected_count = 0usize;

    // Capture handle for repo-a at ENVRC_V1 before file changes.
    let stale_v1_handle =
        control_handle(&live, &repo_control_key("proj-alpha", "repo-a"));

    // 1. File change (.envrc mutates from ENVRC_V1 to ENVRC_V2) -> stale click
    //    MUST NOT authorize load.
    runner.state_mut().apply_host_update(
        &HostUpdate::Run(Box::new(make_asked_run(
            "run-1",
            "proj-alpha",
            "repo-a",
            ENVRC_V2,
        ))),
        10,
    );
    runner.invalidate();
    runner.settle();
    assert_no_secret_leak(&runner, SECRET_ENVRC_CANARY);
    live.lock().unwrap().activate(
        runner.state_mut(),
        stale_v1_handle,
        Source::Pointer,
    );
    let emitted = take_decide_acts(&mut runner);
    assert!(
        emitted.is_empty(),
        "changed .envrc must reject stale approval"
    );
    rejected_count += 1;

    // 2. Retry after observing ENVRC_V2 -> applies cleanly.
    let fresh_v2_handle =
        control_handle(&live, &repo_control_key("proj-alpha", "repo-a"));
    live.lock().unwrap().activate(
        runner.state_mut(),
        fresh_v2_handle,
        Source::Pointer,
    );
    assert_eq!(
        take_decide_acts(&mut runner),
        vec![("repo-a".to_owned(), true)]
    );
    decisions.insert("repo-a".to_owned(), true);
    applied_count += 1;

    // 3. Delayed response / duplicate click after decision already landed -> rejected.
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(make_catalog(&projects_v1, &decisions))),
        11,
    );
    runner.invalidate();
    runner.settle();
    live.lock().unwrap().activate(
        runner.state_mut(),
        fresh_v2_handle,
        Source::Pointer,
    );
    assert!(
        take_decide_acts(&mut runner).is_empty(),
        "duplicate/delayed click after state change must be rejected"
    );
    rejected_count += 1;

    // 4. Decline (toggle repo-a back off) -> applies cleanly.
    let decline_handle =
        control_handle(&live, &repo_control_key("proj-alpha", "repo-a"));
    live.lock().unwrap().activate(
        runner.state_mut(),
        decline_handle,
        Source::Pointer,
    );
    assert_eq!(
        take_decide_acts(&mut runner),
        vec![("repo-a".to_owned(), false)]
    );
    decisions.insert("repo-a".to_owned(), false);
    applied_count += 1;

    // 5. Repo removal invalidates previously captured handle.
    let repo_b_handle =
        control_handle(&live, &repo_control_key("proj-alpha", "repo-b"));
    projects_v1[0].repos = &[("repo-a", "api")];
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(make_catalog(&projects_v1, &decisions))),
        12,
    );
    runner.invalidate();
    runner.settle();
    live.lock().unwrap().activate(
        runner.state_mut(),
        repo_b_handle,
        Source::Pointer,
    );
    assert!(
        take_decide_acts(&mut runner).is_empty(),
        "removed repo handle must be rejected"
    );
    rejected_count += 1;

    // 6. Out-of-scope binding cannot authorize load even against a live view.
    let live_view = capture_view(&runner).expect("live view");
    assert!(
        live_view
            .bind(Action::ToggleRepo {
                project_id: "proj-beta".into(),
                repo_id: "repo-c".into(),
                load: true,
                content_digest: "any".into(),
            })
            .is_none()
    );
    rejected_count += 1;

    // 7. Mutation sensitivity: ignoring scope or shifting row index mismatches
    //    the expected repo_id.
    let mut shifted_view = live_view.clone();
    shifted_view.rows.push(RepoSetting {
        project_id: "proj-beta".into(),
        repo_id: "repo-c".into(),
        label: "worker".into(),
        enabled: false,
        content_digest: "digest-c".into(),
        revision: "rev-c".into(),
    });
    assert!(
        shifted_view
            .bind(Action::ToggleRepo {
                project_id: "proj-beta".into(),
                repo_id: "repo-c".into(),
                load: true,
                content_digest: "digest-c".into(),
            })
            .is_none(),
        "scope check must still block out-of-scope row even if injected"
    );
    assert_ne!(
        shifted_view.rows[0].repo_id, shifted_view.rows[1].repo_id,
        "shifting row index targets a different repo_id"
    );

    assert!(applied_count >= 2, "expected >=1 applied decision");
    assert!(rejected_count >= 4, "expected >=1 rejected decision");
}
