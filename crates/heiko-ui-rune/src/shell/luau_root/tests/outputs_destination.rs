use heiko_agent::tool::RunId;
use heiko_crdt::ReplicaId;
use heiko_remote::Fingerprint;
use heiko_ui_client::outputs_destination::{
    Connection,
    SaveRowStatus,
    output_key,
};
use heiko_ui_plugin::{PluginValue, ProjectId};
use heiko_ui_state::{
    catalog::{Catalog, Project},
    pairing::{ClientScope, Computer, PairingUpdate},
    route::Route,
    update::HostUpdate,
    view::RunView,
    workspace::WorkspaceEvent,
};

use super::*;
use crate::shell::luau_root::outputs_destination::{
    OutputsDestination,
    finish_save,
};

const OUTPUTS_DEST_ROOT: &str = r#"
local ui = require("heiko").ui
local outputs_destination = require("outputs-destination")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.outputs_destination then
        return outputs_destination.render(window.outputs_destination, window, nav, children)
    end
    return ui.stack({ body })
end }
"#;

const SYNTHETIC_CONFIRM_ROOT: &str = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav, body)
    if window.outputs_destination then
        return ui.button(
            "Synthetic confirm",
            nav.outputs_destination({
                kind = "confirm_save",
                key = "run-alpha:reports/summary.md",
                version = 2,
                revision = window.outputs_destination.revision,
            }),
            "outputs-btn-synthetic-confirm"
        )
    end
    return ui.stack({ body })
end }
"#;

const BLOB_SECRET: &str = "blob-secret-never-expose-308";
const HOST_PATH_SECRET: &str = "/home/alice/private-desk/Downloads";

fn install_outputs_destination_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), OUTPUTS_DEST_ROOT.into()),
                (
                    "outputs-destination".into(),
                    include_str!(
                        "../../../../../../client/default/src/outputs-destination.luau"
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
            "size_bytes": 4096,
        },
        "size": 4096,
        "at": at,
        "version": version,
        "state": if saved.is_some() { "saved" } else { "handed" },
    });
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

fn catalog_with_outputs_meta(meta: Option<serde_json::Value>) -> Catalog {
    let mut catalog = Catalog::default();
    let mut work = Project::new("work", "Work", []);
    if let Some(meta) = meta {
        work.plugins
            .insert("heiko-outputs".into(), PluginValue::from_json(meta));
    }
    catalog.projects.push(work);
    catalog.projects.push(Project::new("other", "Other", []));
    catalog
}

fn paired_computer(name: &str) -> Computer {
    Computer {
        name: name.into(),
        address: "100.84.12.7:7443".parse().unwrap(),
        fingerprint: Fingerprint([8; 32]),
        via: Some("over Tailscale".into()),
    }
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
        .unwrap_or_else(|| {
            panic!("missing outputs destination control {key:?}")
        })
}

fn has_text(runner: &RuneScreenRunner, needle: &str) -> bool {
    runner.elements().into_iter().any(|el| {
        !el.exiting
            && (el.text.as_deref() == Some(needle)
                || el.label.as_deref() == Some(needle))
    })
}

fn button_by_key(
    runner: &RuneScreenRunner,
    key: &str,
) -> Option<rune::ElementInfo> {
    runner
        .elements()
        .into_iter()
        .find(|el| !el.exiting && el.key.as_deref() == Some(key))
}

fn save_plugin_events(
    events: &[WorkspaceEvent],
) -> Vec<(&str, &serde_json::Value, Option<&str>)> {
    events
        .iter()
        .filter_map(|ev| match ev {
            WorkspaceEvent::PluginAct {
                plugin,
                action,
                request,
                ..
            } if plugin == "heiko-outputs" => {
                Some((plugin.as_str(), action, request.as_deref()))
            }
            _ => None,
        })
        .collect()
}

