use heiko_ui_client::{
    ContributionId,
    PackageId,
    RecordId,
    plan::{
        Alignment,
        ButtonVariant,
        Limits,
        NodeKey,
        Spacing,
        SplitSide,
        Surface,
        TextHierarchy,
    },
};
use heiko_ui_data::theme::{Palette, Type};
use heiko_ui_kit_rune::theme::Theme;
use rune::{Cx, Env, Runtime, col, row};

use super::{
    marks::named_mark,
    tests::{StaticPlanFixture, Target, owner, static_plan_view, test_draw},
    *,
};

#[test]
fn client_done_and_idle_status_marks_have_distinct_colors() {
    fn mark_view(name: &&'static str, _: &mut Cx<&'static str>) -> El {
        let theme = Theme::heiko();
        row().items_start().child(
            named_mark(name, 18.0, &theme)
                .unwrap_or_else(|| panic!("missing mark {name}"))
                .key("mark"),
        )
    }

    let capture = |name: &'static str| {
        let mut runtime =
            Runtime::new(name, mark_view, (64.0, 64.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        runtime
            .capture_subtree_pixels("mark")
            .unwrap()
            .to_rgba()
            .unwrap()
            .2
    };

    let done_pixels = capture("done");
    let idle_pixels = capture("stopped");
    assert_ne!(
        done_pixels, idle_pixels,
        "done (State::Met) mark must visually differ from stopped (State::Idle)"
    );
    let has_green = done_pixels.as_chunks::<4>().0.iter().any(|rgba| {
        rgba[3] > 200 && rgba[1] > rgba[0] + 20 && rgba[1] > rgba[2] + 20
    });
    assert!(
        has_green,
        "done (State::Met) mark should render with green fill"
    );
}

#[test]
fn client_spinner_icon_animates_and_matches_agent_icon_button_height() {
    struct RailState {
        registry: Registry<Target>,
        mount: MountId,
        bindings: BTreeMap<BindingRef, LocalControl>,
        plan: Plan,
    }

    fn rail_view(state: &RailState, cx: &mut Cx<RailState>) -> El {
        test_draw(
            &state.registry,
            state.mount,
            &state.bindings,
            Rc::new(|_: &mut RailState, _, _| {}),
            cx.window_size().0,
        )
        .render(&state.plan)
        .unwrap()
        .view
    }

    let build_state = |icon: &str| {
        let mut registry = Registry::default();
        let mount = registry.mount(owner("rail")).unwrap();
        let key = LocalControl {
            key: NodeKey("open".to_owned()),
            entity: Some(RecordId::new("agent-1")),
        };
        registry
            .paint(
                mount,
                [(
                    key.clone(),
                    Target {
                        id: "a",
                        revision: "1",
                    },
                )],
            )
            .unwrap();
        let bindings = BTreeMap::from([(BindingRef(1), key)]);
        let plan = Plan::new(
            Node::Split {
                width: 220,
                side: SplitSide::Left,
                rail: Box::new(Node::Row {
                    key: Some(NodeKey("row".to_owned())),
                    children: vec![Node::Styled {
                        style: Style {
                            icon: Some(icon.to_owned()),
                            grow: Some(true),
                            selected: Some(true),
                            ..Default::default()
                        },
                        content: Box::new(Node::Button {
                            key: NodeKey("open".to_owned()),
                            label: "CEO".to_owned(),
                            binding: BindingRef(1),
                        }),
                    }],
                }),
                content: Box::new(Node::Text {
                    key: None,
                    text: "Main".to_owned(),
                }),
            },
            Limits::default(),
        )
        .unwrap();
        RailState {
            registry,
            mount,
            bindings,
            plan,
        }
    };

    let run_frame = |icon: &'static str| {
        let mut runtime = Runtime::new(
            build_state(icon),
            rail_view,
            (960.0, 400.0),
            Env::new(true, 1.0),
        );
        heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
        let wants_next = runtime.frame(0.0);
        let btn_h = runtime
            .elements()
            .iter()
            .find(|el| el.label.as_deref() == Some("CEO"))
            .expect("CEO button")
            .rect[3];
        (wants_next, btn_h)
    };

    let (idle_animates, idle_h) = run_frame("agent");
    let (working_animates, working_h) = run_frame("spinner");

    assert!(
        !idle_animates,
        "static agent icon should not request frames"
    );
    assert!(
        working_animates,
        "spinner icon must render animated working_spinner requesting frames"
    );
    assert_eq!(
        idle_h, working_h,
        "spinner and agent icon must produce identical sidebar row heights"
    );
}

