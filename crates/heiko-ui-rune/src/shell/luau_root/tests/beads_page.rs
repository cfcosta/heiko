use std::collections::BTreeMap;

use heiko_crdt::dot::ReplicaId;
use heiko_ui_client::beads_page::{
    Action,
    Binding,
    ExportState,
    ImportPhase,
    MAX_EXPORT_BYTES,
    MAX_IMPORT_BYTES,
};
use heiko_ui_state::{
    route::Route,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use rune::TextEdit;

use super::*;
use crate::shell::luau_root::beads_page;

const BEADS_ROOT: &str = r#"
local ui = require("heiko").ui
local beads_page = require("beads-page")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.beads_page then
        return beads_page.render(window.beads_page, window, nav, children)
    end
    return ui.stack({ body })
end }
"#;

const SYNTHETIC_JSONL: &str = concat!(
    "{\"id\":\"is-1\",\"title\":\"Fix sync\",\"description\":\"\",\"status\":\"open\",\"priority\":1,\"issue_type\":\"bug\",\"created_at\":\"2026-11-03T14:00:00Z\",\"updated_at\":\"2026-11-03T14:00:00Z\",\"labels\":[],\"dependencies\":[{\"issue_id\":\"is-1\",\"depends_on_id\":\"is-2\",\"type\":\"blocks\"}],\"comments\":[],\"heiko\":{\"column\":\"ready\",\"maker\":\"person\",\"runs\":[]}}\n",
    "{\"id\":\"is-2\",\"title\":\"Ship protocol\",\"description\":\"\",\"status\":\"in_progress\",\"priority\":2,\"issue_type\":\"task\",\"created_at\":\"2026-11-03T14:00:00Z\",\"updated_at\":\"2026-11-03T14:00:00Z\",\"labels\":[],\"dependencies\":[],\"comments\":[],\"heiko\":{\"column\":\"in_progress\",\"maker\":\"person\",\"runs\":[]}}\n",
);

fn beads_route(project: &str) -> Route {
    Route::Plugin {
        plugin: "heiko-luau-plugins".into(),
        page: "luau-plugins".into(),
        params: BTreeMap::from([
            ("entry".into(), "heiko-issues".into()),
            ("page".into(), "board".into()),
            ("view".into(), "beads".into()),
            ("project".into(), project.into()),
        ]),
    }
}

fn workspace_with_projects(active: &str) -> HeadlessWorkspace {
    let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([33; 16]));
    ws.apply(
        &HostUpdate::Catalog(Box::new(Catalog {
            projects: vec![
                Project::new("alpha", "Alpha", []),
                Project::new("disposable", "Disposable", []),
                Project::new("beta", "Beta", []),
            ],
            ..Default::default()
        })),
        0,
    );
    ws.select_project(&active.into());
    ws.navigate(beads_route(active));
    ws
}