fn setup_paired_runner(
    width: f32,
) -> (RuneScreenRunner, Arc<Mutex<Live>>, ClientScope) {
    let mut state = RuneShellState::new_workspace(width);
    state.window_size = (width, 900.0);
    let peer = ClientScope {
        host: ReplicaId::from_bytes([38; 16]),
        pairing: "outputs-phone-peer".into(),
    };
    state.client_scope = Some(peer.clone());
    state.use_remote_legacy_pages();
    state.set_legacy_page_connection(true);
    state.update_workspace(|ws| {
        ws.bind_client_graph_peer(Some(peer.clone()));
        ws.apply_pairing(PairingUpdate::Paired(paired_computer(
            "cfcosta-desk",
        )));
        ((), Vec::new())
    });
    state.apply_host_update(
        &HostUpdate::Catalog(Box::new(catalog_with_outputs_meta(None))),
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
                200,
                2,
                None,
            )],
        ))),
        2,
    );
    state.select_workspace_project(&ProjectId::from("work"));
    state.navigate_workspace(outputs_route("work"));
    state.take_workspace_events();
    install_outputs_destination_root(&mut state);
    let mut runner = RuneScreenRunner::new(state, (width, 900.0));
    runner.settle();
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("outputs destination root should be installed")
    };
    let live = live.clone();
    (runner, live, peer)
}

#[test]
fn client_outputs_destination_connected_confirm_save_and_offline_reconnected_across_desktop_and_phone()
 {
    for width in [1440.0_f32, 390.0_f32] {
        let (mut runner, live, peer) = setup_paired_runner(width);
        assert!(runner.overflow_boxes().is_empty(), "width={width}");
        assert!(has_text(
            &runner,
            "Saves to ~/Downloads on cfcosta-desk (not this phone)"
        ));
        assert!(has_text(&runner, "Save on cfcosta-desk"));

        let initial = OutputsDestination::capture(runner.state())
            .expect("outputs destination view");
        assert_eq!(initial.view.connection, Connection::Connected);
        assert_eq!(initial.view.host_id, peer.host.to_string());
        assert_eq!(initial.view.host_label, "cfcosta-desk");
        assert_eq!(
            initial.view.destination_label,
            "~/Downloads on cfcosta-desk"
        );
        assert!(!initial.view.has_confirm_slot);

        // RequestSave opens confirmation with exact operation_id and emits 0 host events.
        let save_handle =
            control_handle(&live, "outputs-save-run-alpha:reports/summary.md");
        live.lock().unwrap().press(runner.state_mut(), save_handle);
        assert!(
            save_plugin_events(&runner.state_mut().take_workspace_events())
                .is_empty(),
            "RequestSave must not dispatch before native confirmation"
        );
        runner.invalidate();
        runner.settle();
        assert!(runner.overflow_boxes().is_empty(), "width={width}");
        assert!(button_by_key(&runner, "outputs-btn-confirm-save").is_some());

        // Cancel clears pending confirmation with 0 events.
        let cancel_handle = control_handle(&live, "outputs-cancel-confirm");
        live.lock()
            .unwrap()
            .press(runner.state_mut(), cancel_handle);
        assert!(
            save_plugin_events(&runner.state_mut().take_workspace_events())
                .is_empty()
        );
        runner.invalidate();
        runner.settle();
        assert!(button_by_key(&runner, "outputs-btn-confirm-save").is_none());

        // RequestSave again -> confirm via trusted native slot -> emits exactly ONE PluginAct.
        let save_handle =
            control_handle(&live, "outputs-save-run-alpha:reports/summary.md");
        live.lock().unwrap().press(runner.state_mut(), save_handle);
        runner.invalidate();
        runner.settle();

        let pending = OutputsDestination::capture(runner.state())
            .unwrap()
            .view
            .pending_confirm
            .expect("pending confirm");
        assert_eq!(pending.host_id, peer.host.to_string());
        assert_eq!(pending.version, 2);
        assert_eq!(pending.destination_label, "~/Downloads on cfcosta-desk");

        runner.click("outputs-btn-confirm-save").unwrap();
        let events = runner.state_mut().take_workspace_events();
        let saves = save_plugin_events(&events);
        assert_eq!(saves.len(), 1, "native confirm emits exactly one save");
        let (_, action, request) = saves[0];
        assert_eq!(request, Some(pending.operation_id.as_str()));
        assert_eq!(action["action"], "save");
        assert_eq!(action["args"]["run"], "run-alpha");
        assert_eq!(action["args"]["path"], "reports/summary.md");
        assert_eq!(action["args"]["version"], 2);
        assert_eq!(action["args"]["host_id"], peer.host.to_string());
        assert_eq!(action["args"]["operation_id"], pending.operation_id);

        // Repeated tap while in-flight emits 0 additional events.
        runner.invalidate();
        runner.settle();
        assert!(has_text(&runner, "Saving to ~/Downloads on cfcosta-desk…"));
        assert!(button_by_key(&runner, "outputs-btn-confirm-save").is_none());
        assert!(
            save_plugin_events(&runner.state_mut().take_workspace_events())
                .is_empty()
        );

        // Finish save cleanly -> marks exact version saved on host.
        assert!(finish_save(
            runner.state_mut(),
            "heiko-outputs",
            &pending.operation_id,
            None,
        ));
        runner.invalidate();
        runner.settle();
        assert!(has_text(
            &runner,
            "Saved to ~/Downloads/summary.md on cfcosta-desk (v2)"
        ));

        // Disconnect -> Offline disables Save with explicit reason and 0 offline queueing.
        runner.state_mut().set_legacy_page_connection(false);
        runner.invalidate();
        runner.settle();
        assert!(runner.overflow_boxes().is_empty(), "width={width}");
        let offline_view = OutputsDestination::capture(runner.state()).unwrap();
        assert_eq!(offline_view.view.connection, Connection::Offline);
        assert!(!offline_view.view.rows[0].can_save);
        assert!(has_text(
            &runner,
            "Offline · Save unavailable — ~/Downloads on cfcosta-desk cannot be reached (not queued offline)"
        ));
        assert!(
            runner
                .state()
                .with_workspace(|ws| ws.pairing.unsent.is_empty()),
            "offline Outputs save must never queue into phone outbox"
        );

        // Reconnect -> Connected restores Save cleanly.
        runner.state_mut().set_legacy_page_connection(true);
        runner.invalidate();
        runner.settle();
        let reconnected = OutputsDestination::capture(runner.state()).unwrap();
        assert_eq!(reconnected.view.connection, Connection::Connected);
        assert!(reconnected.view.rows[0].can_save);
        assert!(has_text(&runner, "Save on cfcosta-desk"));
    }
}

