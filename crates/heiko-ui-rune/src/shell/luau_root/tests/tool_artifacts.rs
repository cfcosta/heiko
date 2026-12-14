use std::sync::Arc;

use heiko_agent::{event::StopReason, tool::RunId};
use heiko_ui_client::tool_artifacts::{
    Action,
    ArtifactKind,
    EditTool,
    OWNER,
    PreviewEncoding,
    diff_slot,
    image_slot,
};
use heiko_ui_plugin::{CallData, CallResult, PluginValue, UiEvent, UiState};
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    view::{Item, RunStatus, RunView, ToolCard, ToolState},
    workspace::WorkspaceEvent,
};
use serde_json::{Value, json};

use super::*;
use crate::shell::luau_root::tool_artifacts::ToolArtifacts;

const TOOL_ARTIFACTS_ROOT: &str = r#"
local ui = require("heiko").ui
local tool_artifacts = require("tool-artifacts")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.tool_artifacts then
        return tool_artifacts.render(window.tool_artifacts, nav, children)
    end
    return ui.stack({ body })
end }
"#;

const ART_TEXT_ID: &str = "0199b283-f06a-722b-8c75-476700ee3488";
const ART_IMAGE_ID: &str = "0199b283-f06a-722b-8c75-476700ee3489";
const ART_UNAVAIL_ID: &str = "0199b283-f06a-722b-8c75-476700ee3490";
const ART_OTHER_RUN_ID: &str = "0199b283-f06a-722b-8c75-476700ee3491";

const DIGEST_TEXT: &str =
    "aabbccdd11223344556677889900aabbccddeeff00112233445566778899aabb";
const DIGEST_IMAGE: &str =
    "11223344556677889900aabbccddeeff00112233445566778899aabbccddeeff";
const DIGEST_UNAVAIL: &str =
    "556677889900aabbccddeeff00112233445566778899aabbccddeeff11223344";

/// Valid 1x1 PNG encoded in standard base64 for native image slot decoding.
const PNG_1X1_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

const DIFF_ROOT_A: &str = "@@ -1,2 +1,3 @@\n fn root_a() {\n-    old_a();\n+    new_a();\n+    extra_a();\n }\n";
const DIFF_ROOT_B: &str =
    "@@ -0,0 +1,2 @@\n+fn root_b() {\n+    created_b();\n+}\n";

