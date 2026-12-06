//! Live vs. Reload UI equivalence laws (Law #2):
//!
//! 1. **Workspace snapshot equivalence:** applying any sequence of
//!    incremental `HostUpdate`s (`Run`, `Event`, `Reasoned`, etc.) to a
//!    live `Workspace` produces the exact same `snapshot()` as a fresh
//!    `Workspace` that receives that snapshot over the wire (JSON
//!    round-tripped).
//! 2. **`RunView` live vs. reloaded equivalence:** streaming a random
//!    multi-turn conversation of text deltas and tool calls into a live
//!    `RunView` via `RunView::apply(&RunEvent)` produces the exact same
//!    projected steps/cards as reconstructing it from persisted messages
//!    via `RunView::from_messages`.

use std::sync::{Arc, Once};

use gpui::{TestAppContext, VisualTestContext, px, size};
use hegel::{TestCase, generators as gs};
use heiko_agent::{
    event::{RunEvent, StopReason},
    tool::{RunId, ToolOutput},
};
use heiko_ai::message::{
    AssistantBlock,
    AssistantMessage,
    InputBlock,
    Message,
    StopReason as AiStop,
    TextContent,
    ToolCall,
    ToolResultMessage,
    Usage,
    UserContent,
    UserMessage,
};
use heiko_ui_remote::{
    Workspace,
    catalog::Catalog,
    update::HostUpdate,
    view::{Item, RunView},
};
use serde_json::{Map, Value, json};

static PLUGINS: Once = Once::new();

fn install_plugins() {
    PLUGINS.call_once(|| {
        if !heiko_ui_remote::plugins::installed() {
            heiko_ui_remote::plugins::install(heiko_plugins::plugins());
        }
    });
}

fn open_workspace(
    cx: &mut TestAppContext,
) -> (gpui::Entity<Workspace>, VisualTestContext) {
    install_plugins();
    cx.update(heiko_ui_kit::init);
    let window = cx.open_window(size(px(1200.), px(800.)), |window, cx| {
        Workspace::new("heiko", Vec::new(), Catalog::default(), window, cx)
    });
    let entity = window.entity(cx).expect("workspace entity");
    let vcx = VisualTestContext::from_window(window.into(), cx);
    (entity, vcx)
}

fn draw_text(tc: &TestCase) -> String {
    let pool = [
        "hello",
        "checking the build now",
        "line one\nline two",
        "all 42 tests passed",
        "error: file not found",
    ];
    let idx = tc.draw(
        gs::integers::<usize>()
            .min_value(0)
            .max_value(pool.len() - 1),
    );
    pool[idx].to_owned()
}

fn split_deltas(tc: &TestCase, s: &str) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= 1 {
        return vec![s.to_owned()];
    }
    let parts = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
    let chunk = chars.len().div_ceil(parts);
    chars
        .chunks(chunk)
        .map(|c| c.iter().collect::<String>())
        .collect()
}

#[test]
fn live_workspace_matches_snapshot_reloaded_workspace() {
    hegel::hegel(|tc| {
        let run_count =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
        let mut updates: Vec<HostUpdate> = Vec::new();

        for r in 0..run_count {
            let run_id = RunId(Arc::from(format!("run-{r}")));
            let mut view = RunView::new(
                run_id.clone(),
                format!("Run {r}"),
                "heiko",
                "gpt-5",
            );
            view.push_user(format!("Prompt {r}"));
            updates.push(HostUpdate::Run(Box::new(view)));

            let turns =
                tc.draw(gs::integers::<u32>().min_value(1).max_value(3));
            for turn in 1..=turns {
                updates.push(HostUpdate::Event(RunEvent::TurnStart {
                    run: run_id.clone(),
                    turn,
                }));
                let reply = draw_text(&tc);
                for delta in split_deltas(&tc, &reply) {
                    updates.push(HostUpdate::Event(RunEvent::TextDelta {
                        run: run_id.clone(),
                        parent: None,
                        delta,
                    }));
                }
                if tc.draw(gs::booleans()) {
                    let call_id = format!("c-{r}-{turn}");
                    let is_error = tc.draw(gs::booleans());
                    updates.push(HostUpdate::Event(RunEvent::ToolStart {
                        run: run_id.clone(),
                        call_id: call_id.clone(),
                        tool: Arc::from("shell"),
                        args: json!({ "cmd": "ls" }),
                        parent: None,
                    }));
                    updates.push(HostUpdate::Event(RunEvent::ToolEnd {
                        run: run_id.clone(),
                        call_id,
                        output: Arc::new(ToolOutput::text(draw_text(&tc))),
                        is_error,
                        parent: None,
                    }));
                }
                updates.push(HostUpdate::Reasoned {
                    run: run_id.clone(),
                    secs: tc
                        .draw(gs::integers::<u64>().min_value(0).max_value(30)),
                    answered: true,
                });
                updates.push(HostUpdate::Event(RunEvent::TurnEnd {
                    run: run_id.clone(),
                    turn,
                    usage: Usage {
                        input: 100,
                        output: 50,
                        ..Usage::default()
                    },
                }));
            }
            if tc.draw(gs::booleans()) {
                updates.push(HostUpdate::Event(RunEvent::RunEnd {
                    run: run_id.clone(),
                    parent: None,
                    stop: StopReason::Stop,
                    cost: 0.01,
                }));
            }
        }

        let mut app_a = TestAppContext::single();
        let (ws_a, mut cx_a) = open_workspace(&mut app_a);
        for update in updates {
            ws_a.update(&mut cx_a, |ws, cx| ws.apply(update, cx));
        }
        cx_a.run_until_parked();
        let snap_a = ws_a.read_with(&cx_a, |ws, _| ws.snapshot());

        // Round-trip the snapshot through wire JSON into a fresh Workspace.
        let wire = serde_json::to_vec(&snap_a).expect("serialize snapshot");
        let decoded: HostUpdate =
            serde_json::from_slice(&wire).expect("deserialize snapshot");

        let mut app_b = TestAppContext::single();
        let (ws_b, mut cx_b) = open_workspace(&mut app_b);
        ws_b.update(&mut cx_b, |ws, cx| ws.apply(decoded, cx));
        cx_b.run_until_parked();
        let snap_b = ws_b.read_with(&cx_b, |ws, _| ws.snapshot());

        assert_eq!(snap_a, snap_b);
    });
}

