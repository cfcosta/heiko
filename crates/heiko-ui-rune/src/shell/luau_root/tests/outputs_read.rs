use heiko_agent::tool::RunId;
use heiko_crdt::ReplicaId;
use heiko_ui_client::{
    activation::{Event, Source},
    outputs_read::{MAX_OUTPUTS, MAX_PAGE_SIZE, Phase, output_key},
};
use heiko_ui_plugin::{PluginValue, ProjectId};
use heiko_ui_state::{
    catalog::{Catalog, Project},
    pairing::ClientScope,
    route::Route,
    update::HostUpdate,
    view::RunView,
};

use super::*;
use crate::shell::luau_root::outputs_read::{OutputsRead, OutputsReadState};

const OUTPUTS_ROOT: &str = r#"
local ui = require("heiko").ui
local outputs_read = require("outputs-read")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.outputs_read then
        return outputs_read.render(window.outputs_read, window, nav)
    end
    return ui.stack({ body })
end }
"#;

const BLOB_SECRET: &str = "blob-secret-id-never-expose-306";
const DIGEST_SECRET: &str = "digest-secret-never-expose-306";
const HOST_PATH_SECRET: &str = "/home/alice/private-machine/Downloads";

fn install_outputs_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), OUTPUTS_ROOT.into()),
                (
                    "outputs-read".into(),
                    include_str!(
                        "../../../../../../client/default/src/outputs-read.luau"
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

fn outputs_route(project: &str) -> Route {
    Route::Plugin {
        plugin: "heiko-outputs".into(),
        page: "outputs".into(),
        params: [("project".into(), project.into())].into(),
    }
}

fn output_entry(
    run: &str,
    path: &str,
    title: &str,
    note: Option<&str>,
    at: i64,
    version: u32,
    saved: Option<&str>,
) -> serde_json::Value {
    let mut entry = serde_json::json!({
        "run": run,
        "path": path,
        "name": path.rsplit('/').next().unwrap_or(path),
        "title": title,
        "blob": {
            "id": format!("{BLOB_SECRET}/{run}/{path}"),
            "digest": format!("{DIGEST_SECRET}:{run}:{path}"),
            "size_bytes": 4096,
        },
        "size": 4096,
        "at": at,
        "version": version,
        "state": if saved.is_some() { "saved" } else { "handed" },
    });
    if let Some(note) = note {
        entry["note"] = serde_json::json!(note);
    }
    if let Some(saved) = saved {
        entry["saved"] = serde_json::json!(saved);
    }
    entry
}

fn run_with_outputs(
    id: &str,
    project: &str,
    entries: Vec<serde_json::Value>,
) -> RunView {
    let mut run = RunView::new(RunId(id.into()), id, "coder", "model");
    run.project = ProjectId::from(project);
    run.plugin_states.insert(
        "heiko-outputs".into(),
        PluginValue::from_json(serde_json::json!({ "outputs": entries })),
    );
    run
}

fn two_project_catalog() -> Catalog {
    let mut catalog = Catalog::default();
    catalog.projects.push(Project::new("work", "Work", []));
    catalog.projects.push(Project::new("other", "Other", []));
    catalog
}

fn control_handle(live: &Mutex<Live>, key: &str) -> Handle {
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
        .unwrap_or_else(|| panic!("missing outputs control {key:?}"))
}

fn has_key(runner: &RuneScreenRunner, key: &str) -> bool {
    runner
        .elements()
        .into_iter()
        .any(|el| !el.exiting && el.key.as_deref() == Some(key))
}

fn has_text(runner: &RuneScreenRunner, needle: &str) -> bool {
    runner.elements().into_iter().any(|el| {
        !el.exiting
            && (el.text.as_deref() == Some(needle)
                || el.label.as_deref() == Some(needle))
    })
}

fn text_position(runner: &RuneScreenRunner, needle: &str) -> usize {
    runner
        .elements()
        .into_iter()
        .position(|el| {
            !el.exiting
                && (el.text.as_deref() == Some(needle)
                    || el.label.as_deref() == Some(needle))
        })
        .unwrap_or_else(|| panic!("missing text {needle:?}"))
}

fn setup_seeded_runner(width: f32) -> (RuneScreenRunner, Arc<Mutex<Live>>) {
    let mut state = RuneShellState::new_workspace(width);
    state.window_size = (width, 900.0);
    let peer = ClientScope {
        host: ReplicaId::from_bytes([30; 16]),
        pairing: "outputs-peer".into(),
    };
    state.client_scope = Some(peer.clone());
    state.use_remote_legacy_pages();
    state.set_legacy_page_connection(true);
    state.update_workspace(|ws| {
        ws.bind_client_graph_peer(Some(peer));
        ((), Vec::new())
    });
    state.apply_host_update(
        &HostUpdate::Catalog(Box::new(two_project_catalog())),
        1,
    );
    state.apply_host_update(
        &HostUpdate::Run(Box::new(run_with_outputs(
            "run-alpha",
            "work",
            vec![output_entry(
                "run-alpha",
                "reports/summary.md",
                "Summary report",
                Some("Alpha version"),
                200,
                2,
                None,
            )],
        ))),
        2,
    );
    state.apply_host_update(
        &HostUpdate::Run(Box::new(run_with_outputs(
            "run-beta",
            "work",
            vec![output_entry(
                "run-beta",
                "reports/summary.md",
                "Summary report",
                Some("Beta version"),
                100,
                1,
                Some(&format!("{HOST_PATH_SECRET}/summary.md")),
            )],
        ))),
        3,
    );
    state.apply_host_update(
        &HostUpdate::Run(Box::new(run_with_outputs(
            "run-foreign",
            "other",
            vec![output_entry(
                "run-foreign",
                "reports/summary.md",
                "Foreign secret report",
                None,
                300,
                1,
                None,
            )],
        ))),
        4,
    );
    state.select_workspace_project(&ProjectId::from("work"));
    state.navigate_workspace(outputs_route("work"));
    state.take_workspace_events();
    install_outputs_root(&mut state);
    let mut runner = RuneScreenRunner::new(state, (width, 900.0));
    runner.settle();
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("outputs root should be installed")
    };
    let live = live.clone();
    (runner, live)
}

#[test]
fn client_outputs_read_identical_names_across_runs_offline_reorder_open_second_and_back()
 {
    for width in [1440.0_f32, 390.0_f32] {
        let (mut runner, live) = setup_seeded_runner(width);
        assert!(runner.overflow_boxes().is_empty(), "width={width}");
        assert!(has_key(&runner, "luau-window-root"));
        assert!(!has_key(&runner, "legacy-root-body"));
        match runner.root() {
            Choice::Installed(id) => {
                assert_eq!(id.package.as_str(), "heiko-default-root");
                assert_eq!(id.contribution.as_str(), "window");
            }
            Choice::Bundled => panic!("expected installed default root"),
        }

        // Foreign project's output is excluded; both identical-name outputs render.
        assert!(!has_text(&runner, "Foreign secret report"));
        assert!(has_text(&runner, "Saved to ~/Downloads/summary.md"));
        assert!(!has_text(&runner, "Offline · showing cached outputs"));
        assert!(
            text_position(&runner, "Alpha version")
                < text_position(&runner, "Beta version"),
            "newest first before reorder at width={width}"
        );

        // Disconnect after read -> stale cached indicator appears.
        runner.state_mut().set_legacy_page_connection(false);
        runner.invalidate();
        runner.settle();
        assert!(runner.overflow_boxes().is_empty(), "width={width}");
        assert!(has_text(&runner, "Offline · showing cached outputs"));

        // Reorder while offline so run-beta moves ahead of run-alpha.
        runner.state_mut().apply_host_update(
            &HostUpdate::Run(Box::new(run_with_outputs(
                "run-beta",
                "work",
                vec![output_entry(
                    "run-beta",
                    "reports/summary.md",
                    "Summary report",
                    Some("Beta version"),
                    500,
                    3,
                    Some(&format!("{HOST_PATH_SECRET}/summary.md")),
                )],
            ))),
            5,
        );
        runner.invalidate();
        runner.settle();
        assert!(
            text_position(&runner, "Beta version")
                < text_position(&runner, "Alpha version"),
            "reordered offline at width={width}"
        );

        // Open the second run (run-alpha is now second in list; open run-beta by exact key).
        let open_beta =
            control_handle(&live, "output-open-run-beta:reports/summary.md");
        live.lock().unwrap().press(runner.state_mut(), open_beta);

        // Assert exact local transition, back stack, and ZERO host commands.
        let events = runner.state_mut().take_workspace_events();
        assert!(
            events.is_empty(),
            "local Open run must emit 0 host commands, got {events:?}"
        );
        let (route, back_stack) = runner.state().with_workspace(|ws| {
            (
                ws.route().clone(),
                ws.back_stack().cloned().collect::<Vec<_>>(),
            )
        });
        assert_eq!(route, Route::Run(RunId("run-beta".into())));
        assert_eq!(back_stack.last(), Some(&outputs_route("work")));

        // Navigate Back and verify route, preserved selection, and stale badge.
        runner.state_mut().update_workspace(|ws| ((), ws.go_back()));
        runner.invalidate();
        runner.settle();
        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            outputs_route("work")
        );
        assert!(has_text(&runner, "Offline · showing cached outputs"));
        assert!(
            runner.state_mut().take_workspace_events().is_empty(),
            "Back must emit 0 host commands"
        );
        let projected = runner.state().with_workspace(|ws| {
            OutputsRead::capture(
                runner.state(),
                ws,
                Some(&live.lock().unwrap().outputs_read_state),
            )
            .expect("outputs projection after back")
        });
        assert_eq!(projected.view.phase, Phase::Cached);
        assert!(projected.view.stale);
        assert_eq!(
            projected.view.selected_key.as_deref(),
            Some("run-beta:reports/summary.md")
        );
    }
}

