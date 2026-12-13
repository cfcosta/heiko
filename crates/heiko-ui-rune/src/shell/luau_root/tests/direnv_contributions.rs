use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_client::direnv_contributions::{Action, BannerState};
use heiko_ui_plugin::{PluginValue, ProjectId};
use heiko_ui_state::{
    catalog::{Catalog, Project},
    route::Route,
    update::HostUpdate,
    view::{RunStatus, RunView},
    workspace::WorkspaceEvent,
};
use serde_json::{Value, json};

use super::*;
use crate::{
    ShellAction,
    shell::luau_root::direnv_contributions::{
        DirenvContributions,
        envrc_content_digest,
        submit_reviewed_decision,
    },
};

const DIRENV_ROOT: &str = r#"
local ui = require("heiko").ui
local direnv = require("direnv-contributions")
return ui.root { id = "window", render = function(window, nav, body, children)
    local items = {}
    if window.direnv_contributions then
        local piece = direnv.render(window.direnv_contributions, nav, children)
        if piece then
            table.insert(items, piece)
        end
    end
    if #items > 0 then
        return ui.stack(items)
    end
    return ui.stack({ body })
end }
"#;

const ENVRC_APP_V1: &str = "export API_TOKEN=inert-secret-v1\nuse flake\n";
const ENVRC_APP_V2: &str =
    "export API_TOKEN=inert-secret-v2\necho mutated-envrc\n";
const ENVRC_SITE: &str = "export SITE_KEY=inert-site-secret\n";