/// Normalizes a `RunView`'s items into a comparable projection of user
/// messages, assistant text, and tool calls/outputs.
fn project_items(view: &RunView) -> Vec<String> {
    let mut out = Vec::new();
    for item in &view.items {
        match item {
            Item::User(text) => out.push(format!("user:{text}")),
            Item::Text(text) => {
                if !text.is_empty() {
                    out.push(format!("text:{text}"));
                }
            }
            Item::Tool(card) => {
                out.push(format!(
                    "tool:{}:{}:{:?}",
                    card.call_id, card.tool, card.state
                ));
            }
            _ => {}
        }
    }
    out
}

#[test]
fn live_run_view_matches_reloaded_from_messages() {
    hegel::hegel(|tc| {
        let run_id = RunId(Arc::from("run-equiv"));
        let prompt = draw_text(&tc);

        let mut live = RunView::new(run_id.clone(), "Title", "heiko", "gpt-5");
        live.push_user(prompt.clone());

        let mut messages: Vec<Message> = vec![Message::User(UserMessage {
            content: UserContent::Text(prompt),
            timestamp: 1,
        })];
        let turns = tc.draw(gs::integers::<u32>().min_value(1).max_value(3));

        for turn in 1..=turns {
            live.apply(&RunEvent::TurnStart {
                run: run_id.clone(),
                turn,
            });
            let reply = draw_text(&tc);
            for delta in split_deltas(&tc, &reply) {
                live.apply(&RunEvent::TextDelta {
                    run: run_id.clone(),
                    parent: None,
                    delta,
                });
            }

            let mut blocks = vec![AssistantBlock::Text(TextContent {
                text: reply,
                text_signature: None,
            })];
            let has_tool = tc.draw(gs::booleans());
            let mut tool_results = Vec::new();
            if has_tool {
                let call_id = format!("call-{turn}");
                let tool_name = "read_file";
                let mut args_map = Map::new();
                args_map.insert(
                    "path".to_owned(),
                    Value::String(format!("f{turn}.rs")),
                );
                let result_text = draw_text(&tc);
                let is_error = tc.draw(gs::booleans());

                live.apply(&RunEvent::ToolStart {
                    run: run_id.clone(),
                    call_id: call_id.clone(),
                    tool: Arc::from(tool_name),
                    args: Value::Object(args_map.clone()),
                    parent: None,
                });
                live.apply(&RunEvent::ToolEnd {
                    run: run_id.clone(),
                    call_id: call_id.clone(),
                    output: Arc::new(ToolOutput::text(result_text.clone())),
                    is_error,
                    parent: None,
                });

                blocks.push(AssistantBlock::ToolCall(ToolCall {
                    id: call_id.clone(),
                    name: tool_name.to_owned(),
                    arguments: args_map,
                }));
                tool_results.push(Message::ToolResult(ToolResultMessage {
                    tool_call_id: call_id,
                    tool_name: tool_name.to_owned(),
                    content: vec![InputBlock::Text(TextContent {
                        text: result_text,
                        text_signature: None,
                    })],
                    details: None,
                    meter: None,
                    is_error,
                    timestamp: u64::from(turn) * 10 + 2,
                }));
            }

            live.apply(&RunEvent::TurnEnd {
                run: run_id.clone(),
                turn,
                usage: Usage::default(),
            });
            messages.push(Message::Assistant(AssistantMessage {
                content: blocks,
                model: "gpt-5".to_owned(),
                response_id: None,
                usage: Usage::default(),
                stop_reason: if has_tool {
                    AiStop::ToolUse
                } else {
                    AiStop::Stop
                },
                error_message: None,
                timestamp: u64::from(turn) * 10 + 1,
            }));
            messages.extend(tool_results);
        }

        let reloaded = RunView::from_messages(
            run_id, "Title", "heiko", "gpt-5", &messages,
        );
        assert_eq!(project_items(&live), project_items(&reloaded));
    });
}