#[test]
fn client_ghost_selected_button_renders_raised_pill_fill() {
    for grow in [None, Some(true)] {
        let mut registry = Registry::<Target>::default();
        let mount = registry.mount(owner("ghost")).unwrap();
        let sel_ctrl = LocalControl {
            key: NodeKey("sel".into()),
            entity: None,
        };
        let unsel_ctrl = LocalControl {
            key: NodeKey("unsel".into()),
            entity: None,
        };
        registry
            .paint(
                mount,
                [
                    (
                        sel_ctrl.clone(),
                        Target {
                            id: "sel",
                            revision: "r1",
                        },
                    ),
                    (
                        unsel_ctrl.clone(),
                        Target {
                            id: "unsel",
                            revision: "r1",
                        },
                    ),
                ],
            )
            .unwrap();
        let sel_id =
            control_id(&registry.control_key(mount, &sel_ctrl).unwrap());
        let unsel_id =
            control_id(&registry.control_key(mount, &unsel_ctrl).unwrap());
        let bindings = BTreeMap::from([
            (BindingRef(1), sel_ctrl),
            (BindingRef(2), unsel_ctrl),
        ]);
        let plan = Plan::new(
            Node::Stack {
                key: None,
                children: vec![
                    Node::Row {
                        key: None,
                        children: vec![Node::Styled {
                            style: Style {
                                variant: Some(ButtonVariant::Ghost),
                                selected: Some(true),
                                grow,
                                ..Style::default()
                            },
                            content: Box::new(Node::Button {
                                key: NodeKey("sel".into()),
                                label: "Details".into(),
                                binding: BindingRef(1),
                            }),
                        }],
                    },
                    Node::Row {
                        key: None,
                        children: vec![Node::Styled {
                            style: Style {
                                variant: Some(ButtonVariant::Ghost),
                                selected: Some(false),
                                grow,
                                ..Style::default()
                            },
                            content: Box::new(Node::Button {
                                key: NodeKey("unsel".into()),
                                label: "Details".into(),
                                binding: BindingRef(2),
                            }),
                        }],
                    },
                ],
            },
            Limits::default(),
        )
        .unwrap();
        let mut runtime = Runtime::new(
            StaticPlanFixture {
                registry,
                mount,
                bindings,
                plan,
                width: 400.0,
            },
            static_plan_view,
            (400.0, 200.0),
            Env::new(true, 1.0),
        );
        heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
        runtime.frame(0.0);
        let (_, _, sel_px) = runtime
            .capture_subtree_pixels(&sel_id)
            .unwrap()
            .to_rgba()
            .unwrap();
        let (_, _, unsel_px) = runtime
            .capture_subtree_pixels(&unsel_id)
            .unwrap()
            .to_rgba()
            .unwrap();
        assert_ne!(
            sel_px, unsel_px,
            "selected ghost button (grow={grow:?}) must render raised pill fill"
        );
        let opaque_count = sel_px
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|rgba| rgba[3] > 200)
            .count();
        let total_px = sel_px.len() / 4;
        assert!(
            opaque_count * 2 > total_px,
            "selected ghost button (grow={grow:?}) should have opaque raised background fill"
        );
    }
}