fn install_direnv_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), DIRENV_ROOT.into()),
                (
                    "direnv-contributions".into(),
                    include_str!(
                        "../../../../../../client/default/src/direnv-contributions.luau"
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

fn has_text(runner: &RuneScreenRunner, needle: &str) -> bool {
    runner.elements().into_iter().any(|el| {
        !el.exiting
            && (el.text.as_deref() == Some(needle)
                || el.label.as_deref() == Some(needle))
    })
}

fn client_control_id(runner: &RuneScreenRunner, key: &str) -> Option<String> {
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        return None;
    };
    let live = live.lock().unwrap();
    let rendered = live.rendered.as_ref()?;
    let local = LocalControl {
        entity: None,
        key: NodeKey(key.to_owned()),
    };
    let _handle = live.registry.handle(rendered.mount, &local)?;
    let control_key = live.registry.control_key(rendered.mount, &local)?;
    Some(control_id(&control_key))
}

fn has_key(runner: &RuneScreenRunner, key: &str) -> bool {
    let client_key = client_control_id(runner, key);
    runner.elements().into_iter().any(|el| {
        !el.exiting
            && (el.key.as_deref() == Some(key)
                || (client_key.is_some() && el.key == client_key))
    })
}

fn click_control(runner: &mut RuneScreenRunner, key: &str) {
    let client_key = client_control_id(runner, key)
        .unwrap_or_else(|| panic!("missing client control {key:?}"));
    runner.click(&client_key).unwrap();
}

fn direnv_acts(events: &[WorkspaceEvent]) -> Vec<Value> {
    events
        .iter()
        .filter_map(|ev| match ev {
            WorkspaceEvent::PluginAct { plugin, action, .. }
                if plugin == "heiko-direnv" =>
            {
                Some(action.clone())
            }
            _ => None,
        })
        .collect()
}

fn make_catalog(repo_settings: &[(&str, bool)]) -> Catalog {
    let mut proj_a_plugins = BTreeMap::new();
    proj_a_plugins.insert(
        "heiko-direnv".into(),
        PluginValue::from_json(json!({
            "envrc": ["app", "site"],
            "direnv": true,
        })),
    );
    let mut proj_b_plugins = BTreeMap::new();
    proj_b_plugins.insert(
        "heiko-direnv".into(),
        PluginValue::from_json(json!({
            "envrc": ["ops"],
            "direnv": true,
        })),
    );
    let repos_map: BTreeMap<String, bool> = repo_settings
        .iter()
        .map(|(repo, on)| ((*repo).to_owned(), *on))
        .collect();
    let mut plugin_settings = BTreeMap::new();
    plugin_settings.insert(
        "heiko-direnv".into(),
        PluginValue::from_json(json!({ "repos": repos_map })),
    );
    Catalog {
        projects: vec![
            Project {
                id: ProjectId("proj-a".into()),
                name: "Project A".into(),
                repos: Vec::new(),
                plugins: proj_a_plugins,
                hidden: false,
            },
            Project {
                id: ProjectId("proj-b".into()),
                name: "Project B".into(),
                repos: Vec::new(),
                plugins: proj_b_plugins,
                hidden: false,
            },
        ],
        plugin_settings,
        ..Catalog::default()
    }
}

fn make_live_run(id: &str, project: &str) -> RunView {
    let mut run = RunView::new(RunId(id.into()), id, "coder", "model");
    run.project = ProjectId(project.into());
    run.status = RunStatus::Running;
    run
}

fn set_direnv_record(state: &mut RuneShellState, run_id: &str, record: Value) {
    state.update_workspace(|ws| {
        if let Some(run) = ws
            .synced
            .runs
            .iter_mut()
            .find(|r| r.id.0.as_ref() == run_id)
        {
            run.plugin_states.insert(
                "heiko-direnv".into(),
                PluginValue::from_json(json!({ "now": record })),
            );
        }
        ((), Vec::new())
    });
}

#[test]
fn client_direnv_contributions_composer_inbox_convergence_decline_reload_and_menu_toggle()
 {
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_direnv_root(&mut state);

    state.apply_host_update(&HostUpdate::catalog(make_catalog(&[])), 1);
    state.apply(ShellAction::SelectProject("proj-a".into()));

    // Seed two live runs asking about the same repo ("app"): inbox must dedupe
    // to the minimum run_id ("run-1").
    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_live_run("run-2", "proj-a"))),
        2,
    );
    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_live_run("run-1", "proj-a"))),
        3,
    );
    let asked_app = json!({
        "kind": "asked",
        "repo": "app",
        "envrc": ENVRC_APP_V1,
    });
    set_direnv_record(&mut state, "run-2", asked_app.clone());
    set_direnv_record(&mut state, "run-1", asked_app);
    state.navigate_workspace(Route::Run(RunId("run-1".into())));

    let mut runner = RuneScreenRunner::new(state, (1280.0, 860.0));
    runner.settle();

    assert!(has_key(&runner, "luau-window-root"));
    assert!(!has_key(&runner, "legacy-root-body"));
    assert!(has_key(&runner, "direnv-review-slot"));
    assert!(has_key(&runner, "direnv-review-load"));
    assert!(has_key(&runner, "direnv-review-decline"));

    // Verify Composer + Inbox share the exact pending decision (deduped to run-1)
    // and untrusted snapshot contains ZERO raw `.envrc` text or env values.
    let captured =
        DirenvContributions::capture(runner.state()).expect("direnv view");
    let composer = captured.view.composer_pending.as_ref().unwrap();
    assert_eq!(composer.project_id, "proj-a");
    assert_eq!(composer.repo, "app");
    assert_eq!(composer.run_id, "run-1");
    assert_eq!(composer.inbox_item_id, "envrc:app");
    assert_eq!(captured.view.inbox_pending.len(), 1);
    assert_eq!(captured.view.inbox_pending[0].run_id, "run-1");
    assert_eq!(captured.view.inbox_pending[0].repo, "app");
    assert!(captured.view.has_review_slot);

    let view_json = serde_json::to_string(&captured.view).unwrap();
    assert!(!view_json.contains("inert-secret-v1"));
    assert!(!view_json.contains("use flake"));
    assert!(!view_json.contains("API_TOKEN"));

    // Accept via trusted REVIEW_SLOT -> single Decide(app, true), both Composer
    // and Inbox converge immediately.
    runner.click("direnv-review-load").unwrap();
    let acts = direnv_acts(&runner.state_mut().take_workspace_events());
    assert_eq!(
        acts,
        vec![json!({ "act": "decide", "repo": "app", "load": true })]
    );
    runner.settle();

    let after_accept =
        DirenvContributions::capture(runner.state()).expect("menu still live");
    assert!(after_accept.view.composer_pending.is_none());
    assert!(after_accept.view.inbox_pending.is_empty());
    assert!(!after_accept.view.has_review_slot);
    assert!(!has_key(&runner, "direnv-review-load"));

    // Host updates settings + run record to Loading.
    runner.state_mut().apply_host_update(
        &HostUpdate::catalog(make_catalog(&[("app", true)])),
        6,
    );
    set_direnv_record(
        runner.state_mut(),
        "run-1",
        json!({ "kind": "loading", "since": 1_700_000_000_000u64 }),
    );
    runner.settle();
    let loading = DirenvContributions::capture(runner.state()).unwrap();
    assert_eq!(
        loading.view.banner,
        BannerState::Loading {
            run_id: "run-1".into(),
            since_ms: 1_700_000_000_000,
        }
    );
    assert!(has_text(&runner, "Loading .envrc"));

    // Decline on another repo ("site") via REVIEW_SLOT -> single Decide(site, false).
    set_direnv_record(
        runner.state_mut(),
        "run-2",
        json!({ "kind": "asked", "repo": "site", "envrc": ENVRC_SITE }),
    );
    runner.settle();
    click_control(&mut runner, "direnv-inbox-review-site");
    runner.settle();
    assert!(has_key(&runner, "direnv-review-decline"));
    runner.click("direnv-review-decline").unwrap();
    let decline_acts = direnv_acts(&runner.state_mut().take_workspace_events());
    assert_eq!(
        decline_acts,
        vec![json!({ "act": "decide", "repo": "site", "load": false })]
    );
    runner.settle();
    assert!(
        DirenvContributions::capture(runner.state())
            .unwrap()
            .view
            .inbox_pending
            .is_empty()
    );

    // Failure + Reload on run-1 -> emits single Reload(run-1).
    set_direnv_record(
        runner.state_mut(),
        "run-1",
        json!({
            "kind": "failed",
            "status": "exit 1",
            "output": "direnv: error .envrc failed",
        }),
    );
    runner.settle();
    assert!(has_text(&runner, ".envrc did not load"));
    assert!(has_text(&runner, "exit 1"));
    click_control(&mut runner, "direnv-reload");
    let reload_acts = direnv_acts(&runner.state_mut().take_workspace_events());
    assert_eq!(
        reload_acts,
        vec![json!({ "act": "reload", "run": "run-1" })]
    );

    // Menu toggle on a different project ("proj-b") -> emits single Decide(ops, true).
    runner
        .state_mut()
        .apply(ShellAction::SelectProject("proj-b".into()));
    runner.settle();
    click_control(&mut runner, "direnv-menu-toggle-ops");
    let menu_acts = direnv_acts(&runner.state_mut().take_workspace_events());
    assert_eq!(
        menu_acts,
        vec![json!({ "act": "decide", "repo": "ops", "load": true })]
    );
}

