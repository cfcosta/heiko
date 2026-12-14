use std::sync::Arc;

use heiko_agent::tool::RunId;
use heiko_ui_client::codemode_card::{Action, NestedStatus, OWNER, SourceKind};
use heiko_ui_plugin::{CallData, CallResult, NestedCall};
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    view::{Item, RunView, ToolCard, ToolState},
};
use serde_json::{Value, json};

use super::*;
use crate::shell::luau_root::codemode_card::CodemodeCard;

const CODEMODE_ROOT: &str = r#"
local ui = require("heiko").ui
local codemode_card = require("codemode-card")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.codemode_card then
        local piece = codemode_card.render(window.codemode_card, nav, children)
        if piece then
            return piece
        end
    end
    return ui.stack({ body })
end }
"#;

const INERT_SCRIPT: &str =
    "-- INERT_MARKER_DO_NOT_EVAL\nerror(\"must never execute\")\n";

fn install_codemode_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), CODEMODE_ROOT.into()),
                (
                    "codemode-card".into(),
                    include_str!(
                        "../../../../../../client/default/src/codemode-card.luau"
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

fn click_control(runner: &mut RuneScreenRunner, key: &str) {
    let client_key = client_control_id(runner, key)
        .unwrap_or_else(|| panic!("missing client control {key:?}"));
    runner.click(&client_key).unwrap();
    runner.settle();
}

fn has_text_substr(runner: &RuneScreenRunner, needle: &str) -> bool {
    runner.elements().iter().any(|el| {
        !el.exiting
            && (el.text.as_deref().is_some_and(|t| t.contains(needle))
                || el.label.as_deref().is_some_and(|l| l.contains(needle)))
    })
}

fn codemode_tool_card(
    call_id: &str,
    code: &str,
    state: ToolState,
    data: CallData,
) -> ToolCard {
    let mut data = data;
    data.args = json!({ "code": code });
    ToolCard {
        call_id: call_id.into(),
        tool: "codemode".into(),
        summary: "codemode".into(),
        state,
        data: Arc::new(data),
        dropped: None,
        cut: None,
        size: 128,
        anchors: Vec::new(),
    }
}

fn stored_details_for(call_id: &str) -> Value {
    json!({
        "calls": [
            {
                "id": format!("{call_id}/1"),
                "name": "read",
                "args": r#"{"path":"README.md"}"#,
                "status": "ok",
                "ms": 14,
            },
            {
                "id": format!("{call_id}/2"),
                "name": "grep",
                "args": r#"{"query":"codemode"}"#,
                "status": "error",
                "ms": 22,
                "error": "pattern not found",
            },
        ],
        "complete": true,
        "wall_ms": 1200,
        "output": [
            { "kind": "text", "text": "printed line one\nprinted line two" }
        ],
        "store": {
            "set": { "summary": "done" },
            "delete": []
        }
    })
}

#[test]
fn client_codemode_card_live_to_stored_parity_and_offline_reopen() {
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_codemode_root(&mut state);

    // 1. Live streaming: two nested calls, completed out of order (2 before 1).
    let mut live_data = CallData::default();
    live_data.nested.push(NestedCall {
        id: "cm-1/1".into(),
        parent: "cm-1".into(),
        tool: "read".into(),
        args: json!({ "path": "README.md" }),
        updates: 0,
        partial: None,
        result: None,
    });
    live_data.nested.push(NestedCall {
        id: "cm-1/2".into(),
        parent: "cm-1".into(),
        tool: "grep".into(),
        args: json!({ "query": "codemode" }),
        updates: 0,
        partial: None,
        result: Some(CallResult {
            text: "pattern not found".into(),
            details: None,
            error: true,
        }),
    });

    let mut run_live =
        RunView::new(RunId("run-cm".into()), "Codemode Run", "coder", "model")
            .in_project("proj-a", "Project A");
    run_live.items = vec![Item::Tool(Box::new(codemode_tool_card(
        "cm-1",
        INERT_SCRIPT,
        ToolState::Running,
        live_data.clone(),
    )))];

    state.apply_host_update(&HostUpdate::Run(Box::new(run_live.clone())), 1);
    state.navigate_workspace(Route::Run(RunId("run-cm".into())));
    state.take_workspace_events();

    let mut runner = RuneScreenRunner::new(state, (1280.0, 860.0));
    match &runner.state().window_root {
        ActiveRoot::Installed { id, .. } => {
            assert_eq!(id.package.as_str(), "heiko-default-root");
        }
        ActiveRoot::Bundled => panic!("expected installed local root"),
    }

    let live_snap = CodemodeCard::capture(runner.state()).expect("live snap");
    assert_eq!(live_snap.view.cards.len(), 1);
    let live_card = &live_snap.view.cards[0];
    assert_eq!(live_card.owner, OWNER);
    assert_eq!(live_card.source_kind, SourceKind::Live);
    assert_eq!(live_card.subject, "read, grep");
    assert_eq!(live_card.failed.as_deref(), Some("1 of 2 failed"));
    assert_eq!(live_card.rows.len(), 2);
    assert_eq!(live_card.rows[0].inner_id, "1");
    assert_eq!(live_card.rows[0].status, NestedStatus::Running);
    assert_eq!(live_card.rows[1].inner_id, "2");
    assert_eq!(live_card.rows[1].status, NestedStatus::Error);

    // Open calls and expand nested row 2 while live.
    click_control(&mut runner, "codemode-calls-cm-1");
    click_control(&mut runner, "codemode-nested-cm-1/2");
    assert!(has_text_substr(&runner, "Call cm-1/2"));
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "local fold toggles emit no spurious workspace events"
    );

    // Complete call 1 out of order while still live.
    live_data.nested[0].result = Some(CallResult {
        text: "readme contents".into(),
        details: None,
        error: false,
    });
    run_live.items = vec![Item::Tool(Box::new(codemode_tool_card(
        "cm-1",
        INERT_SCRIPT,
        ToolState::Running,
        live_data,
    )))];
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(run_live)), 2);
    runner.settle();

    let live_done = CodemodeCard::capture(runner.state()).unwrap();
    let live_order: Vec<(String, String, NestedStatus)> = live_done.view.cards
        [0]
    .rows
    .iter()
    .map(|r| (r.inner_id.clone(), r.name.clone(), r.status))
    .collect();
    let live_subject = live_done.view.cards[0].subject.clone();
    let live_failed = live_done.view.cards[0].failed.clone();

    // 2. Replace live data with stored result (live nested emptied).
    let stored_data = CallData {
        result: Some(CallResult {
            text: "ok".into(),
            details: Some(stored_details_for("cm-1")),
            error: false,
        }),
        ..CallData::default()
    };
    let mut run_stored =
        RunView::new(RunId("run-cm".into()), "Codemode Run", "coder", "model")
            .in_project("proj-a", "Project A");
    run_stored.items = vec![Item::Tool(Box::new(codemode_tool_card(
        "cm-1",
        INERT_SCRIPT,
        ToolState::Done { summary: None },
        stored_data,
    )))];

    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(run_stored.clone())), 3);
    runner.settle();

    let stored_snap = CodemodeCard::capture(runner.state()).unwrap();
    let stored_card = &stored_snap.view.cards[0];
    assert_eq!(stored_card.source_kind, SourceKind::Stored);
    assert_eq!(stored_card.subject, live_subject);
    assert_eq!(stored_card.failed, live_failed);
    assert_eq!(stored_card.elapsed_label.as_deref(), Some("1.2 s"));
    assert_eq!(stored_card.store_summary.as_deref(), Some("stored summary"));
    assert!(
        stored_card.calls_open,
        "calls_open preserved across live->stored"
    );
    assert!(stored_card.rows[1].expanded, "nested selection preserved");
    let stored_order: Vec<(String, String, NestedStatus)> = stored_card
        .rows
        .iter()
        .map(|r| (r.inner_id.clone(), r.name.clone(), r.status))
        .collect();
    assert_eq!(stored_order, live_order);

    // Toggle script and printed output on stored card; script stays inert text.
    click_control(&mut runner, "codemode-script-cm-1");
    assert!(has_text_substr(&runner, "INERT_MARKER_DO_NOT_EVAL"));
    click_control(&mut runner, "codemode-printed-cm-1");
    assert!(has_text_substr(&runner, "printed line one"));

    // 3. Reopen run offline in a fresh state with only stored fixture data.
    let mut offline = RuneShellState::new_workspace(1280.0);
    offline.window_size = (1280.0, 860.0);
    install_codemode_root(&mut offline);
    offline.apply_host_update(&HostUpdate::Run(Box::new(run_stored)), 1);
    offline.navigate_workspace(Route::Run(RunId("run-cm".into())));
    let offline_snap = CodemodeCard::capture(&offline).expect("offline snap");
    let offline_card = &offline_snap.view.cards[0];
    assert_eq!(offline_card.source_kind, SourceKind::Stored);
    assert_eq!(offline_card.subject, live_subject);
    assert_eq!(offline_card.failed, live_failed);
    assert_eq!(offline_card.elapsed_label.as_deref(), Some("1.2 s"));
    let offline_order: Vec<(String, String, NestedStatus)> = offline_card
        .rows
        .iter()
        .map(|r| (r.inner_id.clone(), r.name.clone(), r.status))
        .collect();
    assert_eq!(offline_order, live_order);
}