#[test]
fn client_outputs_read_stale_click_after_project_switch_or_revoked_access_cannot_open_foreign_run()
 {
    let (mut runner, live) = setup_seeded_runner(1440.0);

    // 1. Assert zero blob IDs, digests, or host paths in serialized View or accessibility.
    let projected = runner.state().with_workspace(|ws| {
        OutputsRead::capture(runner.state(), ws, None)
            .expect("outputs projection")
    });
    let json = serde_json::to_string(&projected.view).unwrap();
    for secret in [BLOB_SECRET, DIGEST_SECRET, HOST_PATH_SECRET] {
        assert!(
            !json.contains(secret),
            "client JSON leaked {secret:?}: {json}"
        );
        let a11y = runner.accessibility_json().to_string();
        assert!(
            !a11y.contains(secret),
            "accessibility leaked {secret:?}: {a11y}"
        );
    }
    assert!(json.contains("~/Downloads/summary.md"));

    // 2. Capture handle for run-alpha, then switch active project to "other".
    let stale_open_alpha =
        control_handle(&live, "output-open-run-alpha:reports/summary.md");
    runner
        .state_mut()
        .select_workspace_project(&ProjectId::from("other"));
    runner.state_mut().take_workspace_events();

    let route_after_switch =
        runner.state().with_workspace(|ws| ws.route().clone());
    live.lock()
        .unwrap()
        .press(runner.state_mut(), stale_open_alpha);
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        route_after_switch,
        "stale click after project switch must not open run from previous project"
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // 3. Switch back to "work", settle, capture handle, then revoke access grant.
    runner
        .state_mut()
        .select_workspace_project(&ProjectId::from("work"));
    runner.state_mut().navigate_workspace(outputs_route("work"));
    runner.state_mut().take_workspace_events();
    runner.invalidate();
    runner.settle();
    let stale_revoked_open =
        control_handle(&live, "output-open-run-alpha:reports/summary.md");

    runner.state_mut().client_scope = None;
    live.lock()
        .unwrap()
        .press(runner.state_mut(), stale_revoked_open);
    assert_eq!(
        runner.state().with_workspace(|ws| ws.route().clone()),
        outputs_route("work"),
        "stale click after revoked grant must not open run"
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());

    runner.invalidate();
    runner.settle();
    assert!(has_text(
        &runner,
        "Outputs are unavailable for this project."
    ));

    // 4. Restore grant and verify double-delivery of one captured Event only transitions once.
    let peer = ClientScope {
        host: ReplicaId::from_bytes([30; 16]),
        pairing: "outputs-peer".into(),
    };
    runner.state_mut().client_scope = Some(peer);
    runner.invalidate();
    runner.settle();

    let handle =
        control_handle(&live, "output-open-run-alpha:reports/summary.md");
    let (owner, effect) = {
        let guard = live.lock().unwrap();
        let owner = guard.rendered.as_ref().unwrap().owner.clone();
        let Some(Target::Direct(effect)) =
            guard.registry.resolve(&owner, handle)
        else {
            panic!("expected direct OutputsRead effect");
        };
        (owner, effect.clone())
    };
    let event = Event::capture(handle, Source::Pointer);
    let first = live
        .lock()
        .unwrap()
        .activate_direct(&owner, &event, &effect);
    assert!(first, "first delivery of captured event should succeed");
    let second = live
        .lock()
        .unwrap()
        .activate_direct(&owner, &event, &effect);
    assert!(!second, "replaying the same captured event must be refused");
    assert!(runner.state_mut().take_workspace_events().is_empty());
}

