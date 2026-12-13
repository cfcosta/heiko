use std::sync::{Arc, LazyLock, Mutex};

use heiko_ui_plugin::{
    CallData,
    CallResult,
    Declaration,
    Manifest,
    PluginStatus,
    UiPlugin,
    ViewCx,
    points::{self, AtCard},
    step::{Body, Receipt, Step},
    tree::{ButtonSize, Kind, Node, Tone},
};
use heiko_ui_state::{
    route::Route,
    view::{Dropped, Item, ToolCard, ToolState},
    workspace::WorkspaceEvent,
};
use serde_json::{Value, json};

use super::*;
use crate::shell::luau_root::transcript_tools::FETCH_PREFIX;

const TOOLS_ROOT: &str = r#"
local ui = require("heiko").ui
local run_header = require("run-header")
local transcript_tools = require("transcript-tools")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.run_chrome then
        local run_body = if window.transcript_tools and window.run_chrome.available
            then transcript_tools.render(window.transcript_tools, nav, children)
            else body
        return run_header.render(window.run_chrome, window, nav, run_body, children)
    end
    return ui.stack({ body })
end }
"#;

const CARD_PLUGIN: &str = "test-tool-card-plugin";
const BADGE_PLUGIN: &str = "test-tool-badge-plugin";
const BODY_PLUGIN: &str = "test-tool-body-plugin";
const STAT_PLUGIN: &str = "test-tool-stat-plugin";

#[derive(Clone, Default)]
struct ToolFixtures {
    show_card: bool,
    show_badge: bool,
    show_body: bool,
    show_stat: bool,
    panic_card: bool,
}

static FIXTURES: LazyLock<Mutex<ToolFixtures>> =
    LazyLock::new(|| Mutex::new(ToolFixtures::default()));

struct TestCardPlugin;

impl UiPlugin for TestCardPlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        CARD_PLUGIN
    }

    fn declaration(&self) -> Declaration {
        Declaration::default().fills(&[points::CARD.name])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(
            points::CARD,
            |at: &AtCard, _view: &mut ViewCx<'_, Self>| {
                let cfg = FIXTURES.lock().unwrap().clone();
                if !cfg.show_card {
                    return None;
                }
                if cfg.panic_card && at.call_id == "call-broken" {
                    panic!("simulated card plugin crash");
                }
                if at.tool != "exec_command" {
                    return None;
                }
                let details = at
                    .data
                    .result
                    .as_ref()
                    .and_then(|res| res.details.as_ref())
                    .and_then(|d| d.get("term"));
                let (receipt, going, failed) = if let Some(term) = details {
                    let status = term
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("exited");
                    if status == "running" {
                        let proc_id = term
                            .get("process")
                            .and_then(Value::as_i64)
                            .unwrap_or(0);
                        (
                            vec![Receipt::measure(format!(
                                "process {proc_id}"
                            ))],
                            true,
                            None,
                        )
                    } else {
                        let code = term
                            .get("exitCode")
                            .and_then(Value::as_i64)
                            .unwrap_or(0);
                        let ms = term
                            .get("elapsedMs")
                            .and_then(Value::as_i64)
                            .unwrap_or(0);
                        let elapsed = if ms >= 60_000 {
                            let mins = ms / 60_000;
                            let secs = (ms % 60_000) / 1000;
                            format!("{mins} m {secs:02} s")
                        } else {
                            format!("{} s", ms / 1000)
                        };
                        let failed =
                            (code != 0).then(|| format!("exit {code}"));
                        (
                            vec![
                                Receipt::stamp(
                                    format!("exit {code}"),
                                    if code == 0 {
                                        Tone::Neutral
                                    } else {
                                        Tone::Bad
                                    },
                                ),
                                Receipt::measure(elapsed),
                            ],
                            false,
                            failed,
                        )
                    }
                } else {
                    (vec![], false, None)
                };
                Some(Step {
                    subject: Some(at.summary.clone()),
                    receipt,
                    going,
                    failed,
                    body: Some(Body::Tree {
                        folds: true,
                        inset: false,
                        node: Box::new(Node::stack([
                            Node::text(format!(
                                "Card tree for {}:{}",
                                at.run.id.0, at.call_id
                            )),
                            Node::Fetched {
                                key: format!(
                                    "card-fetch-{}-{}",
                                    at.run.id.0, at.call_id
                                ),
                                fetch: json!({
                                    "action": "load_card",
                                    "run": at.run.id.0.as_ref(),
                                    "call_id": at.call_id,
                                }),
                            },
                            Node::button(
                                format!("Card Body Act {}", at.call_id),
                                Kind::Primary,
                                ButtonSize::Small,
                                "card_body_act",
                                json!({
                                    "run": at.run.id.0.as_ref(),
                                    "call_id": at.call_id,
                                }),
                            ),
                        ])),
                    }),
                    action: Some(Node::button(
                        format!("Card Quick Act {}", at.call_id),
                        Kind::Plain,
                        ButtonSize::Small,
                        "card_quick_act",
                        json!({
                            "run": at.run.id.0.as_ref(),
                            "call_id": at.call_id,
                        }),
                    )),
                    ..Step::default()
                })
            },
        )
    }

    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        view.handle.act(
            json!({ "owner": CARD_PLUGIN, "action": action, "args": args }),
        );
    }
}