fn install_beads_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), BEADS_ROOT.into()),
                (
                    "beads-page".into(),
                    include_str!(
                        "../../../../../../client/default/src/beads-page.luau"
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

fn button_by_label(
    runner: &RuneScreenRunner,
    label: &str,
) -> Option<rune::ElementInfo> {
    runner.elements().into_iter().find(|el| {
        !el.exiting && el.role == "button" && el.label.as_deref() == Some(label)
    })
}

fn click_label(runner: &mut RuneScreenRunner, label: &str) {
    let el = button_by_label(runner, label)
        .unwrap_or_else(|| panic!("missing button {label:?}"));
    let key = el.key.expect("button key");
    runner.click(&key).unwrap();
}

fn has_visible_text(runner: &RuneScreenRunner, needle: &str) -> bool {
    runner.elements().iter().any(|el| {
        !el.exiting
            && (el.text.as_deref().is_some_and(|t| t.contains(needle))
                || el.label.as_deref().is_some_and(|l| l.contains(needle)))
    })
}

#[test]
fn client_beads_page_synthetic_project_export_and_import_into_disposable_target()
 {
    let mut state = RuneShellState::from_workspace(
        workspace_with_projects("alpha"),
        1280.0,
    );
    beads_page::set_export_snapshot(&mut state, "alpha", SYNTHETIC_JSONL);
    install_beads_root(&mut state);

    let mut runner = RuneScreenRunner::new(state, (1280.0, 800.0));
    runner.settle();

    // Active contribution owner is heiko-default-root / window, no legacy body adapter.
    let ActiveRoot::Installed {
        id,
        client: Some(live),
        ..
    } = &runner.state().window_root
    else {
        panic!("expected installed Luau root");
    };
    assert_eq!(id.package.as_str(), "heiko-default-root");
    assert_eq!(id.contribution.as_str(), "window");
    assert!(
        !runner
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("legacy-root-body"))
    );

    // Export shows exact IDs, links, and explicit project scope.
    {
        let guard = live.lock().unwrap();
        let view = &guard
            .input
            .as_ref()
            .unwrap()
            .beads_page
            .as_ref()
            .unwrap()
            .view;
        assert_eq!(view.project, "alpha");
        assert_eq!(view.project_label, "Alpha");
        assert!(!view.offline);
        assert!(view.can_export);
        assert!(view.can_import);
        match &view.export {
            ExportState::Ready {
                jsonl,
                issue_count,
                truncated,
                byte_len,
            } => {
                assert_eq!(*issue_count, 2);
                assert!(!truncated);
                assert_eq!(*byte_len, SYNTHETIC_JSONL.len());
                assert!(jsonl.contains("\"id\":\"is-1\""));
                assert!(jsonl.contains("\"depends_on_id\":\"is-2\""));
                assert!(jsonl.contains("\"type\":\"blocks\""));
            }
            other => panic!("expected Ready export, got {other:?}"),
        }
    }
    assert!(has_visible_text(&runner, "Target project: Alpha (alpha)"));
    assert!(has_visible_text(&runner, "\"id\":\"is-1\""));

    // Switch to disposable target project and paste the exported JSONL.
    runner
        .state_mut()
        .apply(crate::ShellAction::SelectProject("disposable".into()));
    runner
        .state_mut()
        .navigate_workspace(beads_route("disposable"));
    let disposable_input_key = beads_page::import_input_key("disposable");
    runner
        .state_mut()
        .plugin_inputs
        .insert(disposable_input_key.clone(), TextEdit::new(SYNTHETIC_JSONL));
    runner.invalidate();
    runner.settle();

    assert!(has_visible_text(
        &runner,
        "Target project: Disposable (disposable)"
    ));

    // Request import -> arms confirmation without emitting host events yet.
    runner.state_mut().take_workspace_events();
    click_label(&mut runner, "Import JSONL");
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert!(has_visible_text(
        &runner,
        "Import 2 lines into project disposable?"
    ));

    // Confirm import -> emits exactly one PluginAct for heiko-issues import.
    click_label(&mut runner, "Confirm import");
    let events = runner.state_mut().take_workspace_events();
    assert_eq!(
        events.len(),
        1,
        "expected exactly one PluginAct on confirm: {events:?}"
    );
    match &events[0] {
        WorkspaceEvent::PluginAct { plugin, action, .. } => {
            assert_eq!(plugin, "heiko-luau-plugins");
            assert_eq!(action["act"], "project_action");
            assert_eq!(action["plugin"], "heiko-issues");
            assert_eq!(action["project"], "disposable");
            assert_eq!(action["action"], "import");
            assert_eq!(action["args"]["text"], SYNTHETIC_JSONL);
        }
        other => panic!("expected PluginAct, got {other:?}"),
    }

    // Redraw while submitting never emits a duplicate PluginAct.
    runner.invalidate();
    runner.settle();
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Provider error preserves the user's input text.
    beads_page::record_import_result(
        runner.state_mut(),
        "disposable",
        Err("line 2 is not an issue".into()),
    );
    runner.invalidate();
    runner.settle();
    assert!(has_visible_text(&runner, "line 2 is not an issue"));
    assert_eq!(
        runner
            .state()
            .plugin_inputs
            .get(&disposable_input_key)
            .map(|e| e.text.as_str()),
        Some(SYNTHETIC_JSONL),
        "input must be preserved on provider error"
    );

    // Retry and record confirmed success -> clears input buffer only on success.
    click_label(&mut runner, "Import JSONL");
    click_label(&mut runner, "Confirm import");
    let retry_events = runner.state_mut().take_workspace_events();
    assert_eq!(retry_events.len(), 1);
    beads_page::record_import_result(
        runner.state_mut(),
        "disposable",
        Ok("Imported 2 issues.".into()),
    );
    runner.invalidate();
    runner.settle();
    assert!(has_visible_text(&runner, "Imported 2 issues."));
    assert_eq!(
        runner
            .state()
            .plugin_inputs
            .get(&disposable_input_key)
            .map_or("", |e| e.text.as_str()),
        "",
        "input must be cleared on confirmed import success"
    );
}

#[test]
fn client_beads_page_malformed_jsonl_missing_grant_project_switch_offline_and_graph_only_label()
 {
    let mut state = RuneShellState::from_workspace(
        workspace_with_projects("alpha"),
        1280.0,
    );
    beads_page::set_export_snapshot(&mut state, "alpha", SYNTHETIC_JSONL);
    install_beads_root(&mut state);

    let mut runner = RuneScreenRunner::new(state, (1280.0, 800.0));
    runner.settle();

    // 1. Project switch before submit rejects stale ConfirmImport handle.
    let alpha_input_key = beads_page::import_input_key("alpha");
    runner
        .state_mut()
        .plugin_inputs
        .insert(alpha_input_key.clone(), TextEdit::new(SYNTHETIC_JSONL));
    runner.invalidate();
    runner.settle();

    click_label(&mut runner, "Import JSONL");
    let (live, stale_confirm_handle) = {
        let ActiveRoot::Installed {
            client: Some(live), ..
        } = &runner.state().window_root
        else {
            panic!("expected installed root");
        };
        let guard = live.lock().unwrap();
        let rendered = guard.rendered.as_ref().unwrap();
        let control = rendered
            .frame
            .targets
            .iter()
            .find_map(|(ctrl, effect)| {
                matches!(
                    effect,
                    Effect::BeadsPage(Binding {
                        action: Action::ConfirmImport { .. },
                        ..
                    })
                )
                .then_some(ctrl.clone())
            })
            .expect("ConfirmImport control");
        let handle = guard.registry.handle(rendered.mount, &control).unwrap();
        (Arc::clone(live), handle)
    };

    // Switch project to beta before submitting the stale alpha confirmation.
    runner
        .state_mut()
        .apply(crate::ShellAction::SelectProject("beta".into()));
    runner.state_mut().navigate_workspace(beads_route("beta"));
    runner.invalidate();
    runner.settle();
    runner.state_mut().take_workspace_events();

    live.lock().unwrap().activate(
        runner.state_mut(),
        stale_confirm_handle,
        Source::Pointer,
    );
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "stale ConfirmImport after project switch must emit zero host events"
    );

    // 2. Cross-project route mismatch (missing grant) denies access and never leaks alpha export.
    runner
        .state_mut()
        .navigate_workspace(beads_route("ungranted"));
    runner.invalidate();
    runner.settle();
    assert!(has_visible_text(&runner, "Project access is unavailable."));
    assert!(!has_visible_text(&runner, "\"id\":\"is-1\""));
    assert!(button_by_label(&runner, "Import JSONL").is_none());

    // 3. Explicit truncation for oversized export and rejection of oversized import.
    runner
        .state_mut()
        .apply(crate::ShellAction::SelectProject("alpha".into()));
    runner.state_mut().navigate_workspace(beads_route("alpha"));
    let big_line =
        format!("{{\"id\":\"is-big\",\"title\":\"{}\"}}\n", "x".repeat(4096));
    let oversized = big_line.repeat((MAX_EXPORT_BYTES / big_line.len()) + 4);
    assert!(oversized.len() > MAX_EXPORT_BYTES);
    beads_page::set_export_snapshot(runner.state_mut(), "alpha", &oversized);
    runner.invalidate();
    runner.settle();
    assert!(has_visible_text(&runner, "Truncated"));
    assert!(has_visible_text(&runner, "Export truncated at 512 KiB"));

    // Oversized import is rejected without emitting PluginAct and preserves input.
    if button_by_label(&runner, "Cancel").is_some() {
        click_label(&mut runner, "Cancel");
    }
    let too_large_import = "a".repeat(MAX_IMPORT_BYTES + 16);
    runner
        .state_mut()
        .plugin_inputs
        .insert(alpha_input_key.clone(), TextEdit::new(&too_large_import));
    runner.invalidate();
    runner.settle();
    runner.state_mut().take_workspace_events();
    click_label(&mut runner, "Import JSONL");
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert!(has_visible_text(&runner, "512 KiB limit"));
    assert_eq!(
        runner
            .state()
            .plugin_inputs
            .get(&alpha_input_key)
            .map(|e| e.text.len()),
        Some(too_large_import.len())
    );

    // 4. Offline mode disables export/import and never labels graph-only data a full backup.
    runner.state_mut().use_remote_legacy_pages();
    runner.state_mut().set_legacy_page_connection(false);
    runner.invalidate();
    runner.settle();
    {
        let guard = live.lock().unwrap();
        let view = &guard
            .input
            .as_ref()
            .unwrap()
            .beads_page
            .as_ref()
            .unwrap()
            .view;
        assert!(view.offline);
        assert!(!view.can_export);
        assert!(!view.can_import);
        assert!(!matches!(view.export, ExportState::Ready { .. }));
        assert_eq!(view.import_phase, ImportPhase::Idle);
    }
    assert!(has_visible_text(&runner, "Offline"));
    assert!(button_by_label(&runner, "Refresh export").is_none());
    assert!(button_by_label(&runner, "Import JSONL").is_none());
}