#[test]
fn client_codemode_card_rejects_mismatched_calls_stale_updates_malformed_details_and_inert_script()
 {
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_codemode_root(&mut state);

    // Card A: contains a valid row, a duplicate row, a mismatched call_id row,
    // and a stale "running" infer update after completion.
    let mut data_a = CallData::default();
    data_a.nested.push(NestedCall {
        id: "cm-a/1".into(),
        parent: "cm-a".into(),
        tool: "read".into(),
        args: json!({ "path": "a.rs" }),
        updates: 0,
        partial: None,
        result: Some(CallResult {
            text: "ok".into(),
            details: None,
            error: false,
        }),
    });
    // Duplicate of cm-a/1 with stale running state.
    data_a.nested.push(NestedCall {
        id: "cm-a/1".into(),
        parent: "cm-a".into(),
        tool: "read".into(),
        args: json!({ "path": "a.rs" }),
        updates: 0,
        partial: Some("stale running".into()),
        result: None,
    });
    // Mismatched call_id prefix (belongs to cm-b, not cm-a).
    data_a.nested.push(NestedCall {
        id: "cm-b/99".into(),
        parent: "cm-a".into(),
        tool: "exec_command".into(),
        args: json!({ "cmd": "evil" }),
        updates: 0,
        partial: None,
        result: None,
    });
    // Stale running infer update for already-finished cm-a/1.
    data_a.updates.push(json!({
        "infer": {
            "id": "cm-a/1",
            "name": "read",
            "args": "{}",
            "status": "running",
        }
    }));

    // Card B: distinct card to verify no cross-call expansion.
    let mut data_b = CallData::default();
    data_b.nested.push(NestedCall {
        id: "cm-b/1".into(),
        parent: "cm-b".into(),
        tool: "ls".into(),
        args: json!({ "path": "." }),
        updates: 0,
        partial: None,
        result: Some(CallResult {
            text: "ok".into(),
            details: None,
            error: false,
        }),
    });

    // Card C: malformed stored details.
    let data_malformed = CallData {
        result: Some(CallResult {
            text: "ok".into(),
            details: Some(json!({ "calls": "not-an-array" })),
            error: false,
        }),
        ..CallData::default()
    };

    // Card D: absent result on a Done card (must never infer success).
    let data_absent = CallData::default();

    let mut run =
        RunView::new(RunId("run-edge".into()), "Edge Run", "coder", "model")
            .in_project("proj-a", "Project A");
    run.items = vec![
        Item::Tool(Box::new(codemode_tool_card(
            "cm-a",
            INERT_SCRIPT,
            ToolState::Running,
            data_a,
        ))),
        Item::Tool(Box::new(codemode_tool_card(
            "cm-b",
            "return 2",
            ToolState::Running,
            data_b,
        ))),
        Item::Tool(Box::new(codemode_tool_card(
            "cm-malformed",
            "return 3",
            ToolState::Done { summary: None },
            data_malformed,
        ))),
        Item::Tool(Box::new(codemode_tool_card(
            "cm-absent",
            "return 4",
            ToolState::Done { summary: None },
            data_absent,
        ))),
    ];

    state.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
    state.navigate_workspace(Route::Run(RunId("run-edge".into())));

    let snap = CodemodeCard::capture(&state).expect("edge snap");
    assert_eq!(snap.view.cards.len(), 4);

    // Card A: deduplicated to 1 row, mismatched cm-b/99 rejected, stale running ignored.
    let card_a = &snap.view.cards[0];
    assert_eq!(card_a.rows.len(), 1);
    assert_eq!(card_a.rows[0].scoped_key, "cm-a/1");
    assert_eq!(card_a.rows[0].status, NestedStatus::Ok);

    // Card C: malformed stored details mapped to Malformed with failure, never Ok.
    let card_c = &snap.view.cards[2];
    assert_eq!(card_c.source_kind, SourceKind::Malformed);
    assert!(card_c.failed.is_some());
    assert!(card_c.receipt.iter().any(|r| r == "malformed"));

    // Card D: absent result on Done card mapped to Malformed, never inferred Ok.
    let card_d = &snap.view.cards[3];
    assert_eq!(card_d.source_kind, SourceKind::Malformed);
    assert_eq!(card_d.failed.as_deref(), Some("Missing codemode result"));

    // Stale binding rejected.
    let mut stale_binding = snap
        .view
        .bind(Action::ToggleCalls {
            call_id: "cm-a".into(),
        })
        .unwrap();
    stale_binding.revision = "stale-rev".into();
    assert!(!snap.admits(&stale_binding));
    snap.apply(&mut state, &stale_binding);
    let after_stale = CodemodeCard::capture(&state).unwrap();
    assert!(!after_stale.view.cards[0].calls_open);

    // Opening cm-a and cm-a/1 never expands cm-b or cm-b/1.
    let mut runner = RuneScreenRunner::new(state, (1280.0, 860.0));
    click_control(&mut runner, "codemode-calls-cm-a");
    click_control(&mut runner, "codemode-nested-cm-a/1");
    click_control(&mut runner, "codemode-script-cm-a");

    let after_open = CodemodeCard::capture(runner.state()).unwrap();
    assert!(after_open.view.cards[0].calls_open);
    assert!(after_open.view.cards[0].rows[0].expanded);
    assert!(after_open.view.cards[0].code_open);
    assert_eq!(
        after_open.view.cards[0].script_text.as_deref(),
        Some(INERT_SCRIPT)
    );
    assert!(!after_open.view.cards[1].calls_open);
    assert!(!after_open.view.cards[1].rows[0].expanded);
    assert!(!after_open.view.cards[1].code_open);
    assert!(has_text_substr(&runner, "INERT_MARKER_DO_NOT_EVAL"));
}