#[test]
fn client_outputs_read_caps_at_max_outputs_and_paginates_cleanly() {
    let mut state = RuneShellState::new_workspace(1440.0);
    state.window_size = (1440.0, 900.0);
    state.apply_host_update(
        &HostUpdate::Catalog(Box::new(two_project_catalog())),
        1,
    );
    let mut entries = Vec::new();
    for i in 0..(MAX_OUTPUTS + 15) {
        entries.push(output_entry(
            "run-many",
            &format!("reports/file-{i:03}.txt"),
            &format!("File {i:03}"),
            None,
            1000 + i as i64,
            1,
            None,
        ));
    }
    state.apply_host_update(
        &HostUpdate::Run(Box::new(run_with_outputs(
            "run-many", "work", entries,
        ))),
        2,
    );
    state.select_workspace_project(&ProjectId::from("work"));
    state.navigate_workspace(outputs_route("work"));
    state.take_workspace_events();

    let mut ui_state = OutputsReadState::default();
    let page0 = state.with_workspace(|ws| {
        OutputsRead::capture(&state, ws, Some(&ui_state)).unwrap()
    });
    assert_eq!(page0.view.total, MAX_OUTPUTS);
    assert_eq!(page0.view.items.len(), MAX_PAGE_SIZE);
    assert!(page0.view.has_more);
    assert_eq!(page0.view.page, 0);

    let next = page0
        .view
        .bind(heiko_ui_client::outputs_read::Action::NextPage {
            revision: page0.view.revision.clone(),
        })
        .unwrap();
    assert!(page0.apply(&mut state, &next, &mut ui_state));
    assert_eq!(ui_state.page, 1);

    let page1 = state.with_workspace(|ws| {
        OutputsRead::capture(&state, ws, Some(&ui_state)).unwrap()
    });
    assert_eq!(page1.view.page, 1);
    assert_eq!(page1.view.items.len(), MAX_PAGE_SIZE);
    assert!(page1.view.has_more);
    assert_ne!(
        page0.view.items[0].key,
        output_key("run-many", "reports/file-000.txt")
    );
}