#[test]
fn client_rail_segmented_sizes_to_content_and_caption_wraps() {
    let mut registry = Registry::<Target>::default();
    let mount = registry.mount(owner("rail-primitives")).unwrap();
    let off_ctrl = LocalControl {
        key: NodeKey("seg-off".into()),
        entity: None,
    };
    let on_ctrl = LocalControl {
        key: NodeKey("seg-on".into()),
        entity: None,
    };
    registry
        .paint(
            mount,
            [
                (
                    off_ctrl.clone(),
                    Target {
                        id: "off",
                        revision: "r1",
                    },
                ),
                (
                    on_ctrl.clone(),
                    Target {
                        id: "on",
                        revision: "r1",
                    },
                ),
            ],
        )
        .unwrap();
    let off_id = control_id(&registry.control_key(mount, &off_ctrl).unwrap());
    let on_id = control_id(&registry.control_key(mount, &on_ctrl).unwrap());
    let bindings =
        BTreeMap::from([(BindingRef(1), off_ctrl), (BindingRef(2), on_ctrl)]);
    let long_caption = "Checks each repository before landing changes to keep branches clean and verifiable.";
    let plan = Plan::new(
        Node::Header {
            header: Box::new(Node::Row {
                key: None,
                children: vec![Node::Styled {
                    style: Style {
                        text: Some(TextHierarchy::Caption),
                        ..Style::default()
                    },
                    content: Box::new(Node::Text {
                        key: None,
                        text: "Workspace / Models".into(),
                    }),
                }],
            }),
            content: Box::new(Node::Split {
                width: 244,
                side: SplitSide::Left,
                rail: Box::new(Node::Stack {
                    key: None,
                    children: vec![
                        Node::Styled {
                            style: Style {
                                surface: Some(Surface::Segmented),
                                ..Style::default()
                            },
                            content: Box::new(Node::Row {
                                key: None,
                                children: vec![
                                    Node::Styled {
                                        style: Style {
                                            variant: Some(
                                                ButtonVariant::Segment,
                                            ),
                                            selected: Some(true),
                                            ..Style::default()
                                        },
                                        content: Box::new(Node::Button {
                                            key: NodeKey("seg-off".into()),
                                            label: "Off".into(),
                                            binding: BindingRef(1),
                                        }),
                                    },
                                    Node::Styled {
                                        style: Style {
                                            variant: Some(
                                                ButtonVariant::Segment,
                                            ),
                                            selected: Some(false),
                                            ..Style::default()
                                        },
                                        content: Box::new(Node::Button {
                                            key: NodeKey("seg-on".into()),
                                            label: "On".into(),
                                            binding: BindingRef(2),
                                        }),
                                    },
                                ],
                            }),
                        },
                        Node::Styled {
                            style: Style {
                                text: Some(TextHierarchy::Caption),
                                ..Style::default()
                            },
                            content: Box::new(Node::Text {
                                key: None,
                                text: long_caption.into(),
                            }),
                        },
                    ],
                }),
                content: Box::new(Node::Text {
                    key: None,
                    text: "Main".into(),
                }),
            }),
        },
        Limits::default(),
    )
    .unwrap();
    let mut runtime = Runtime::new(
        StaticPlanFixture {
            registry,
            mount,
            bindings,
            plan,
            width: 1200.0,
        },
        static_plan_view,
        (1200.0, 600.0),
        Env::new(true, 1.0),
    );
    heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
    runtime.frame(0.0);
    let elements = runtime.elements();
    let off_rect = elements
        .iter()
        .find(|el| el.key.as_deref() == Some(off_id.as_str()))
        .unwrap()
        .rect;
    let on_rect = elements
        .iter()
        .find(|el| el.key.as_deref() == Some(on_id.as_str()))
        .unwrap()
        .rect;
    let seg_span = (on_rect[0] + on_rect[2]) - off_rect[0];
    assert!(
        seg_span < 160.0,
        "segmented control in rail should size to content, got span {seg_span}"
    );
    let rail_caption = elements
        .iter()
        .find(|el| el.text.as_deref() == Some(long_caption))
        .unwrap();
    assert!(
        rail_caption.rect[2] <= 244.0,
        "rail caption must fit inside rail width, got {}",
        rail_caption.rect[2]
    );
    assert!(
        rail_caption.rect[3] > Type::CAPTION.size * 2.0,
        "rail caption should wrap across multiple lines, got height {}",
        rail_caption.rect[3]
    );
    let header_caption = elements
        .iter()
        .find(|el| el.text.as_deref() == Some("Workspace / Models"))
        .unwrap();
    assert!(
        header_caption.rect[3] < Type::SMALL.size * 2.0,
        "header caption must stay single-line, got height {}",
        header_caption.rect[3]
    );
}