struct TestCardBadgePlugin;

impl UiPlugin for TestCardBadgePlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        BADGE_PLUGIN
    }

    fn declaration(&self) -> Declaration {
        Declaration::default().fills(&[points::CARD_BADGE.name])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(
            points::CARD_BADGE,
            |at: &AtCard, _view: &mut ViewCx<'_, Self>| {
                if !FIXTURES.lock().unwrap().show_badge {
                    return None;
                }
                Some(Node::button(
                    format!("Badge Act {}", at.call_id),
                    Kind::Plain,
                    ButtonSize::Small,
                    "badge_act",
                    json!({ "call_id": at.call_id }),
                ))
            },
        )
    }

    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        view.handle.act(
            json!({ "owner": BADGE_PLUGIN, "action": action, "args": args }),
        );
    }
}

struct TestCardBodyPlugin;

impl UiPlugin for TestCardBodyPlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        BODY_PLUGIN
    }

    fn declaration(&self) -> Declaration {
        Declaration::default().fills(&[points::CARD_BODY.name])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(
            points::CARD_BODY,
            |at: &AtCard, _view: &mut ViewCx<'_, Self>| {
                if !FIXTURES.lock().unwrap().show_body {
                    return None;
                }
                Some(Node::button(
                    format!("Extra Body Act {}", at.call_id),
                    Kind::Plain,
                    ButtonSize::Small,
                    "extra_body_act",
                    json!({ "call_id": at.call_id }),
                ))
            },
        )
    }

    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        view.handle.act(
            json!({ "owner": BODY_PLUGIN, "action": action, "args": args }),
        );
    }
}

struct TestCardStatPlugin;

impl UiPlugin for TestCardStatPlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        STAT_PLUGIN
    }

    fn declaration(&self) -> Declaration {
        Declaration::default().fills(&[points::CARD_STAT.name])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(
            points::CARD_STAT,
            |_at: &AtCard, _view: &mut ViewCx<'_, Self>| {
                if !FIXTURES.lock().unwrap().show_stat {
                    return None;
                }
                Some(PluginStatus {
                    name: "Tests".into(),
                    state: "12 passed".into(),
                    tone: Tone::Good.into(),
                })
            },
        )
    }
}

fn install_test_plugins(fixtures: ToolFixtures) {
    heiko_ui_state::plugins::install_if_unset(|| {
        heiko_ui_plugin::Registry::new()
            .with(TestCardPlugin)
            .with(TestCardBadgePlugin)
            .with(TestCardBodyPlugin)
            .with(TestCardStatPlugin)
    });
    *FIXTURES.lock().unwrap() = fixtures;
}

