use std::sync::Arc;

use heiko_agent::tool::RunId;
use heiko_ui_client::tool_output::{Action, CardFamily, OWNER, PAGE_SIZE};
use heiko_ui_plugin::{CallData, CallResult, Later};
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    view::{Item, RunView, ToolCard, ToolState},
};
use serde_json::{Value, json};

use super::*;

const TOOL_OUTPUT_ROOT: &str = r#"
local ui = require("heiko").ui
local tool_output = require("tool-output")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.tool_output then
        return tool_output.render(window.tool_output, nav, children)
    end
    return ui.stack({ body })
end }
"#;

fn install_tool_output_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), TOOL_OUTPUT_ROOT.into()),
                (
                    "tool-output".into(),
                    include_str!(
                        "../../../../../../client/default/src/tool-output.luau"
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

fn make_tool_card(
    call_id: &str,
    tool: &str,
    summary: &str,
    args: Value,
    state: ToolState,
    result: Option<CallResult>,
    later: Option<Later>,
) -> ToolCard {
    ToolCard {
        call_id: call_id.into(),
        tool: tool.into(),
        summary: summary.into(),
        state,
        data: Arc::new(CallData {
            args,
            result,
            later,
            ..CallData::default()
        }),
        dropped: None,
        cut: None,
        size: 64,
        anchors: Vec::new(),
    }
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

fn find_by_key(runner: &RuneScreenRunner, key: &str) -> Option<ElementInfo> {
    runner
        .elements()
        .into_iter()
        .find(|el| !el.exiting && el.key.as_deref() == Some(key))
}

fn has_text_substr(runner: &RuneScreenRunner, needle: &str) -> bool {
    runner.elements().into_iter().any(|el| {
        !el.exiting
            && (el.text.as_deref().is_some_and(|t| t.contains(needle))
                || el.label.as_deref().is_some_and(|l| l.contains(needle)))
    })
}

fn has_button_containing(runner: &RuneScreenRunner, needle: &str) -> bool {
    runner.elements().into_iter().any(|el| {
        !el.exiting
            && el.role == "button"
            && (el.text.as_deref().is_some_and(|t| t.contains(needle))
                || el.label.as_deref().is_some_and(|l| l.contains(needle)))
    })
}

#[test]
fn client_tool_output_projects_commands_unicode_grep_listing_read_empty_and_background_parity()
 {
    let run_id = RunId("run-tools".into());
    let mut state = RuneShellState::new_workspace(1440.0);
    state.window_size = (1440.0, 900.0);
    install_tool_output_root(&mut state);

    let mut run =
        RunView::new(run_id.clone(), "Tools output parity", "coder", "model");

    // 1. Background command parity fixtures (mirrors screen_background_commands.luau).
    let bg1 = make_tool_card(
        "bg1",
        "exec_command",
        "nix build .#heiko",
        json!({ "cmd": "nix build .#heiko", "notify": true }),
        ToolState::Done { summary: None },
        Some(CallResult {
            text: "started".into(),
            details: Some(json!({
                "term": { "status": "running", "process": 3 }
            })),
            error: false,
        }),
        Some(Later::Ended(json!({
            "term": { "status": "exited", "exitCode": 0, "elapsedMs": 12_400, "process": 3 }
        }))),
    );
    let bg2 = make_tool_card(
        "bg2",
        "exec_command",
        "nix build .#heiko-phone",
        json!({ "cmd": "nix build .#heiko-phone", "notify": true }),
        ToolState::Done { summary: None },
        Some(CallResult {
            text: "started".into(),
            details: Some(json!({
                "term": { "status": "running", "process": 5 }
            })),
            error: false,
        }),
        Some(Later::Ended(json!({
            "term": { "status": "exited", "exitCode": 1, "elapsedMs": 125_000, "process": 5 }
        }))),
    );
    let bg3 = make_tool_card(
        "bg3",
        "exec_command",
        "nix flake check",
        json!({ "cmd": "nix flake check", "notify": true }),
        ToolState::Done { summary: None },
        Some(CallResult {
            text: "evaluating…".into(),
            details: Some(json!({
                "term": { "status": "running", "exitCode": null, "elapsedMs": 10_000, "process": 7 }
            })),
            error: false,
        }),
        None,
    );

    // 2. Completed command with output lines.
    let cmd_done = make_tool_card(
        "cmd-done",
        "exec_command",
        "echo hello && cargo test",
        json!({ "cmd": "echo hello && cargo test" }),
        ToolState::Done { summary: None },
        Some(CallResult {
            text: "alpha output\nbeta output\n".into(),
            details: Some(json!({
                "term": { "status": "exited", "exitCode": 0, "elapsedMs": 1_500 }
            })),
            error: false,
        }),
        None,
    );

    // 3. Unicode grep matches with highlight spans.
    let grep_unicode = make_tool_card(
        "grep-u",
        "grep",
        "\"café\" src/",
        json!({ "pattern": "café", "path": "src/" }),
        ToolState::Done { summary: None },
        Some(CallResult {
            text: "src/i18n.rs:42: let label = \"café naïve café\";\nsrc/i18n.rs-43- // context".into(),
            details: None,
            error: false,
        }),
        None,
    );

    // 4. Long directory listing (> PAGE_SIZE entries) for bounded pagination.
    let entries: Vec<Value> = (0..80)
        .map(|i| {
            json!({
                "name": format!("entry-{i:03}.rs"),
                "kind": if i < 2 { "dir" } else { "file" },
                "size": if i < 2 { Value::Null } else { json!(128) },
                "ignored": false,
            })
        })
        .collect();
    let ls_long = make_tool_card(
        "ls-long",
        "ls",
        "crates/",
        json!({ "path": "crates/" }),
        ToolState::Done { summary: None },
        Some(CallResult {
            text: String::new(),
            details: Some(json!({
                "entries": entries,
                "truncated": false,
            })),
            error: false,
        }),
        None,
    );

    // 5. Read with explicit 1-based offset line numbers.
    let read_lines = make_tool_card(
        "read-1",
        "read",
        "src/main.rs",
        json!({ "path": "src/main.rs" }),
        ToolState::Done { summary: None },
        Some(CallResult {
            text: "fn one() {}\nfn two() {}\nfn three() {}\n".into(),
            details: Some(json!({
                "kind": "text",
                "offset": 10,
                "total_lines": 50,
                "returned_lines": 3,
            })),
            error: false,
        }),
        None,
    );

    // 6. Empty find result.
    let find_empty = make_tool_card(
        "find-empty",
        "find",
        "\"*.missing\"",
        json!({ "pattern": "*.missing" }),
        ToolState::Done { summary: None },
        Some(CallResult {
            text: "No files found matching pattern".into(),
            details: None,
            error: false,
        }),
        None,
    );

    // 7. Artifact read.
    let art_read = make_tool_card(
        "art-1",
        "artifact_read",
        "art-1",
        json!({ "id": "art-1" }),
        ToolState::Done { summary: None },
        Some(CallResult {
            text: "Read artifact art-1 at bytes 0..4096".into(),
            details: None,
            error: false,
        }),
        None,
    );

    run.items = vec![
        Item::Tool(Box::new(bg1)),
        Item::Tool(Box::new(bg2)),
        Item::Tool(Box::new(bg3)),
        Item::Tool(Box::new(cmd_done)),
        Item::Tool(Box::new(grep_unicode)),
        Item::Tool(Box::new(ls_long)),
        Item::Tool(Box::new(read_lines)),
        Item::Tool(Box::new(find_empty)),
        Item::Tool(Box::new(art_read)),
    ];

    state.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
    state.navigate_workspace(Route::Run(run_id.clone()));

    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    runner.settle();

    // Verify active client root owner.
    let ActiveRoot::Installed { id, .. } = &runner.state().window_root else {
        panic!("expected installed Luau root");
    };
    assert_eq!(id.package.as_str(), "heiko-default-root");

    // Verify captured projection fields across all families.
    let captured = crate::shell::luau_root::tool_output::ToolOutput::capture(
        runner.state(),
    )
    .expect("tool_output projection");
    assert_eq!(captured.view.cards.len(), 9);
    for card in &captured.view.cards {
        assert_eq!(card.owner, OWNER);
    }

    // Background command receipts & marks parity.
    assert_eq!(captured.view.cards[0].receipt_text(), "exit 0 · 12 s");
    assert_eq!(captured.view.cards[0].mark, "none");
    assert_eq!(captured.view.cards[1].receipt_text(), "exit 1 · 2 m 05 s");
    assert_eq!(captured.view.cards[1].mark, "failing");
    assert_eq!(captured.view.cards[2].receipt_text(), "process 7");
    assert_eq!(captured.view.cards[2].mark, "working");
    assert!(captured.view.cards[2].going);
    assert_eq!(captured.view.cards[2].process_id, Some(7));

    // Unicode grep spans are valid UTF-8 char-boundary slices of "café".
    let grep_card = &captured.view.cards[4];
    assert_eq!(grep_card.family, CardFamily::Grep);
    assert_eq!(grep_card.matches.len(), 2);
    assert_eq!(grep_card.matches[0].number, 42);
    assert!(grep_card.matches[0].matched);
    assert_eq!(grep_card.matches[0].spans.len(), 2);
    for &(s, e) in &grep_card.matches[0].spans {
        assert_eq!(&grep_card.matches[0].text[s - 1..e], "café");
    }

    // Long directory listing is bounded to PAGE_SIZE (64) of 80 total.
    let ls_card = &captured.view.cards[5];
    assert_eq!(ls_card.family, CardFamily::Listing);
    assert_eq!(ls_card.total_lines, 80);
    assert_eq!(ls_card.names.len(), PAGE_SIZE);
    assert!(ls_card.clipped);
    assert_eq!(ls_card.page, 0);
    assert_eq!(ls_card.names[0], "entry-000.rs/");

    // Read preserves 1-based offset line numbers.
    let read_card = &captured.view.cards[6];
    assert_eq!(read_card.family, CardFamily::Read);
    assert_eq!(read_card.lines.len(), 3);
    assert_eq!(read_card.lines[0].number, Some(10));
    assert_eq!(read_card.lines[1].number, Some(11));
    assert_eq!(read_card.lines[2].number, Some(12));

    // Empty find result & artifact read.
    assert_eq!(captured.view.cards[7].family, CardFamily::Find);
    assert!(captured.view.cards[7].names.is_empty());
    assert_eq!(captured.view.cards[7].receipt_text(), "no files");
    assert_eq!(captured.view.cards[8].family, CardFamily::ArtifactRead);
    assert_eq!(captured.view.cards[8].receipt_text(), "4.0 KB");

    // Native mark-{call} / receipt-{call} geometry parity at desktop and phone.
    for (width, height) in [(1440.0_f32, 900.0_f32), (390.0, 844.0)] {
        runner.resize(width, height);
        runner.settle();
        for (call, want_mark, want_receipt) in [
            ("bg1", "none", "exit 0 · 12 s"),
            ("bg2", "failing", "exit 1 · 2 m 05 s"),
            ("bg3", "working", "process 7"),
        ] {
            let mark = find_by_key(&runner, &format!("mark-{call}"))
                .unwrap_or_else(|| panic!("missing mark-{call} at {width}"));
            let receipt = find_by_key(&runner, &format!("receipt-{call}"))
                .unwrap_or_else(|| panic!("missing receipt-{call} at {width}"));
            assert_eq!(mark.role, "mark");
            assert_eq!(receipt.role, "receipt");
            assert_eq!(mark.label.as_deref(), Some(want_mark));
            assert_eq!(receipt.label.as_deref(), Some(want_receipt));
            assert!(!want_receipt.contains("running"));
            assert!(receipt.rect[2] > 0.0 && receipt.rect[3] > 0.0);
            assert!(
                receipt.rect[0] >= mark.rect[0] + mark.rect[2],
                "{call} receipt must come after mark"
            );
            let mark_mid = mark.rect[1] + mark.rect[3] / 2.0;
            let receipt_mid = receipt.rect[1] + receipt.rect[3] / 2.0;
            assert!(
                (receipt_mid - mark_mid).abs() < 12.0,
                "{call} receipt must sit on mark's line"
            );
        }
    }

    runner.resize(1440.0, 900.0);
    runner.settle();

    // Command strings are inert display text and never executable buttons.
    assert!(!has_button_containing(&runner, "echo hello && cargo test"));
    assert!(!has_button_containing(&runner, "nix build .#heiko"));

    // Expand completed command -> output lines become visible; collapse hides them.
    assert!(!has_text_substr(&runner, "alpha output"));
    click_control(&mut runner, "tool-output-toggle-cmd-done");
    assert!(has_text_substr(&runner, "alpha output"));
    assert!(has_text_substr(&runner, "beta output"));
    click_control(&mut runner, "tool-output-toggle-cmd-done");
    assert!(!has_text_substr(&runner, "alpha output"));

    // Expand long listing -> page 1 of 2; click Next -> page 2 of 2 (16 entries).
    click_control(&mut runner, "tool-output-toggle-ls-long");
    assert!(has_text_substr(&runner, "Page 1 of 2"));
    assert!(has_text_substr(&runner, "entry-000.rs/"));
    click_control(&mut runner, "tool-output-next-ls-long");
    assert!(has_text_substr(&runner, "Page 2 of 2"));
    assert!(has_text_substr(&runner, "entry-079.rs"));
    click_control(&mut runner, "tool-output-prev-ls-long");
    assert!(has_text_substr(&runner, "Page 1 of 2"));

    // Read-only UI actions emit zero external WorkspaceEvents.
    assert!(runner.state_mut().take_workspace_events().is_empty());
}

#[test]
fn client_tool_output_isolates_late_rows_malformed_details_page_bounds_and_inert_commands()
 {
    let run_id = RunId("run-edges".into());
    let mut state = RuneShellState::new_workspace(1280.0);
    state.window_size = (1280.0, 860.0);
    install_tool_output_root(&mut state);

    let big_output: String = (0..200)
        .map(|i| format!("line-{i:03}"))
        .collect::<Vec<_>>()
        .join("\n");

    let call_a = make_tool_card(
        "call-a",
        "exec_command",
        "rm -rf /important",
        json!({ "cmd": "rm -rf /important" }),
        ToolState::Done { summary: None },
        Some(CallResult {
            text: big_output,
            details: Some(json!({
                "term": { "status": "exited", "exitCode": 0, "elapsedMs": 500 }
            })),
            error: false,
        }),
        None,
    );
    let bad_ls = make_tool_card(
        "bad-ls",
        "ls",
        "broken/",
        json!({ "path": "broken/" }),
        ToolState::Done { summary: None },
        Some(CallResult {
            text: String::new(),
            details: Some(json!({ "entries": "not-an-array" })),
            error: false,
        }),
        None,
    );
    let bad_cmd = make_tool_card(
        "bad-cmd",
        "exec_command",
        "weird-cmd",
        json!({ "cmd": "weird-cmd" }),
        ToolState::Done { summary: None },
        Some(CallResult {
            text: String::new(),
            details: Some(json!({ "term": { "status": "bogus" } })),
            error: false,
        }),
        None,
    );
    let bad_read = make_tool_card(
        "bad-read",
        "read",
        "src/bad.rs",
        json!({ "path": "src/bad.rs" }),
        ToolState::Done { summary: None },
        Some(CallResult {
            text: "fn ok() {}".into(),
            details: Some(json!({ "offset": "not-a-number" })),
            error: false,
        }),
        None,
    );
    let bad_grep = make_tool_card(
        "bad-grep",
        "grep",
        "\"foo\"",
        json!({ "pattern": "foo" }),
        ToolState::Done { summary: None },
        Some(CallResult {
            text: "completely unparseable grep payload".into(),
            details: None,
            error: false,
        }),
        None,
    );

    let mut run = RunView::new(run_id.clone(), "Edge cases", "coder", "model");
    run.items = vec![
        Item::Tool(Box::new(call_a)),
        Item::Tool(Box::new(bad_ls)),
        Item::Tool(Box::new(bad_cmd)),
        Item::Tool(Box::new(bad_read)),
        Item::Tool(Box::new(bad_grep)),
    ];

    state.apply_host_update(&HostUpdate::Run(Box::new(run.clone())), 1);
    state.navigate_workspace(Route::Run(run_id.clone()));

    let mut runner = RuneScreenRunner::new(state, (1280.0, 860.0));
    runner.settle();

    // Command string must never become a button.
    assert!(!has_button_containing(&runner, "rm -rf /important"));

    // Lines exceeding PAGE_SIZE are strictly bounded (64 of 200).
    let captured = crate::shell::luau_root::tool_output::ToolOutput::capture(
        runner.state(),
    )
    .expect("tool_output projection");
    let card_a = &captured.view.cards[0];
    assert_eq!(card_a.lines.len(), PAGE_SIZE);
    assert_eq!(card_a.total_lines, 200);
    assert!(card_a.clipped);

    // Malformed details map to CardFamily::Unavailable (never false empty success).
    for idx in 1..=4 {
        let bad = &captured.view.cards[idx];
        assert_eq!(bad.family, CardFamily::Unavailable);
        assert_eq!(bad.mark, "failing");
        assert!(bad.unavailable_reason.is_some());
    }

    // Expand call-a and advance to page 1.
    click_control(&mut runner, "tool-output-toggle-call-a");
    click_control(&mut runner, "tool-output-next-call-a");
    assert!(has_text_substr(&runner, "Page 2 of 4"));
    assert!(has_text_substr(&runner, "line-064"));

    // Capture a binding on page 1 before a late row arrives for another call_id.
    let before_late =
        crate::shell::luau_root::tool_output::ToolOutput::capture(
            runner.state(),
        )
        .unwrap();
    let stale_page_binding = before_late
        .view
        .bind(Action::SetPage {
            call_id: "call-a".into(),
            page: 2,
        })
        .expect("page 2 binding");
    // Out-of-bounds page (99) cannot bind.
    assert!(
        before_late
            .view
            .bind(Action::SetPage {
                call_id: "call-a".into(),
                page: 99,
            })
            .is_none()
    );

    // Deliver a late row for a different call_id -> call-a stays on page 1 with
    // zero mixed output, and stale revision binding is rejected.
    let call_late = make_tool_card(
        "call-late",
        "exec_command",
        "echo late",
        json!({ "cmd": "echo late" }),
        ToolState::Done { summary: None },
        Some(CallResult {
            text: "late-only-output".into(),
            details: Some(json!({
                "term": { "status": "exited", "exitCode": 0, "elapsedMs": 100 }
            })),
            error: false,
        }),
        None,
    );
    run.items.push(Item::Tool(Box::new(call_late)));
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(run)), 2);
    runner.settle();

    let after_late = crate::shell::luau_root::tool_output::ToolOutput::capture(
        runner.state(),
    )
    .unwrap();
    assert_eq!(after_late.view.cards.len(), 6);
    assert_eq!(after_late.view.cards[0].call_id, "call-a");
    assert!(after_late.view.cards[0].expanded);
    assert_eq!(after_late.view.cards[0].page, 1);
    assert!(
        after_late.view.cards[0]
            .lines
            .iter()
            .all(|l| !l.text.contains("late-only-output"))
    );
    assert!(!after_late.view.cards[5].expanded);
    assert!(!after_late.admits(&stale_page_binding));

    // Replaying stale binding is a no-op.
    after_late.apply(runner.state_mut(), &stale_page_binding);
    let after_stale =
        crate::shell::luau_root::tool_output::ToolOutput::capture(
            runner.state(),
        )
        .unwrap();
    assert_eq!(after_stale.view.cards[0].page, 1);
    assert!(runner.state_mut().take_workspace_events().is_empty());
}