#[test]
fn client_direnv_contributions_rejects_drift_project_switch_fabricated_and_duplicate()
 {
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_direnv_root(&mut state);

    state.apply_host_update(&HostUpdate::catalog(make_catalog(&[])), 1);
    state.apply(ShellAction::SelectProject("proj-a".into()));
    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_live_run("run-1", "proj-a"))),
        2,
    );
    set_direnv_record(
        &mut state,
        "run-1",
        json!({
            "kind": "asked",
            "repo": "app",
            "envrc": ENVRC_APP_V1,
        }),
    );
    state.navigate_workspace(Route::Run(RunId("run-1".into())));

    let mut runner = RuneScreenRunner::new(state, (1280.0, 860.0));
    runner.settle();

    let v1_capture = DirenvContributions::capture(runner.state()).unwrap();
    let digest_v1 = envrc_content_digest("proj-a", "app", ENVRC_APP_V1);
    assert_eq!(
        v1_capture
            .view
            .composer_pending
            .as_ref()
            .unwrap()
            .content_digest,
        digest_v1
    );
    let stale_open_binding = v1_capture
        .view
        .bind(Action::OpenReview {
            project_id: "proj-a".into(),
            repo: "app".into(),
            content_digest: digest_v1.clone(),
        })
        .expect("v1 open binding");

    // 1. Mutate `.envrc` before approval -> stale digest MUST NOT authorize load.
    set_direnv_record(
        runner.state_mut(),
        "run-1",
        json!({
            "kind": "asked",
            "repo": "app",
            "envrc": ENVRC_APP_V2,
        }),
    );
    runner.settle();
    assert!(!submit_reviewed_decision(
        runner.state_mut(),
        "proj-a",
        "app",
        &digest_v1,
        true,
    ));
    assert!(
        direnv_acts(&runner.state_mut().take_workspace_events()).is_empty()
    );
    let v2_capture = DirenvContributions::capture(runner.state()).unwrap();
    assert!(!v2_capture.admits(&stale_open_binding));
    v2_capture.apply(runner.state_mut(), &stale_open_binding);
    assert!(
        direnv_acts(&runner.state_mut().take_workspace_events()).is_empty()
    );

    // Verify untrusted snapshot still hides mutated `.envrc` text.
    let v2_json = serde_json::to_string(&v2_capture.view).unwrap();
    assert!(!v2_json.contains("inert-secret-v2"));
    assert!(!v2_json.contains("mutated-envrc"));

    // 2. Switch project before approval -> approval for proj-a MUST NOT run.
    let digest_v2 = envrc_content_digest("proj-a", "app", ENVRC_APP_V2);
    runner
        .state_mut()
        .apply(ShellAction::SelectProject("proj-b".into()));
    runner.settle();
    assert!(!has_key(&runner, "direnv-review-slot"));
    assert!(!submit_reviewed_decision(
        runner.state_mut(),
        "proj-a",
        "app",
        &digest_v2,
        true,
    ));
    assert!(
        direnv_acts(&runner.state_mut().take_workspace_events()).is_empty()
    );

    // 3. Fabricated package decision is rejected by the contract deserializer.
    assert!(
        heiko_ui_client::decode_json::<Action>(
            r#"{"kind":"decide","repo":"app","load":true}"#,
        )
        .is_err()
    );

    // 4. Duplicate response from second surface -> first succeeds, second is
    //    ignored with zero extra PluginAct events.
    runner
        .state_mut()
        .apply(ShellAction::SelectProject("proj-a".into()));
    runner.settle();
    assert!(submit_reviewed_decision(
        runner.state_mut(),
        "proj-a",
        "app",
        &digest_v2,
        true,
    ));
    assert_eq!(
        direnv_acts(&runner.state_mut().take_workspace_events()),
        vec![json!({ "act": "decide", "repo": "app", "load": true })]
    );
    assert!(!submit_reviewed_decision(
        runner.state_mut(),
        "proj-a",
        "app",
        &digest_v2,
        true,
    ));
    assert!(
        direnv_acts(&runner.state_mut().take_workspace_events()).is_empty()
    );
}