struct ChatRailFixture {
    registry: Registry<Target>,
    mount: MountId,
    bindings: BTreeMap<BindingRef, LocalControl>,
    messages: Vec<String>,
    stick_bottom: bool,
}

fn chat_rail_view(state: &ChatRailFixture, _: &mut Cx<ChatRailFixture>) -> El {
    let mount_token = MountToken(1);
    let body = Node::Styled {
        style: Style {
            spacing: Some(Spacing::None),
            stick_bottom: Some(state.stick_bottom),
            ..Style::default()
        },
        content: Box::new(Node::Stack {
            key: Some(NodeKey("team-chat-milo".into())),
            children: vec![Node::Mount {
                key: NodeKey("native/team-chat-body".into()),
                token: mount_token,
            }],
        }),
    };
    let panel = Node::Footer {
        footer: Box::new(Node::Text {
            key: None,
            text: "Composer".into(),
        }),
        content: Box::new(Node::Header {
            header: Box::new(Node::Text {
                key: None,
                text: "Chat with Milo".into(),
            }),
            content: Box::new(body),
        }),
    };
    let plan = Plan::new(
        Node::Split {
            width: 324,
            side: SplitSide::Right,
            rail: Box::new(panel),
            content: Box::new(Node::Text {
                key: None,
                text: "Workspace".into(),
            }),
        },
        Limits::default(),
    )
    .unwrap();
    let messages = &state.messages;
    Draw {
        preserve_focus: None,
        on_virtual_range: None,
        virtual_scroll: None,
        palette: &Palette::HEIKO,
        registry: &state.registry,
        mount: state.mount,
        bindings: &state.bindings,
        on_press: Rc::new(|_: &mut ChatRailFixture, _, _| {}),
        is_open: None,
        child: &|token| {
            (token == mount_token).then(|| {
                col()
                    .key("team-chat-transcript")
                    .w_full()
                    .min_w(0.0)
                    .gap(sp(2.0))
                    .children(messages.iter().enumerate().map(|(i, msg)| {
                        rune::text(msg.clone())
                            .key(format!("msg-{i}"))
                            .h(48.0)
                            .w_full()
                    }))
            })
        },
        compact: false,
        width: 1200.0,
    }
    .render(&plan)
    .unwrap()
    .view
}