fn install_tool_artifacts_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), TOOL_ARTIFACTS_ROOT.into()),
                (
                    "tool-artifacts".into(),
                    include_str!(
                        "../../../../../../client/default/src/tool-artifacts.luau"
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

fn tool_acts(events: &[WorkspaceEvent]) -> Vec<Value> {
    events
        .iter()
        .filter_map(|ev| match ev {
            WorkspaceEvent::PluginAct { plugin, action, .. }
                if plugin == OWNER =>
            {
                Some(action.clone())
            }
            _ => None,
        })
        .collect()
}

fn edit_tool_card(
    call_id: &str,
    tool: &str,
    root: &str,
    path: &str,
    diff: &str,
    created: bool,
) -> ToolCard {
    ToolCard {
        call_id: call_id.into(),
        tool: tool.into(),
        summary: path.into(),
        state: ToolState::Done { summary: None },
        data: Arc::new(CallData {
            args: json!({
                "root": root,
                "path": path,
            }),
            result: Some(CallResult {
                text: "updated".into(),
                error: false,
                details: Some(json!({
                    "root": root,
                    "path": path,
                    "diff": diff,
                    "created": created,
                })),
            }),
            partial: None,
            ..CallData::default()
        }),
        dropped: None,
        cut: None,
        size: diff.len(),
        anchors: Vec::new(),
    }
}

fn make_run_with_edits(id: &str) -> RunView {
    let mut run =
        RunView::new(RunId(id.into()), "Edit two roots", "coder", "model");
    run.status = RunStatus::Finished(StopReason::Stop);
    run.items.push(Item::Tool(Box::new(edit_tool_card(
        "call-edit-a",
        "edit",
        "root-alpha",
        "src/lib.rs",
        DIFF_ROOT_A,
        false,
    ))));
    run.items.push(Item::Tool(Box::new(edit_tool_card(
        "call-write-b",
        "write",
        "root-beta",
        "src/lib.rs",
        DIFF_ROOT_B,
        true,
    ))));
    run
}

fn grants_state(run_id: &str, include_text: bool) -> PluginValue {
    let mut grants = serde_json::Map::new();
    if include_text {
        grants.insert(
            ART_TEXT_ID.into(),
            json!({
                "artifact": {
                    "id": ART_TEXT_ID,
                    "digest": DIGEST_TEXT,
                    "size_bytes": 2048,
                },
                "owner_run_id": run_id,
                "source": "/nix/store/0123456789abcdef0123456789abcdef-pkg/logs/report.log",
                "source_complete": true,
            }),
        );
    }
    grants.insert(
        ART_IMAGE_ID.into(),
        json!({
            "artifact": {
                "id": ART_IMAGE_ID,
                "digest": DIGEST_IMAGE,
                "size_bytes": 68,
            },
            "owner_run_id": run_id,
            "source": "/home/secret-user/private/captures/shot.png",
            "source_complete": true,
        }),
    );
    grants.insert(
        ART_UNAVAIL_ID.into(),
        json!({
            "artifact": {
                "id": ART_UNAVAIL_ID,
                "digest": DIGEST_UNAVAIL,
                "size_bytes": 0,
            },
            "owner_run_id": run_id,
            "source": "/tmp/host-secret/missing.bin",
            "source_complete": false,
        }),
    );
    // Cross-run grant must be filtered out by the native adapter.
    grants.insert(
        ART_OTHER_RUN_ID.into(),
        json!({
            "artifact": {
                "id": ART_OTHER_RUN_ID,
                "digest": DIGEST_TEXT,
                "size_bytes": 512,
            },
            "owner_run_id": "other-run",
            "source": "/home/secret-user/other-project/leak.txt",
            "source_complete": true,
        }),
    );
    PluginValue::from(json!({
        "grants": grants,
        "error": null,
    }))
}

fn sample_ui_state(text_error: Option<&str>) -> UiState {
    let mut ui = UiState::default();
    let text_preview = match text_error {
        Some(err) => json!({ "error": err }),
        None => json!({
            "data": "line 1: ok\nline 2: done",
            "offset": 0,
            "next_offset": 512,
        }),
    };
    ui.apply(&UiEvent {
        plugin: OWNER.into(),
        key: format!("preview/{ART_TEXT_ID}"),
        value: Some(text_preview),
    });
    ui.apply(&UiEvent {
        plugin: OWNER.into(),
        key: format!("preview/{ART_IMAGE_ID}"),
        value: Some(json!({
            "kind": "image",
            "mime": "image/png",
            "data": PNG_1X1_B64,
        })),
    });
    ui.apply(&UiEvent {
        plugin: OWNER.into(),
        key: format!("preview/{ART_UNAVAIL_ID}"),
        value: Some(json!({
            "unavailable": true,
            "error": "blob expired",
        })),
    });
    ui
}

fn apply_tools_state(
    state: &mut RuneShellState,
    run_id: &RunId,
    plugin_state: PluginValue,
) {
    state.update_workspace(|ws| {
        if let Some(run) = ws.synced.runs.iter_mut().find(|r| &r.id == run_id) {
            run.plugin_states.insert(OWNER.into(), plugin_state);
        }
        ((), Vec::new())
    });
}

#[test]
fn client_tool_artifacts_edits_images_unavailable_and_layout_switches() {
    let run_id = RunId("run-artifacts".into());
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_tool_artifacts_root(&mut state);

    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_run_with_edits("run-artifacts"))),
        1,
    );
    apply_tools_state(&mut state, &run_id, grants_state("run-artifacts", true));
    state.apply_host_update(&HostUpdate::UiState(sample_ui_state(None)), 3);
    state.navigate_workspace(Route::Run(run_id.clone()));

    let mut runner = RuneScreenRunner::new(state, (1280.0, 860.0));
    runner.settle();

    assert!(has_key(&runner, "luau-window-root"));
    assert!(!has_key(&runner, "legacy-root-body"));

    // Verify captured projection: active owner, distinct resource IDs, compact
    // text, and zero leaked host/store paths or raw image payloads.
    let captured = runner
        .state()
        .with_workspace(|ws| ToolArtifacts::capture(runner.state(), ws))
        .expect("tool_artifacts projection");
    assert_eq!(captured.view.owner, OWNER);
    assert_eq!(captured.view.edits.len(), 2);
    assert_eq!(captured.view.edits[0].tool, EditTool::Edit);
    assert_eq!(captured.view.edits[0].root_label, "root-alpha");
    assert_eq!(captured.view.edits[0].display_path, "src/lib.rs");
    assert_eq!(
        captured.view.edits[0].diff_slot.as_deref(),
        Some(diff_slot("call-edit-a").as_str())
    );
    assert_eq!(captured.view.edits[1].tool, EditTool::Write);
    assert_eq!(captured.view.edits[1].root_label, "root-beta");
    assert_eq!(captured.view.edits[1].display_path, "src/lib.rs");
    assert_ne!(
        captured.view.edits[0].resource_id,
        captured.view.edits[1].resource_id
    );

    // Cross-run grant must be excluded -> only 3 artifacts belong to this run.
    assert_eq!(captured.view.artifact_count, 3);
    assert_eq!(captured.view.artifacts.len(), 3);
    assert_eq!(
        captured
            .view
            .artifacts
            .iter()
            .find(|r| r.artifact_id == ART_IMAGE_ID)
            .and_then(|r| r.image_slot.as_deref()),
        Some(image_slot(ART_IMAGE_ID).as_str())
    );

    let serialized = serde_json::to_string(&captured.view).unwrap();
    assert!(!serialized.contains("/nix/store/"));
    assert!(!serialized.contains("/home/secret-user/"));
    assert!(!serialized.contains("/tmp/host-secret/"));
    assert!(!serialized.contains(DIGEST_TEXT));
    assert!(!serialized.contains(DIGEST_IMAGE));
    assert!(!serialized.contains(PNG_1X1_B64));
    assert!(!serialized.contains(ART_OTHER_RUN_ID));
    assert!(!serialized.contains("new_a()"));

    // Native diff slots and native image slot are mounted in Rune.
    assert!(has_key(&runner, "tool-edit-diff-call-edit-a"));
    assert!(has_key(&runner, "tool-edit-diff-call-write-b"));
    assert!(has_key(
        &runner,
        &format!("tool-artifact-image-{ART_IMAGE_ID}")
    ));
    assert!(has_text(&runner, "Artifacts · 3"));
    assert!(has_text(&runner, "report.log"));
    assert!(has_text(&runner, "shot.png"));
    assert!(has_text(&runner, "Artifact unavailable: blob expired"));

    // Unavailable artifact does not expose Preview or Open buttons.
    assert!(!has_key(
        &runner,
        &format!("tool-artifact-preview-{ART_UNAVAIL_ID}")
    ));
    assert!(!has_key(
        &runner,
        &format!("tool-artifact-open-{ART_UNAVAIL_ID}")
    ));

    // Select the image artifact and verify selection persists across desktop -> phone -> desktop.
    click_control(&mut runner, &format!("tool-artifact-select-{ART_IMAGE_ID}"));
    runner.settle();
    assert!(tool_acts(&runner.state_mut().take_workspace_events()).is_empty());

    let selected_desktop = runner
        .state()
        .with_workspace(|ws| ToolArtifacts::capture(runner.state(), ws))
        .unwrap();
    assert_eq!(
        selected_desktop.view.selected_artifact.as_deref(),
        Some(ART_IMAGE_ID)
    );

    runner.resize(390.0, 844.0);
    runner.settle();
    assert!(has_key(&runner, "tool-edit-diff-call-edit-a"));
    assert!(has_key(
        &runner,
        &format!("tool-artifact-image-{ART_IMAGE_ID}")
    ));
    let selected_phone = runner
        .state()
        .with_workspace(|ws| ToolArtifacts::capture(runner.state(), ws))
        .unwrap();
    assert_eq!(
        selected_phone.view.selected_artifact.as_deref(),
        Some(ART_IMAGE_ID)
    );

    runner.resize(1280.0, 860.0);
    runner.settle();

    // Click Preview (utf8) on text artifact -> exact heiko-tools Action::Read.
    click_control(&mut runner, &format!("tool-artifact-preview-{ART_TEXT_ID}"));
    let preview_acts = tool_acts(&runner.state_mut().take_workspace_events());
    assert_eq!(
        preview_acts,
        vec![json!({
            "action": "read",
            "run": "run-artifacts",
            "id": ART_TEXT_ID,
            "offset": 512,
            "encoding": "utf8",
        })]
    );

    // Click Open on root-beta's edit card -> exact open_resource targeting root-beta.
    click_control(&mut runner, "tool-edit-open-call-write-b");
    let open_edit_acts = tool_acts(&runner.state_mut().take_workspace_events());
    assert_eq!(
        open_edit_acts,
        vec![json!({
            "action": "open_resource",
            "run": "run-artifacts",
            "resource_id": "edit:call-write-b:root-beta:src/lib.rs",
            "call_id": "call-write-b",
            "root": "root-beta",
            "path": "src/lib.rs",
        })]
    );

    // Click Open on image artifact -> exact open_resource targeting ART_IMAGE_ID.
    click_control(&mut runner, &format!("tool-artifact-open-{ART_IMAGE_ID}"));
    let open_art_acts = tool_acts(&runner.state_mut().take_workspace_events());
    assert_eq!(
        open_art_acts,
        vec![json!({
            "action": "open_resource",
            "run": "run-artifacts",
            "resource_id": ART_IMAGE_ID,
            "artifact_id": ART_IMAGE_ID,
        })]
    );
}

