//! A phone with no plugins of its own (ADR 0046): it learns the
//! computer's from its catalog, draws their views as the computer sends
//! them, sends their clicks to the computer, carries out what comes back
//! for it, and folds none of their records. A process of its own, as a
//! phone is: it installs no plugins, so it has none.

use std::{cell::RefCell, rc::Rc};

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, size};
use serde_json::json;
use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    PluginStatus,
    PointCx as _,
    Request,
    points::{self, AtRun},
    tree::{Kind, Node},
    wire::{Built, Contributed, View},
};
use heiko_ui_remote::{
    Workspace,
    catalog::{Catalog, PluginInfo, Repo},
    plugins,
    route::Route,
    update::HostUpdate,
    view::RunView,
    workspace::WorkspaceEvent,
};

const REPO: &str = "heiko-agent";
const GOAL: &str = "heiko-goal";

fn run_id() -> RunId {
    RunId("main".into())
}

fn catalog() -> Catalog {
    Catalog {
        plugins: vec![PluginInfo {
            name: GOAL.into(),
            description: "Goals".into(),
            reach: heiko_ui_plugin::Reach {
                seams: Vec::new(),
                ..Default::default()
            },
            spend: 0.0,
            page: None,
            group: Default::default(),
            note: None,
            entries: Vec::new(),
            settings: false,
            ui: true,
            rewrites_keep_transcript: false,
            accent: None,
        }],
        repos: vec![Repo {
            name: REPO.into(),
            main: Some(run_id()),
            ..Default::default()
        }],
        ..Default::default()
    }
}

type Events = Rc<RefCell<Vec<WorkspaceEvent>>>;

fn open(
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, VisualTestContext, Events) {
    cx.update(heiko_ui_remote::init);
    let run = RunView::new(run_id(), "main", "coder", "gpt-5.5").in_repo(REPO);
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", vec![run], catalog(), window, cx)
    });
    let workspace = window.root(cx).unwrap();
    let events = Events::default();
    let seen = events.clone();
    cx.update(|cx| {
        cx.subscribe(&workspace, move |_, event: &WorkspaceEvent, _| {
            seen.borrow_mut().push(event.clone())
        })
        .detach()
    });
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    cx.simulate_resize(size(gpui::px(1440.), gpui::px(900.)));
    workspace.update(&mut cx, |ws, cx| {
        ws.draw_remote_views();
        ws.navigate(Route::Run(run_id()), cx);
    });
    cx.run_until_parked();
    (workspace, cx, events)
}

fn status() -> PluginStatus {
    PluginStatus {
        name: GOAL.into(),
        state: "it ships · 0 of 3".into(),
        tone: Default::default(),
    }
}

/// What the computer would answer for each view the phone asked about:
/// goal's line and its banner with a Pause button, nothing elsewhere.
fn answer(asked: &[heiko_ui_plugin::wire::ViewKey]) -> HostUpdate {
    let answers = asked
        .iter()
        .map(|key| {
            let out = match &key.view {
                View::Point { point, .. } if point == points::STATUS.name => {
                    Some(serde_json::to_value(status()).unwrap())
                }
                View::Point { point, .. }
                    if point == points::RUN_BANNER.name =>
                {
                    Some(
                        serde_json::to_value(Node::Button {
                            label: "Pause".into(),
                            action: "act".into(),
                            args: json!("Pause"),
                            kind: Kind::Secondary,
                            icon: None,
                            size: Default::default(),
                            wide: false,
                            detail: None,
                        })
                        .unwrap(),
                    )
                }
                _ => None,
            };
            let outs = out
                .map(|out| Contributed {
                    plugin: GOAL.into(),
                    out,
                })
                .into_iter()
                .collect();
            (key.clone(), Built::Outs { outs })
        })
        .collect();
    HostUpdate::Views { answers }
}