#[test]
fn pane_body_stick_bottom_follows_new_messages_and_respects_scroll_up() {
    let mut registry = Registry::default();
    let mount = registry.mount(owner("chat-rail")).unwrap();
    let scroll_key = "client-pane-scroll-team-chat-milo";
    let initial: Vec<String> =
        (0..15).map(|i| format!("Message {i}")).collect();
    let mut runtime = Runtime::new(
        ChatRailFixture {
            registry,
            mount,
            bindings: BTreeMap::new(),
            messages: initial,
            stick_bottom: true,
        },
        chat_rail_view,
        (1200.0, 400.0),
        Env::new(true, 1.0),
    );
    heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
    runtime.frame(0.0);
    assert_eq!(
        runtime.scroll_pinned(scroll_key),
        Some(true),
        "chat rail should open pinned to the bottom"
    );
    assert_eq!(
        runtime.scroll_at_bottom(scroll_key),
        Some(true),
        "chat rail should start at the bottom when overflowing"
    );

    // Appending new messages / streamed deltas keeps the rail at the bottom.
    runtime.update(|state, _| {
        state.messages.push("Streamed reply 1".into());
        state.messages.push("Streamed reply 2".into());
    });
    runtime.frame(0.016);
    assert_eq!(
        runtime.scroll_pinned(scroll_key),
        Some(true),
        "appending messages while pinned must keep stick_bottom pinned"
    );
    assert_eq!(
        runtime.scroll_at_bottom(scroll_key),
        Some(true),
        "appending messages while pinned must keep viewport at the bottom"
    );

    // Scrolling up detaches from the bottom and stays put on later arrivals.
    let scroll_rect = runtime
        .elements()
        .iter()
        .find(|el| el.key.as_deref() == Some(scroll_key))
        .expect("chat rail scroll container")
        .rect;
    let cx = scroll_rect[0] + scroll_rect[2] * 0.5;
    let cy = scroll_rect[1] + scroll_rect[3] * 0.5;
    runtime.wheel_xy(cx, cy, 0.0, 120.0);
    runtime.frame(0.016);
    assert_eq!(
        runtime.scroll_pinned(scroll_key),
        Some(false),
        "scrolling up must detach stick_bottom"
    );
    assert_eq!(
        runtime.scroll_at_bottom(scroll_key),
        Some(false),
        "scrolling up must move away from the bottom"
    );

    runtime.update(|state, _| {
        state.messages.push("Reply while reading history".into());
    });
    runtime.frame(0.016);
    assert_eq!(
        runtime.scroll_pinned(scroll_key),
        Some(false),
        "new messages must not re-pin while user is scrolled up"
    );
    assert_eq!(
        runtime.scroll_at_bottom(scroll_key),
        Some(false),
        "new messages must not snap back to bottom while scrolled up"
    );
}

#[hegel::test(test_cases = 24)]
fn pane_body_stick_bottom_property(tc: hegel::TestCase) {
    use hegel::generators as gs;

    let stick_bottom = tc.draw(gs::booleans());
    let initial_count =
        tc.draw(gs::integers::<usize>().min_value(10).max_value(20));
    let appends = tc.draw(
        gs::vecs(gs::integers::<usize>().min_value(1).max_value(4))
            .min_size(1)
            .max_size(4),
    );

    let mut registry = Registry::default();
    let mount = registry.mount(owner("chat-rail-prop")).unwrap();
    let scroll_key = "client-pane-scroll-team-chat-milo";
    let initial: Vec<String> =
        (0..initial_count).map(|i| format!("Line {i}")).collect();
    let mut runtime = Runtime::new(
        ChatRailFixture {
            registry,
            mount,
            bindings: BTreeMap::new(),
            messages: initial,
            stick_bottom,
        },
        chat_rail_view,
        (1200.0, 360.0),
        Env::new(true, 1.0),
    );
    heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
    runtime.frame(0.0);

    if stick_bottom {
        assert_eq!(runtime.scroll_pinned(scroll_key), Some(true));
        assert_eq!(runtime.scroll_at_bottom(scroll_key), Some(true));
    } else {
        assert_eq!(runtime.scroll_pinned(scroll_key), Some(false));
        assert_eq!(runtime.scroll_at_bottom(scroll_key), Some(false));
    }

    for batch in appends {
        runtime.update(|state, _| {
            let start = state.messages.len();
            for offset in 0..batch {
                state.messages.push(format!("Appended {}", start + offset));
            }
        });
        runtime.frame(0.016);
        if stick_bottom {
            assert_eq!(runtime.scroll_pinned(scroll_key), Some(true));
            assert_eq!(runtime.scroll_at_bottom(scroll_key), Some(true));
        } else {
            assert_eq!(runtime.scroll_at_bottom(scroll_key), Some(false));
        }
    }
}