fn install_tools_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), TOOLS_ROOT.into()),
                (
                    "run-header".into(),
                    include_str!(
                        "../../../../../../client/default/src/run-header.luau"
                    )
                    .into(),
                ),
                (
                    "run-fork".into(),
                    include_str!(
                        "../../../../../../client/default/src/run-fork.luau"
                    )
                    .into(),
                ),
                (
                    "direnv-contributions".into(),
                    include_str!(
                        "../../../../../../client/default/src/direnv-contributions.luau"
                    )
                    .into(),
                ),
                (
                    "transcript-tools".into(),
                    include_str!(
                        "../../../../../../client/default/src/transcript-tools.luau"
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

fn tool_card(
    call_id: &str,
    tool: &str,
    summary: &str,
    state: ToolState,
    result: Option<CallResult>,
) -> ToolCard {
    ToolCard {
        call_id: call_id.into(),
        tool: tool.into(),
        summary: summary.into(),
        state,
        data: Arc::new(CallData {
            args: json!({ "cmd": summary }),
            result,
            ..CallData::default()
        }),
        dropped: None,
        cut: None,
        size: 64,
        anchors: Vec::new(),
    }
}

fn find_button(runner: &RuneScreenRunner, label: &str) -> Option<ElementInfo> {
    runner.elements().into_iter().find(|el| {
        !el.exiting
            && el.role == "button"
            && (el.label.as_deref() == Some(label)
                || el.text.as_deref() == Some(label))
    })
}

fn find_by_key(runner: &RuneScreenRunner, key: &str) -> Option<ElementInfo> {
    runner
        .elements()
        .into_iter()
        .find(|el| !el.exiting && el.key.as_deref() == Some(key))
}

fn has_text_substr(runner: &RuneScreenRunner, needle: &str) -> bool {
    runner.elements().iter().any(|el| {
        !el.exiting
            && (el.text.as_deref().is_some_and(|t| t.contains(needle))
                || el.label.as_deref().is_some_and(|l| l.contains(needle)))
    })
}

#[test]
fn client_transcript_tools_preserves_plugin_owners_exact_plugin_act_and_duplicate_call_ids()
 {
    install_test_plugins(ToolFixtures {
        show_card: true,
        show_badge: true,
        show_body: true,
        show_stat: true,
        panic_card: false,
    });
    let mut state = workspace(1280.0);
    let mut run =
        RunView::new(RunId("run-dup".into()), "Dup Run", "coder", "model")
            .in_project("work", "work");
    // Two tools with identical display name ("exec_command" / "cargo test");
    // second completes first while first is still running.
    let card_a = tool_card(
        "call-a",
        "exec_command",
        "cargo test",
        ToolState::Running,
        None,
    );
    let card_b = tool_card(
        "call-b",
        "exec_command",
        "cargo test",
        ToolState::Done {
            summary: Some("exit 0 · 4 s".into()),
        },
        Some(CallResult {
            text: "all passed".into(),
            details: Some(json!({
                "term": { "status": "exited", "exitCode": 0, "elapsedMs": 4_000, "process": 2 }
            })),
            error: false,
        }),
    );
    run.items =
        vec![Item::Tool(Box::new(card_a)), Item::Tool(Box::new(card_b))];
    state.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
    state.navigate_workspace(Route::Run(RunId("run-dup".into())));
    install_tools_root(&mut state);
    state.take_workspace_events();

    let mut runner = RuneScreenRunner::new(state, (1280.0, 844.0));

    // Verify per-call_id marks and receipts did not collide despite identical names.
    let mark_a = find_by_key(&runner, "mark-call-a").expect("mark-call-a");
    assert_eq!(mark_a.role, "mark");
    assert_eq!(mark_a.label.as_deref(), Some("working"));

    let mark_b = find_by_key(&runner, "mark-call-b").expect("mark-call-b");
    assert_eq!(mark_b.role, "mark");
    assert_eq!(mark_b.label.as_deref(), Some("none"));

    let receipt_b =
        find_by_key(&runner, "receipt-call-b").expect("receipt-call-b");
    assert_eq!(receipt_b.role, "receipt");
    assert_eq!(receipt_b.label.as_deref(), Some("exit 0 · 4 s"));

    // Verify CARD_STAT rendered with STAT_PLUGIN owner.
    let stat_b =
        find_by_key(&runner, "tool-stat-call-b-0").expect("tool-stat-call-b-0");
    assert_eq!(stat_b.role, "status");
    assert!(
        stat_b
            .label
            .as_deref()
            .is_some_and(|l| l.contains(STAT_PLUGIN) && l.contains("12 passed"))
    );

    // Expand only call-b (second button with label "exec_command cargo test").
    let toggle_buttons: Vec<ElementInfo> = runner
        .elements()
        .into_iter()
        .filter(|el| {
            !el.exiting
                && el.role == "button"
                && el.label.as_deref() == Some("exec_command cargo test")
        })
        .collect();
    assert_eq!(toggle_buttons.len(), 2);
    runner
        .click(toggle_buttons[1].key.as_deref().unwrap())
        .unwrap();

    assert!(
        find_by_key(&runner, "tool-body-call-b").is_some(),
        "call-b body should be expanded"
    );
    assert!(
        find_by_key(&runner, "tool-body-call-a").is_none(),
        "call-a body must remain collapsed"
    );

    // Trigger host refresh and verify call-b expansion survives.
    let mut refreshed = runner
        .state()
        .with_workspace(|ws| ws.synced.runs[0].clone());
    refreshed.items.push(Item::Text("refresh tick".into()));
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(refreshed)), 2);
    runner.settle();
    assert!(
        find_by_key(&runner, "tool-body-call-b").is_some(),
        "call-b expansion must survive host refresh"
    );

    // Verify CARD action, CARD body, CARD_BADGE, and CARD_BODY emit exact PluginAct owners.
    let checks = [
        ("Card Quick Act call-b", CARD_PLUGIN, "card_quick_act"),
        ("Card Body Act call-b", CARD_PLUGIN, "card_body_act"),
        ("Badge Act call-b", BADGE_PLUGIN, "badge_act"),
        ("Extra Body Act call-b", BODY_PLUGIN, "extra_body_act"),
    ];
    for (label, expected_owner, expected_action) in checks {
        runner.state_mut().take_workspace_events();
        let key = find_button(&runner, label)
            .unwrap_or_else(|| panic!("missing button {label}"))
            .key
            .unwrap();
        runner.click(&key).unwrap();
        let events = runner.state_mut().take_workspace_events();
        assert_eq!(events.len(), 1, "expected single event for {label}");
        match &events[0] {
            WorkspaceEvent::PluginAct { plugin, action, .. } => {
                assert_eq!(plugin, expected_owner);
                assert_eq!(
                    action.get("owner").and_then(Value::as_str),
                    Some(expected_owner)
                );
                assert_eq!(
                    action.get("action").and_then(Value::as_str),
                    Some(expected_action)
                );
            }
            other => panic!("expected PluginAct for {label}, got {other:?}"),
        }
    }
}