#[gpui::test]
fn a_phone_without_plugins_draws_and_acts_through_the_computer(
    cx: &mut TestAppContext,
) {
    let (workspace, mut cx, events) = open(cx);
    let asked: Vec<_> = events
        .borrow()
        .iter()
        .filter_map(|event| match event {
            WorkspaceEvent::AskViews(keys) => Some(keys.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    let at = |ws: &Workspace| AtRun {
        run: ws.run(&run_id()).unwrap().info(),
    };
    let (place, layout) = workspace
        .read_with(&cx, |ws, _| (at(ws).wire().unwrap(), ws.view_layout()));
    let point = |point: &str| heiko_ui_plugin::wire::ViewKey {
        view: View::Point {
            point: point.to_owned(),
            at: place.clone(),
        },
        layout,
    };
    assert!(
        asked.contains(&point(points::RUN_BANNER.name)),
        "it asks for the run's banners: {asked:?}"
    );

    // The status line, drawn without an answer, is asked for once the
    // frame ends: the phone keeps answers only to what it asked.
    events.borrow_mut().clear();
    workspace.update(&mut cx, |ws, cx| {
        let at = at(ws);
        ws.contributions_named(points::STATUS, |_| Some(&at));
        ws.ask_for_views(cx);
    });
    let mut keys = asked.clone();
    keys.extend(
        events
            .borrow()
            .iter()
            .filter_map(|event| match event {
                WorkspaceEvent::AskViews(keys) => Some(keys.clone()),
                _ => None,
            })
            .flatten(),
    );
    assert!(keys.contains(&point(points::STATUS.name)), "{keys:?}");

    // The computer's answer is what it draws, under plugins it has no
    // code of.
    workspace.update(&mut cx, |ws, cx| ws.apply(answer(&keys), cx));
    cx.run_until_parked();
    let lines = workspace.read_with(&cx, |ws, _| {
        let at = at(ws);
        ws.contributions_named(points::STATUS, |_| Some(&at))
    });
    assert_eq!(lines, [(GOAL, status())]);

    // Its banner's button goes to the computer, as goal's action.
    events.borrow_mut().clear();
    let pause = cx.debug_bounds("button:Pause").expect("the banner draws");
    cx.simulate_click(pause.center(), Modifiers::none());
    cx.run_until_parked();
    let call = events.borrow().iter().find_map(|event| match event {
        WorkspaceEvent::PluginCall {
            id,
            plugin,
            origin,
            call,
            ..
        } => Some((*id, plugin.clone(), origin.clone(), call.clone())),
        _ => None,
    });
    let Some((id, plugin, origin, call)) = call else {
        panic!("no call went: {:?}", events.borrow());
    };
    assert_eq!(plugin, GOAL);
    assert_eq!(origin.run, Some(run_id()));
    assert_eq!(
        call,
        plugins::PluginCall::Action {
            action: "act".into(),
            args: json!("Pause"),
        }
    );

    // What comes back for its call is carried out here; another's is not.
    let back = |id| HostUpdate::Called {
        id,
        plugin: GOAL.into(),
        requests: vec![Request::Composer("/goal it ships".into())],
    };
    workspace.update(&mut cx, |ws, cx| ws.apply(back(id.wrapping_add(1)), cx));
    assert_eq!(
        workspace.read_with(&cx, |ws, cx| ws.composer_text(cx).to_owned()),
        ""
    );
    workspace.update(&mut cx, |ws, cx| ws.apply(back(id), cx));
    assert_eq!(
        workspace.read_with(&cx, |ws, cx| ws.composer_text(cx).to_owned()),
        "/goal it ships"
    );

    // It folds none of the plugin's records: the computer has its state.
    workspace.update(&mut cx, |ws, cx| {
        ws.apply(
            HostUpdate::PluginFold {
                run: run_id(),
                plugin: GOAL.into(),
                body: json!({ "kind": "paused" }),
            },
            cx,
        )
    });
    let states = workspace
        .read_with(&cx, |ws, _| ws.run(&run_id()).unwrap().plugin_states.len());
    assert_eq!(states, 0);
}

/// A phone that reaches the computer again asks again for every view it
/// draws: what the computer pushed while it was away went to nobody,
/// and a phone that came back from its last message gets no snapshot
/// to ask after. Found by `heiko-ui`'s plugins model.
#[gpui::test]
fn a_phone_that_comes_back_asks_again_for_what_it_draws(
    cx: &mut TestAppContext,
) {
    use heiko_ui_remote::pairing::{Computer, PairingUpdate};

    let (workspace, mut cx, events) = open(cx);
    let asked: Vec<_> = events
        .borrow()
        .iter()
        .filter_map(|event| match event {
            WorkspaceEvent::AskViews(keys) => Some(keys.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    assert!(!asked.is_empty(), "it asks for what it draws");
    workspace.update(&mut cx, |ws, cx| ws.apply(answer(&asked), cx));
    cx.run_until_parked();
    events.borrow_mut().clear();

    let computer = Computer {
        name: "desk".into(),
        address: heiko_remote::Address {
            host: "100.84.12.7".into(),
            port: heiko_remote::Address::DEFAULT_PORT,
        },
        fingerprint: heiko_remote::Fingerprint([7; 32]),
        via: None,
    };
    workspace.update(&mut cx, |ws, cx| {
        ws.update_pairing(PairingUpdate::Connected(computer), cx)
    });
    cx.run_until_parked();
    let again: Vec<_> = events
        .borrow()
        .iter()
        .filter_map(|event| match event {
            WorkspaceEvent::AskViews(keys) => Some(keys.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    for key in &asked {
        assert!(again.contains(key), "{key:?} is not asked again: {again:?}");
    }
}

/// A pluginless phone receives live `PluginFolded` effects from the
/// computer and applies them without running plugin code, keeping
/// `run.items`, card marks/anchors/cuts/drops, and `AtKey` indices
/// identical to the computer.
#[gpui::test]
fn phone_without_plugins_applies_host_fold_effects_and_keeps_atkey_indices(
    cx: &mut TestAppContext,
) {
    use heiko_agent::event::RunEvent;
    use heiko_ui_plugin::{CardMark, Dropped, OutputCut, PluginValue};
    use heiko_ui_remote::view::{FoldEffect, Item, ToolState};

    let (workspace, mut cx, _events) = open(cx);
    workspace.update(&mut cx, |ws, cx| {
        ws.apply(
            HostUpdate::Event(RunEvent::ToolStart {
                run: run_id(),
                call_id: "c1".into(),
                tool: "exec_command".into(),
                args: json!({ "cmd": "ls" }),
                parent: None,
            }),
            cx,
        );
        ws.apply(
            HostUpdate::PluginFolded {
                run: run_id(),
                plugin: GOAL.into(),
                state: Some(PluginValue::from_json(json!({ "paused": true }))),
                effects: vec![
                    FoldEffect::Transcript {
                        key: "anchor-1".into(),
                    },
                    FoldEffect::Attach {
                        call_id: "c1".into(),
                        key: "card-note".into(),
                    },
                    FoldEffect::Mark {
                        call_id: "c1".into(),
                        mark: CardMark::Flagged,
                    },
                    FoldEffect::Dropped {
                        call_id: "c1".into(),
                        dropped: Dropped::Result,
                    },
                    FoldEffect::Cut {
                        call_id: "c1".into(),
                        cut: OutputCut {
                            kept: 5,
                            lines: 40,
                            archive: "out.txt".into(),
                            tokens_before: 100,
                            tokens_after: 20,
                            cost: 0.0,
                        },
                    },
                    FoldEffect::Rewrite {
                        key: "rw-1".into(),
                    },
                ],
            },
            cx,
        );
        ws.apply(
            HostUpdate::Event(RunEvent::ContextRewritten {
                run: run_id(),
                plugin: GOAL.into(),
                tokens_before: 100,
                tokens_after: 40,
                trigger: heiko_agent::plugin::Trigger::TurnEnd,
            }),
            cx,
        );
    });
    workspace.read_with(&cx, |ws, _| {
        let run = ws.run(&run_id()).unwrap();
        assert_eq!(
            run.plugin_states.get(GOAL),
            Some(&PluginValue::from_json(json!({ "paused": true })))
        );
        assert!(run.items.iter().any(|item| matches!(
            item,
            Item::Anchor { plugin, key } if plugin == GOAL && key == "anchor-1"
        )));
        assert!(run.items.iter().any(|item| matches!(
            item,
            Item::Rewrite { plugin, key: Some(k), .. } if plugin == GOAL && k == "rw-1"
        )));
        let card = run.tool("c1").unwrap();
        assert_eq!(card.anchors, vec![(GOAL.to_owned(), "card-note".into())]);
        assert!(matches!(card.state, ToolState::Flagged { ref plugin } if plugin == GOAL));
        assert!(card.dropped.is_some());
        assert!(card.cut.is_some());
    });
}

/// Opening an existing run that already has a pane (`fresh > 0`) must
/// not auto-open the full-screen pane on the phone when `HostUpdate::Views`
/// arrives for the first time; only a later increase in `fresh` opens it.
#[gpui::test]
fn phone_does_not_auto_open_existing_pane_on_first_views_answer(
    cx: &mut TestAppContext,
) {
    use heiko_ui_plugin::points::PaneView;

    let (workspace, mut cx, events) = open(cx);
    let pane_key = events
        .borrow()
        .iter()
        .filter_map(|event| match event {
            WorkspaceEvent::AskViews(keys) => Some(keys.clone()),
            _ => None,
        })
        .flatten()
        .find(|key| {
            matches!(
                &key.view,
                View::Point { point, .. } if point == points::PANE.name
            )
        })
        .expect("phone asks for PANE view");
    assert!(
        !workspace.read_with(&cx, |ws, _| ws.pane_is_open(&run_id())),
        "closed before views arrive"
    );

    let send_pane = |fresh: u64| HostUpdate::Views {
        answers: vec![(
            pane_key.clone(),
            Built::Outs {
                outs: vec![Contributed {
                    plugin: GOAL.into(),
                    out: serde_json::to_value(PaneView {
                        title: "Plan".into(),
                        fresh,
                        body: Node::text("step 1"),
                    })
                    .unwrap(),
                }],
            },
        )],
    };

    // First answer arrives with fresh = 3: must NOT auto-open.
    workspace.update(&mut cx, |ws, cx| ws.apply(send_pane(3), cx));
    cx.run_until_parked();
    assert!(
        !workspace.read_with(&cx, |ws, _| ws.pane_is_open(&run_id())),
        "existing pane must stay closed on first open"
    );

    // Later update raises fresh to 4: MUST auto-open now.
    workspace.update(&mut cx, |ws, cx| ws.apply(send_pane(4), cx));
    cx.run_until_parked();
    assert!(
        workspace.read_with(&cx, |ws, _| ws.pane_is_open(&run_id())),
        "newer pane update must open the pane"
    );
}

/// A phone click whose `on_action` emits a sync window request AND an
/// async `Request::Act` whose `PluginReply` later emits a second
/// `HostUpdate::Called` must carry out BOTH callbacks.
#[gpui::test]
fn phone_keeps_multi_step_plugin_call_alive_for_async_reply(
    cx: &mut TestAppContext,
) {
    let (workspace, mut cx, events) = open(cx);
    let asked: Vec<_> = events
        .borrow()
        .iter()
        .filter_map(|event| match event {
            WorkspaceEvent::AskViews(keys) => Some(keys.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    workspace.update(&mut cx, |ws, cx| ws.apply(answer(&asked), cx));
    cx.run_until_parked();

    events.borrow_mut().clear();
    let pause = cx.debug_bounds("button:Pause").expect("the banner draws");
    cx.simulate_click(pause.center(), Modifiers::none());
    cx.run_until_parked();
    let id = events
        .borrow()
        .iter()
        .find_map(|event| match event {
            WorkspaceEvent::PluginCall { id, .. } => Some(*id),
            _ => None,
        })
        .expect("call emitted");

    // Step 1: sync Called from on_action.
    workspace.update(&mut cx, |ws, cx| {
        ws.apply(
            HostUpdate::Called {
                id,
                plugin: GOAL.into(),
                requests: vec![Request::Composer("first".into())],
            },
            cx,
        );
    });
    assert_eq!(
        workspace.read_with(&cx, |ws, cx| ws.composer_text(cx).to_owned()),
        "first"
    );

    // Step 2: async Called from PluginReply for the same call id.
    workspace.update(&mut cx, |ws, cx| {
        ws.apply(
            HostUpdate::Called {
                id,
                plugin: GOAL.into(),
                requests: vec![Request::Composer("after-reply".into())],
            },
            cx,
        );
    });
    assert_eq!(
        workspace.read_with(&cx, |ws, cx| ws.composer_text(cx).to_owned()),
        "after-reply"
    );
}

/// Host broadcasts (`Dropped`, `LandingFinished`, failed sub-agent `RunEnd`)
/// must not echo `CloseRun` back to the host from a phone, and dropping an
/// unrelated child run must not hijack the phone's current route.
#[gpui::test]
fn phone_does_not_echo_close_run_or_get_hijacked_by_other_dropped_run(
    cx: &mut TestAppContext,
) {
    use heiko_ui_remote::view::Origin;

    let (workspace, mut cx, events) = open(cx);
    let fork = RunId("fork-1".into());
    workspace.update(&mut cx, |ws, cx| {
        let child = RunView::new(fork.clone(), "fork", "coder", "gpt-5.5")
            .in_repo(REPO)
            .with_origin(Origin::Fork {
                from: run_id(),
                turn: 0,
            });
        ws.apply(HostUpdate::History(vec![child]), cx);
        ws.navigate(Route::Home, cx);
    });
    cx.run_until_parked();
    events.borrow_mut().clear();

    // Computer drops `fork-1` while phone is on `Route::Home`.
    workspace.update(&mut cx, |ws, cx| {
        ws.apply(
            HostUpdate::Dropped {
                run: fork.clone(),
                result: Ok(()),
            },
            cx,
        );
    });
    cx.run_until_parked();

    assert_eq!(
        workspace.read_with(&cx, |ws, _| ws.route().clone()),
        Route::Home,
        "phone on Home must not be hijacked to parent run"
    );
    assert!(
        !events
            .borrow()
            .iter()
            .any(|event| matches!(event, WorkspaceEvent::CloseRun { .. })),
        "phone must not echo CloseRun back to host: {:?}",
        events.borrow()
    );
}

/// `compact()` and `screen_width()` agree with `render()` when zoomed in.
#[gpui::test]
fn phone_zoom_stays_consistent_across_compact_and_screen_width(
    cx: &mut TestAppContext,
) {
    let (workspace, mut cx, _events) = open(cx);
    // Width 800px at zoom 1.0 -> desktop (>= PHONE_MAX = 720px).
    cx.simulate_resize(size(gpui::px(800.), gpui::px(900.)));
    cx.run_until_parked();
    assert!(!workspace.read_with(&cx, |ws, _| ws.compact()));

    // Zoom in 3 steps (+0.3 -> 1.3): 800 / 1.3 < 720 -> compact!
    workspace.update(&mut cx, |ws, cx| ws.zoom_by(3, cx));
    cx.run_until_parked();
    workspace.read_with(&cx, |ws, _| {
        assert!(ws.compact(), "800 / zoom < 720 must be compact");
        assert_eq!(ws.screen_width(), gpui::px(800.));
    });
}