#[test]
fn phone_row_growing_mono_subject_does_not_overlap_receipt_or_overflow() {
    let mut registry = Registry::default();
    let mount = registry.mount(owner("tool-row-phone")).unwrap();
    let subject = "crates/heiko-ai/src/retry_policy_with_very_long_command_arguments --glob '*.rs' --context 3";
    let receipt = "142 lines";
    let plan = Plan::new(
        Node::Styled {
            style: Style {
                align: Some(Alignment::Center),
                spacing: Some(Spacing::Small),
                ..Style::default()
            },
            content: Box::new(Node::Row {
                key: None,
                children: vec![
                    Node::Styled {
                        style: Style {
                            align: Some(Alignment::Center),
                            spacing: Some(Spacing::Small),
                            grow: Some(true),
                            ..Style::default()
                        },
                        content: Box::new(Node::Row {
                            key: None,
                            children: vec![
                                Node::Styled {
                                    style: Style {
                                        text: Some(TextHierarchy::Mono),
                                        ..Style::default()
                                    },
                                    content: Box::new(Node::Text {
                                        key: None,
                                        text: "grep".into(),
                                    }),
                                },
                                Node::Styled {
                                    style: Style {
                                        text: Some(TextHierarchy::Mono),
                                        grow: Some(true),
                                        ..Style::default()
                                    },
                                    content: Box::new(Node::Text {
                                        key: None,
                                        text: subject.into(),
                                    }),
                                },
                            ],
                        }),
                    },
                    Node::Styled {
                        style: Style {
                            align: Some(Alignment::Center),
                            spacing: Some(Spacing::Small),
                            ..Style::default()
                        },
                        content: Box::new(Node::Row {
                            key: None,
                            children: vec![Node::Styled {
                                style: Style {
                                    text: Some(TextHierarchy::Caption),
                                    ..Style::default()
                                },
                                content: Box::new(Node::Text {
                                    key: None,
                                    text: receipt.into(),
                                }),
                            }],
                        }),
                    },
                ],
            }),
        },
        Limits::default(),
    )
    .unwrap();

    let width = 390.0;
    let mut runtime = Runtime::new(
        StaticPlanFixture {
            registry,
            mount,
            bindings: BTreeMap::new(),
            plan,
            width,
        },
        static_plan_view,
        (width, 200.0),
        Env::new(true, 1.0),
    );
    heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
    runtime.frame(0.0);

    let elements = runtime.elements();
    let subject_rect = elements
        .iter()
        .find(|el| el.text.as_deref() == Some(subject))
        .expect("mono subject text")
        .rect;
    let receipt_rect = elements
        .iter()
        .find(|el| el.text.as_deref() == Some(receipt))
        .expect("trailing receipt text")
        .rect;

    assert!(
        subject_rect[2] > 0.0,
        "subject must keep positive width, got {subject_rect:?}"
    );
    assert!(
        subject_rect[0] + subject_rect[2] <= receipt_rect[0] + 0.5,
        "mono subject {subject_rect:?} must not overlap trailing receipt {receipt_rect:?}"
    );
    assert!(
        receipt_rect[0] + receipt_rect[2] <= width + 0.5,
        "trailing receipt {receipt_rect:?} must stay within {width}px viewport"
    );
}

