use std::sync::{Arc, Mutex};

use heiko_agent::tool::RunId;
use heiko_ui_client::vcs_cards::{OWNER, file_id, pick_key};
use heiko_ui_plugin::{CallData, CallResult, tree::open_key};
use heiko_ui_state::{
    route::Route,
    view::{Item, RunView, ToolCard, ToolState},
    workspace::WorkspaceEvent,
};
use serde_json::{Value, json};

use super::{harness::*, *};

const VCS_CARDS_ROOT: &str = r#"
local ui = require("heiko").ui
local vcs_cards = require("vcs-cards")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.vcs_cards then
        local content = vcs_cards.render(window.vcs_cards, window, nav, children)
        if window.viewport.width < 720 then
            return ui.stack({ ui.text("Run"), content })
        end
        return ui.split(ui.text("Run"), content, 240)
    end
    return ui.stack({})
end }
"#;

fn change_info(
    change_id: &str,
    description: &str,
    working_copy: bool,
) -> Value {
    json!({
        "change_id": change_id,
        "commit_id": format!("{change_id}-commit"),
        "description": description,
        "empty": false,
        "conflict": false,
        "immutable": false,
        "working_copy": working_copy,
        "divergent": false,
        "bookmarks": [],
    })
}

fn vcs_diff_card(
    call_id: &str,
    change_id: &str,
    path: &str,
    added_line: &str,
) -> ToolCard {
    let diff = format!(
        "diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -1,1 +1,2 @@\n keep\n+{added_line}\n"
    );
    ToolCard {
        call_id: call_id.into(),
        tool: "vcs_diff".into(),
        summary: path.into(),
        state: ToolState::Done { summary: None },
        data: Arc::new(CallData {
            args: json!({}),
            result: Some(CallResult {
                text: diff.clone(),
                details: Some(json!({
                    "change": change_info(change_id, "feat(vcs): update lib", false),
                    "files": [{ "path": path, "kind": "modified" }],
                    "diff": diff,
                    "truncated": false,
                })),
                error: false,
            }),
            ..CallData::default()
        }),
        dropped: None,
        cut: None,
        size: 128,
        anchors: Vec::new(),
    }
}

fn vcs_log_card(call_id: &str, changes: Vec<Value>) -> ToolCard {
    ToolCard {
        call_id: call_id.into(),
        tool: "vcs_log".into(),
        summary: String::new(),
        state: ToolState::Done { summary: None },
        data: Arc::new(CallData {
            args: json!({}),
            result: Some(CallResult {
                text: "log".into(),
                details: Some(json!({
                    "changes": changes,
                    "more": false,
                })),
                error: false,
            }),
            ..CallData::default()
        }),
        dropped: None,
        cut: None,
        size: 128,
        anchors: Vec::new(),
    }
}

fn malformed_vcs_card(call_id: &str) -> ToolCard {
    ToolCard {
        call_id: call_id.into(),
        tool: "vcs_diff".into(),
        summary: "broken".into(),
        state: ToolState::Done { summary: None },
        data: Arc::new(CallData {
            args: json!({}),
            result: Some(CallResult {
                text: "corrupt".into(),
                details: Some(json!({ "unexpected": 42 })),
                error: false,
            }),
            ..CallData::default()
        }),
        dropped: None,
        cut: None,
        size: 32,
        anchors: Vec::new(),
    }
}

fn setup_runner(
    width: f32,
    run: RunView,
) -> (RuneScreenRunner, Arc<Mutex<Live>>) {
    let run_id = run.id.clone();
    let mut state = workspace(width);
    state.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
    state.navigate_workspace(Route::Run(run_id));
    install_default_root_with(&mut state, VCS_CARDS_ROOT, &["vcs-cards"]);
    state.take_workspace_events();

    let mut runner = RuneScreenRunner::new(state, (width, 844.0));
    runner.settle();
    let live = live_root(&runner);
    (runner, live)
}