#[test]
fn client_transcript_tools_isolates_provider_withdrawal_cross_run_late_updates_and_dropped_output()
 {
    install_test_plugins(ToolFixtures {
        show_card: true,
        show_badge: false,
        show_body: false,
        show_stat: false,
        panic_card: true,
    });
    let mut state = workspace(1280.0);
    let mut run_one =
        RunView::new(RunId("run-1".into()), "Run One", "coder", "model")
            .in_project("work", "work");
    let mut dropped_card = tool_card(
        "call-dropped",
        "custom_tool",
        "secret-op",
        ToolState::Done {
            summary: Some("ok".into()),
        },
        Some(CallResult {
            text: "TOP-SECRET-UNFILTERED-OUTPUT".into(),
            details: None,
            error: false,
        }),
    );
    dropped_card.dropped = Some(Dropped::Result);

    let broken_card = tool_card(
        "call-broken",
        "exec_command",
        "broken cmd",
        ToolState::Done {
            summary: Some("done".into()),
        },
        None,
    );
    let live_card = tool_card(
        "call-live",
        "exec_command",
        "healthy cmd",
        ToolState::Done {
            summary: Some("ok".into()),
        },
        None,
    );
    run_one.items = vec![
        Item::Tool(Box::new(dropped_card)),
        Item::Tool(Box::new(broken_card)),
        Item::Tool(Box::new(live_card)),
    ];

    let mut run_two =
        RunView::new(RunId("run-2".into()), "Run Two", "coder", "model")
            .in_project("work", "work");
    run_two.items = vec![Item::Tool(Box::new(tool_card(
        "call-r2",
        "custom_tool",
        "run-2-cmd",
        ToolState::Done {
            summary: Some("done".into()),
        },
        Some(CallResult {
            text: "run-2-output".into(),
            details: None,
            error: false,
        }),
    )))];

    state.apply_host_update(&HostUpdate::Run(Box::new(run_one)), 1);
    state.apply_host_update(&HostUpdate::Run(Box::new(run_two)), 2);
    state.navigate_workspace(Route::Run(RunId("run-1".into())));
    state.toggle_card("run-1", "call-live");
    install_tools_root(&mut state);
    state.take_workspace_events();

    let mut runner = RuneScreenRunner::new(state, (1280.0, 844.0));

    // Dropped card never leaks unfiltered private output.
    assert!(!has_text_substr(&runner, "TOP-SECRET-UNFILTERED-OUTPUT"));
    // Panicking card does not prevent healthy card from rendering.
    assert!(find_by_key(&runner, "mark-call-live").is_some());
    assert!(find_by_key(&runner, "tool-body-call-live").is_some());

    // Capture scoped fetch key for run-1 call-live.
    let run1_fetch_key = {
        let fetches = runner.state().pending_fetches.lock().unwrap();
        fetches
            .iter()
            .find(|(p, k, _)| p == CARD_PLUGIN && k.starts_with(FETCH_PREFIX))
            .map(|(_, k, _)| k.clone())
            .expect("expected scoped fetch for run-1 call-live")
    };
    assert!(crate::shell::accepts_scoped_plugin_fetch(
        runner.state(),
        CARD_PLUGIN,
        &run1_fetch_key
    ));

    // Withdraw provider -> stale fetch key must be rejected.
    FIXTURES.lock().unwrap().show_card = false;
    runner.settle();
    assert!(
        !crate::shell::accepts_scoped_plugin_fetch(
            runner.state(),
            CARD_PLUGIN,
            &run1_fetch_key
        ),
        "withdrawn card plugin fetch must be rejected"
    );

    // Switch to run-2 -> run-1 content and late fetch must not leak.
    runner
        .state_mut()
        .navigate_workspace(Route::Run(RunId("run-2".into())));
    runner.settle();
    assert!(!has_text_substr(&runner, "healthy cmd"));
    assert!(find_by_key(&runner, "mark-call-r2").is_some());
    assert!(
        !crate::shell::accepts_scoped_plugin_fetch(
            runner.state(),
            CARD_PLUGIN,
            &run1_fetch_key
        ),
        "cross-run late fetch for run-1 must be rejected on run-2"
    );
}