#[test]
fn disclosure_and_drawer_toggle_interactively_in_plugin_view() {
    use heiko_ui_plugin::tree::{Act, Node as PluginNode, PieceSource};
    use serde_json::json;

    struct InteractiveFixture {
        root: Node,
        bindings: BTreeMap<u64, Act>,
        open: BTreeMap<String, bool>,
        actions: Vec<String>,
    }

    fn view(state: &InteractiveFixture, _: &mut Cx<InteractiveFixture>) -> El {
        let open_map = &state.open;
        PluginView {
            owner: Owner {
                window: 1,
                surface: "plugin-interactive".into(),
                package: PackageId::new("test-plugin"),
                contribution: ContributionId::new("page"),
                workspace: None,
            },
            root: state.root.clone(),
            bindings: &state.bindings,
            on_press: Rc::new(|s: &mut InteractiveFixture, act: &Act, _tx| {
                match act {
                    Act::UiToggle { key, default } => {
                        let cur = s.open.get(key).copied().unwrap_or(*default);
                        s.open.insert(key.clone(), !cur);
                    }
                    Act::Plugin { action, .. } => {
                        s.actions.push(action.clone());
                    }
                    _ => {}
                }
            }),
            input: &|_, _, _| None,
            child: &|_| None,
            is_open: Some(&|key: &NodeKey| open_map.get(&key.0).copied()),
            compact: false,
            width: 600.0,
        }
        .render()
        .expect("plugin view renders")
    }

    let piece = json!({
        "piece": "stack",
        "children": [
            {
                "piece": "disclosure",
                "title": "Completed (1)",
                "open": false,
                "children": [
                    { "piece": "text", "text": "Finished task body" }
                ]
            },
            {
                "piece": "drawer",
                "trigger": "Inspect deal",
                "title": "Deal details",
                "kind": "plain",
                "children": [
                    { "piece": "text", "text": "Drawer body text" },
                    { "piece": "button", "label": "Mark won", "action": "win" }
                ]
            }
        ]
    });
    let source = PieceSource {
        plugin: "crm",
        action_prefix: "luau/",
        map_link: None,
        app_credentials: false,
        submit_action: None,
    };
    let PluginNode::Plan { root, bindings, .. } =
        PluginNode::lower(&piece, Some(&source))
    else {
        panic!("expected lowered plan");
    };

    let mut rt = Runtime::new(
        InteractiveFixture {
            root,
            bindings,
            open: BTreeMap::new(),
            actions: Vec::new(),
        },
        view,
        (600.0, 500.0),
        Env::new(true, 1.0),
    );
    heiko_ui_kit_rune::assets::register_fonts(&mut rt);
    rt.frame(0.0);

    let has_text = |rt: &Runtime<InteractiveFixture>, needle: &str| {
        rt.elements()
            .iter()
            .any(|el| el.text.as_deref() == Some(needle))
    };
    let click_label = |rt: &mut Runtime<InteractiveFixture>, label: &str| {
        let key = rt
            .elements()
            .into_iter()
            .find(|el| {
                el.role == "button" && el.label.as_deref() == Some(label)
            })
            .unwrap_or_else(|| panic!("button {label:?} not found"))
            .key
            .expect("button key");
        rt.click(&key);
        rt.settle_all();
        rt.frame(0.016);
    };

    // Initially closed: neither disclosure body nor drawer sheet is shown.
    assert!(!has_text(&rt, "Finished task body"));
    assert!(!has_text(&rt, "Drawer body text"));

    // Click disclosure header -> expands body; click again -> collapses.
    click_label(&mut rt, "Completed (1)");
    assert!(
        has_text(&rt, "Finished task body"),
        "after 1st click: open={:?}",
        rt.state.open
    );
    click_label(&mut rt, "Completed (1)");
    assert!(
        !has_text(&rt, "Finished task body"),
        "after 2nd click: open={:?}, els={:?}",
        rt.state.open,
        rt.elements()
            .iter()
            .filter_map(|e| e.text.as_deref().or(e.label.as_deref()))
            .collect::<Vec<_>>()
    );

    // Click drawer trigger -> opens sheet, nested button works, Close dismisses.
    click_label(&mut rt, "Inspect deal");
    assert!(has_text(&rt, "Deal details"));
    assert!(has_text(&rt, "Drawer body text"));
    click_label(&mut rt, "Mark won");
    assert_eq!(rt.state.actions, vec!["luau/crm/win"]);
    click_label(&mut rt, "Close");
    assert!(!has_text(&rt, "Drawer body text"));
}