#[test]
fn client_outputs_destination_rejects_stale_version_result_host_change_revoked_grant_and_maps_needs_review()
 {
    let (mut runner, live, _peer) = setup_paired_runner(390.0);

    // 1. Secret paths and blob IDs never appear in serialized View or accessibility.
    runner.state_mut().apply_host_update(
        &HostUpdate::Run(Box::new(run_with_outputs(
            "run-alpha",
            "work",
            vec![output_entry(
                "run-alpha",
                "reports/summary.md",
                "Summary report",
                200,
                1,
                Some(&format!("{HOST_PATH_SECRET}/summary.md")),
            )],
        ))),
        3,
    );
    runner.invalidate();
    runner.settle();
    let projected = OutputsDestination::capture(runner.state()).unwrap();
    let json = serde_json::to_string(&projected.view).unwrap();
    for secret in [BLOB_SECRET, HOST_PATH_SECRET] {
        assert!(!json.contains(secret), "leaked {secret:?} in {json}");
        assert!(
            !runner.accessibility_json().to_string().contains(secret),
            "leaked {secret:?} in accessibility"
        );
    }

    // 2. Start save for v1, advance visible row to v2, then deliver v1 completion:
    //    v2 MUST NOT be marked saved.
    let save_v1 =
        control_handle(&live, "outputs-save-run-alpha:reports/summary.md");
    live.lock().unwrap().press(runner.state_mut(), save_v1);
    runner.invalidate();
    runner.settle();
    let op_v1 = OutputsDestination::capture(runner.state())
        .unwrap()
        .view
        .pending_confirm
        .unwrap()
        .operation_id;
    runner.click("outputs-btn-confirm-save").unwrap();
    assert_eq!(
        save_plugin_events(&runner.state_mut().take_workspace_events()).len(),
        1
    );

    runner.state_mut().apply_host_update(
        &HostUpdate::Run(Box::new(run_with_outputs(
            "run-alpha",
            "work",
            vec![output_entry(
                "run-alpha",
                "reports/summary.md",
                "Summary report",
                300,
                2,
                None,
            )],
        ))),
        4,
    );
    assert!(finish_save(
        runner.state_mut(),
        "heiko-outputs",
        &op_v1,
        None,
    ));
    runner.invalidate();
    runner.settle();
    let after_stale = OutputsDestination::capture(runner.state()).unwrap();
    assert_eq!(after_stale.view.rows[0].version, 2);
    assert_eq!(
        after_stale.view.rows[0].status,
        SaveRowStatus::Idle,
        "stale v1 save completion must not mark v2 saved"
    );

    // 3. Ambiguous/uncertain completion maps to NeedsReview with Retry save control.
    let save_v2 =
        control_handle(&live, "outputs-save-run-alpha:reports/summary.md");
    live.lock().unwrap().press(runner.state_mut(), save_v2);
    runner.invalidate();
    runner.settle();
    let op_v2 = OutputsDestination::capture(runner.state())
        .unwrap()
        .view
        .pending_confirm
        .unwrap()
        .operation_id;
    runner.click("outputs-btn-confirm-save").unwrap();
    assert_eq!(
        save_plugin_events(&runner.state_mut().take_workspace_events()).len(),
        1
    );
    assert!(finish_save(
        runner.state_mut(),
        "heiko-outputs",
        &op_v2,
        Some("uncertain: host disconnected after write"),
    ));
    runner.invalidate();
    runner.settle();
    let needs_review = OutputsDestination::capture(runner.state()).unwrap();
    assert!(matches!(
        &needs_review.view.rows[0].status,
        SaveRowStatus::NeedsReview { operation_id, .. } if operation_id == &op_v2
    ));
    assert!(has_text(&runner, "Retry save on cfcosta-desk"));

    // 4. Open pending confirm, then switch paired host -> clicking stale confirm slot emits 0 events.
    let retry_handle =
        control_handle(&live, "outputs-retry-run-alpha:reports/summary.md");
    live.lock().unwrap().press(runner.state_mut(), retry_handle);
    runner.invalidate();
    runner.settle();
    assert!(button_by_key(&runner, "outputs-btn-confirm-save").is_some());

    let new_peer = ClientScope {
        host: ReplicaId::from_bytes([99; 16]),
        pairing: "other-host-peer".into(),
    };
    runner.state_mut().client_scope = Some(new_peer.clone());
    runner.state_mut().update_workspace(|ws| {
        ws.bind_client_graph_peer(Some(new_peer));
        ws.apply_pairing(PairingUpdate::Paired(paired_computer("other-mac")));
        ((), Vec::new())
    });
    // Click stale native button after host change -> invalidated / refused with 0 saves.
    let _ = runner.click("outputs-btn-confirm-save");
    assert!(
        save_plugin_events(&runner.state_mut().take_workspace_events())
            .is_empty(),
        "host change must invalidate pending confirm and emit 0 saves"
    );

    // 5. Revoked file grant -> Connection::Denied and Save disabled.
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(catalog_with_outputs_meta(Some(
            serde_json::json!({ "file_grant": false }),
        )))),
        5,
    );
    runner.invalidate();
    runner.settle();
    let denied = OutputsDestination::capture(runner.state()).unwrap();
    assert_eq!(denied.view.connection, Connection::Denied);
    assert!(!denied.view.rows[0].can_save);
    assert!(has_text(
        &runner,
        "Save unavailable — access to ~/Downloads on other-mac is denied"
    ));

    // 6. Untrusted Luau root attempting synthetic confirm_save is rejected.
    let mut synth_state = RuneShellState::new_workspace(390.0);
    synth_state.apply_host_update(
        &HostUpdate::Catalog(Box::new(catalog_with_outputs_meta(None))),
        1,
    );
    synth_state.apply_host_update(
        &HostUpdate::Run(Box::new(run_with_outputs(
            "run-alpha",
            "work",
            vec![output_entry(
                "run-alpha",
                "reports/summary.md",
                "Summary report",
                200,
                2,
                None,
            )],
        ))),
        2,
    );
    synth_state.select_workspace_project(&ProjectId::from("work"));
    synth_state.navigate_workspace(outputs_route("work"));
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-synthetic-outputs"),
            [("client".into(), SYNTHETIC_CONFIRM_ROOT.into())].into(),
        ),
        "client".into(),
    )
    .unwrap();
    assert!(
        synth_state.install_local_root(root).is_err(),
        "synthetic confirm_save action must be refused by the client root"
    );
    assert!(
        save_plugin_events(&synth_state.take_workspace_events()).is_empty()
    );
    assert_eq!(
        output_key("run-alpha", "reports/summary.md"),
        "run-alpha:reports/summary.md"
    );
}