#[test]
fn client_tool_artifacts_rejects_removed_stale_cross_run_leaks_and_isolates_errors()
 {
    let run_id = RunId("run-artifacts".into());
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_tool_artifacts_root(&mut state);

    state.apply_host_update(
        &HostUpdate::Run(Box::new(make_run_with_edits("run-artifacts"))),
        1,
    );
    apply_tools_state(&mut state, &run_id, grants_state("run-artifacts", true));
    state.apply_host_update(&HostUpdate::UiState(sample_ui_state(None)), 3);
    state.navigate_workspace(Route::Run(run_id.clone()));

    let mut runner = RuneScreenRunner::new(state, (1280.0, 860.0));
    runner.settle();

    // Focus/select text artifact and capture valid bindings before removal.
    click_control(&mut runner, &format!("tool-artifact-select-{ART_TEXT_ID}"));
    runner.settle();

    let before = runner
        .state()
        .with_workspace(|ws| ToolArtifacts::capture(runner.state(), ws))
        .unwrap();
    let stale_preview = before
        .view
        .bind(Action::PreviewArtifact {
            artifact_id: ART_TEXT_ID.into(),
            offset: 512,
            encoding: PreviewEncoding::Utf8,
        })
        .expect("preview binding");
    let stale_open = before
        .view
        .bind(Action::OpenResource {
            resource_id: ART_TEXT_ID.into(),
        })
        .expect("open binding");

    // 1. Per-row preview error on ART_TEXT_ID leaves ART_IMAGE_ID fully usable.
    runner.state_mut().apply_host_update(
        &HostUpdate::UiState(sample_ui_state(Some("read timed out"))),
        4,
    );
    runner.settle();
    assert!(has_text(&runner, "Artifact unavailable: read timed out"));
    click_control(&mut runner, &format!("tool-artifact-base64-{ART_IMAGE_ID}"));
    let sibling_acts = tool_acts(&runner.state_mut().take_workspace_events());
    assert_eq!(
        sibling_acts,
        vec![json!({
            "action": "read",
            "run": "run-artifacts",
            "id": ART_IMAGE_ID,
            "offset": 0,
            "encoding": "base64",
        })]
    );

    // 2. Remove ART_TEXT_ID while focused -> selection clears and stale
    //    bindings emit ZERO PluginAct events.
    apply_tools_state(
        runner.state_mut(),
        &run_id,
        grants_state("run-artifacts", false),
    );
    runner.invalidate();
    runner.settle();

    let after_remove = runner
        .state()
        .with_workspace(|ws| ToolArtifacts::capture(runner.state(), ws))
        .unwrap();
    assert_eq!(after_remove.view.artifact_count, 2);
    assert!(after_remove.view.selected_artifact.is_none());
    assert!(!after_remove.admits(&stale_preview));
    assert!(!after_remove.admits(&stale_open));

    after_remove.apply(runner.state_mut(), &stale_preview);
    let after_remove_2 = runner
        .state()
        .with_workspace(|ws| ToolArtifacts::capture(runner.state(), ws))
        .unwrap();
    // Verify unavailable row kind is strictly Unavailable and cannot bind Open.
    let unavail = after_remove_2
        .view
        .artifacts
        .iter()
        .find(|row| row.artifact_id == ART_UNAVAIL_ID)
        .expect("unavailable row present");
    assert_eq!(unavail.kind, ArtifactKind::Unavailable);
    assert!(!unavail.can_open);
    assert!(
        after_remove_2
            .view
            .bind(Action::OpenResource {
                resource_id: ART_UNAVAIL_ID.into(),
            })
            .is_none()
    );
    after_remove_2.apply(runner.state_mut(), &stale_open);
    assert!(tool_acts(&runner.state_mut().take_workspace_events()).is_empty());
}