#[test]
fn client_vcs_cards_isolates_duplicate_paths_picks_full_ids_and_survives_reorder_and_resize()
 {
    let id_a = "kmpqrstu00000000000000000000000a";
    let id_b = "kmpqrstu00000000000000000000000b";
    let mut run =
        RunView::new(RunId("run-vcs".into()), "VCS Run", "coder", "model")
            .in_project("work", "work");
    run.items = vec![
        Item::Tool(Box::new(vcs_diff_card(
            "call-diff-1",
            id_a,
            "src/lib.rs",
            "call-one-hunk-marker",
        ))),
        Item::Tool(Box::new(vcs_diff_card(
            "call-diff-2",
            id_b,
            "src/lib.rs",
            "call-two-hunk-marker",
        ))),
        Item::Tool(Box::new(vcs_log_card(
            "call-log-1",
            vec![
                change_info(id_a, "feat(vcs): first shared prefix", true),
                change_info(id_b, "feat(vcs): second shared prefix", false),
            ],
        ))),
        Item::Tool(Box::new(malformed_vcs_card("call-bad"))),
    ];

    let (mut runner, _live) = setup_runner(1200.0, run.clone());

    // Active owner is heiko-default-root/window, zero legacy fallback, zero events on render.
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert_luau_owner(&runner, DEFAULT_ROOT_PACKAGE);
    assert!(has_text_substr(&runner, "Malformed vcs_diff details."));

    // Expand src/lib.rs in call-diff-1 only; call-diff-2 remains collapsed.
    let fid1 = file_id("run-vcs", "call-diff-1", "src/lib.rs");
    click_control(&mut runner, &format!("vcs-file-{fid1}"));
    runner.settle();

    let events = runner.state_mut().take_workspace_events();
    assert_eq!(events.len(), 1);
    match &events[0] {
        WorkspaceEvent::Ui { event, .. } => {
            assert_eq!(event.plugin, OWNER);
            assert_eq!(event.key, open_key(&fid1));
            assert_eq!(event.value, Some(Value::Bool(true)));
        }
        other => panic!("expected WorkspaceEvent::Ui only, got {other:?}"),
    }
    assert!(has_text_substr(&runner, "call-one-hunk-marker"));
    assert!(!has_text_substr(&runner, "call-two-hunk-marker"));

    // Pick the second revision sharing the same 8-char prefix (`kmpqrstu`).
    click_control(&mut runner, &format!("vcs-change-call-log-1-{id_b}"));
    runner.settle();

    let pick_events = runner.state_mut().take_workspace_events();
    assert_eq!(pick_events.len(), 1);
    match &pick_events[0] {
        WorkspaceEvent::Ui { event, .. } => {
            assert_eq!(event.plugin, OWNER);
            assert_eq!(event.key, pick_key("run-vcs", "call-log-1"));
            assert_eq!(event.value, Some(Value::String(id_b.into())));
        }
        other => panic!("expected WorkspaceEvent::Ui only, got {other:?}"),
    }
    assert!(has_text_substr(&runner, &format!("change {id_b}")));

    // Reorder log rows and resize desktop -> phone: selection & expanded hunk survive.
    let mut reordered = run.clone();
    reordered.items[2] = Item::Tool(Box::new(vcs_log_card(
        "call-log-1",
        vec![
            change_info(id_b, "feat(vcs): second shared prefix", false),
            change_info(id_a, "feat(vcs): first shared prefix", true),
        ],
    )));
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(reordered)), 2);
    runner.invalidate();
    runner.resize(390.0, 844.0);
    runner.settle();

    assert!(has_text_substr(&runner, "call-one-hunk-marker"));
    assert!(!has_text_substr(&runner, "call-two-hunk-marker"));
    assert!(has_text_substr(&runner, &format!("change {id_b}")));
    assert!(runner.state_mut().take_workspace_events().is_empty());
}

#[test]
fn client_vcs_cards_rejects_stale_replaced_change_and_wrong_file_diff() {
    let id_a = "kmpqrstu00000000000000000000000a";
    let id_c = "zzzzzzzz00000000000000000000000c";
    let mut run =
        RunView::new(RunId("run-stale".into()), "Stale Run", "coder", "model")
            .in_project("work", "work");
    run.items = vec![
        Item::Tool(Box::new(vcs_diff_card(
            "call-diff-1",
            id_a,
            "src/a.rs",
            "file-a-hunk",
        ))),
        Item::Tool(Box::new(vcs_log_card(
            "call-log-1",
            vec![change_info(id_a, "original change", false)],
        ))),
    ];

    let (mut runner, live) = setup_runner(1200.0, run.clone());

    // Capture handle to original change before it is replaced.
    let stale_change_handle =
        control_handle(&live, &format!("vcs-change-call-log-1-{id_a}"));

    // Replace the change in the log card and replace the file in the diff card.
    let mut updated = run.clone();
    updated.items = vec![
        Item::Tool(Box::new(vcs_diff_card(
            "call-diff-1",
            id_c,
            "src/b.rs",
            "file-b-hunk",
        ))),
        Item::Tool(Box::new(vcs_log_card(
            "call-log-1",
            vec![change_info(id_c, "replacement change", false)],
        ))),
    ];
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(updated)), 2);
    runner.invalidate();
    runner.settle();

    // Pressing the stale handle emits zero events and does not transfer selection.
    live.lock()
        .unwrap()
        .press(runner.state_mut(), stale_change_handle);
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert!(!has_text_substr(&runner, &format!("change {id_c}")));
    assert!(!has_text_substr(&runner, "file-a-hunk"));
}