#[test]
fn client_transcript_tools_background_commands_mark_and_receipt_parity() {
    install_test_plugins(ToolFixtures {
        show_card: true,
        show_badge: false,
        show_body: false,
        show_stat: false,
        panic_card: false,
    });
    let mut state = workspace(1440.0);
    let mut run =
        RunView::new(RunId("run-bg".into()), "BG Run", "coder", "model")
            .in_project("work", "work");
    let bg1 = tool_card(
        "bg1",
        "exec_command",
        "nix build .#heiko",
        ToolState::Done { summary: None },
        Some(CallResult {
            text: "done".into(),
            details: Some(json!({
                "term": { "status": "exited", "exitCode": 0, "elapsedMs": 12_400, "process": 3 }
            })),
            error: false,
        }),
    );
    let bg2 = tool_card(
        "bg2",
        "exec_command",
        "nix build .#heiko-phone",
        ToolState::Done { summary: None },
        Some(CallResult {
            text: "failed".into(),
            details: Some(json!({
                "term": { "status": "exited", "exitCode": 1, "elapsedMs": 125_000, "process": 5 }
            })),
            error: false,
        }),
    );
    let bg3 = tool_card(
        "bg3",
        "exec_command",
        "nix flake check",
        ToolState::Done { summary: None },
        Some(CallResult {
            text: "evaluating…".into(),
            details: Some(json!({
                "term": { "status": "running", "exitCode": null, "elapsedMs": 10_000, "process": 7 }
            })),
            error: false,
        }),
    );
    run.items = vec![
        Item::Tool(Box::new(bg1)),
        Item::Tool(Box::new(bg2)),
        Item::Tool(Box::new(bg3)),
    ];
    state.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
    state.navigate_workspace(Route::Run(RunId("run-bg".into())));
    install_tools_root(&mut state);

    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
    for (width, height) in [(1440.0_f32, 900.0_f32), (390.0, 844.0)] {
        runner.resize(width, height);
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
                receipt.rect[0] >= 0.0
                    && receipt.rect[0] + receipt.rect[2] <= width + 1.0,
                "{call} receipt overflows {width}: {:?}",
                receipt.rect
            );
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
}
