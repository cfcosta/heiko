use heiko_ui_client::{
    ContributionId,
    PackageId,
    RecordId,
    binding::Owner,
    plan::{
        ButtonVariant,
        GraphTone,
        Limits,
        NodeKey,
        Spacing,
        SplitSide,
        TextHierarchy,
        graph_control_key,
    },
};
use heiko_ui_data::theme::{Palette, Type, Weight, size};
use heiko_ui_kit_rune::theme::Theme;
use rune::{Cx, Env, Runtime, col, row};

use super::{
    marks::{MARK_BADGE_SIZE, named_mark},
    *,
};

#[derive(PartialEq, Eq, Clone, Debug)]
pub(super) struct Target {
    pub(super) id: &'static str,
    pub(super) revision: &'static str,
}

struct Test {
    registry: Registry<Target>,
    first: MountId,
    second: MountId,
    reversed: bool,
    received: Vec<Target>,
}

pub(super) fn owner(surface: &str) -> Owner {
    Owner {
        window: 1,
        surface: surface.to_owned(),
        package: PackageId::new("checklist"),
        contribution: ContributionId::new("page"),
        workspace: Some(heiko_ui_plugin::OwnerId::Personal),
    }
}

fn control(id: &str) -> LocalControl {
    LocalControl {
        key: NodeKey("open".to_owned()),
        entity: Some(RecordId::new(id)),
    }
}

fn update(
    registry: &mut Registry<Target>,
    mount: MountId,
    revision: &'static str,
) {
    registry
        .paint(
            mount,
            [("a", "r1"), ("b", revision)]
                .map(|(id, revision)| (control(id), Target { id, revision })),
        )
        .unwrap();
}

fn plan(reversed: bool) -> (Plan, BTreeMap<BindingRef, LocalControl>) {
    let references = BTreeMap::from([
        (BindingRef(1), control("a")),
        (BindingRef(2), control("b")),
    ]);
    let button = |id| Node::Row {
        key: Some(NodeKey(format!("row-{id}"))),
        children: vec![Node::Button {
            key: NodeKey("open".to_owned()),
            label: "Open".to_owned(),
            binding: BindingRef(id),
        }],
    };
    let children = if reversed {
        vec![button(2), button(1)]
    } else {
        vec![button(1), button(2)]
    };
    (
        Plan::new(
            Node::Stack {
                key: None,
                children,
            },
            Limits::default(),
        )
        .unwrap(),
        references,
    )
}

pub(super) fn test_draw<'a, S: 'static, T: Eq>(
    registry: &'a Registry<T>,
    mount: MountId,
    bindings: &'a BTreeMap<BindingRef, LocalControl>,
    on_press: OnPress<S>,
    width: f32,
) -> Draw<'a, S, T> {
    Draw {
        preserve_focus: None,
        on_virtual_range: None,
        virtual_scroll: None,
        palette: &Palette::HEIKO,
        registry,
        mount,
        bindings,
        on_press,
        child: &|_| None,
        is_open: None,
        compact: width < 720.0,
        width,
    }
}

fn view(state: &Test, cx: &mut Cx<Test>) -> El {
    let (plan, bindings) = plan(state.reversed);
    let render = |surface, mount| {
        test_draw(
            &state.registry,
            mount,
            &bindings,
            Rc::new(move |state: &mut Test, handle, _| {
                if let Some(target) =
                    state.registry.resolve(&owner(surface), handle)
                {
                    state.received.push(target.clone());
                }
            }),
            cx.window_size().0,
        )
        .render(&plan)
        .unwrap()
        .view
    };
    col()
        .child(render("first", state.first))
        .child(render("second", state.second))
}

#[test]
fn client_rune_keys_follow_the_entity_across_reorder_and_rebind() {
    for width in [390.0, 719.0, 720.0, 960.0, 1099.0, 1100.0, 1440.0] {
        let mut registry = Registry::default();
        let first = registry.mount(owner("first")).unwrap();
        let second = registry.mount(owner("second")).unwrap();
        update(&mut registry, first, "r7");
        update(&mut registry, second, "r7");
        let key =
            control_id(&registry.control_key(first, &control("b")).unwrap());
        let copy =
            control_id(&registry.control_key(second, &control("b")).unwrap());
        let previous = registry.handle(first, &control("b")).unwrap();
        assert_ne!(key, copy);
        let mut runtime = Runtime::new(
            Test {
                registry,
                first,
                second,
                reversed: false,
                received: Vec::new(),
            },
            view,
            (width, 840.0),
            Env::new(true, 1.0),
        );
        runtime.frame(0.0);
        assert!(
            runtime
                .elements()
                .iter()
                .any(|el| el.key.as_deref() == Some(key.as_str()))
        );
        runtime.state.reversed = true;
        runtime.invalidate();
        runtime.frame(0.0);
        update(&mut runtime.state.registry, first, "r8");
        runtime.invalidate();
        runtime.frame(0.0);
        runtime.try_click(&key).unwrap();
        assert_eq!(
            runtime.state.received,
            [Target {
                id: "b",
                revision: "r8"
            }],
            "{width}"
        );
        assert!(
            runtime
                .state
                .registry
                .resolve(&owner("first"), previous)
                .is_none()
        );
    }
}

#[test]
fn client_rune_keys_reject_multiple_uses_of_a_live_control() {
    let (plan, mut bindings) = plan(false);
    bindings.insert(BindingRef(2), control("a"));
    let mut registry = Registry::default();
    let mount = registry.mount(owner("page")).unwrap();
    update(&mut registry, mount, "r7");
    let result = test_draw(
        &registry,
        mount,
        &bindings,
        Rc::new(|_: &mut (), _, _| {}),
        800.0,
    )
    .render(&plan);
    assert!(
        matches!(result, Err(error) if error.contains("repeats a native control"))
    );
}

struct GraphFixture {
    registry: Registry<Target>,
    mount: MountId,
    width: f32,
    plan: Plan,
    bindings: BTreeMap<BindingRef, LocalControl>,
    received: Vec<Target>,
}

fn graph_control(id: &str) -> LocalControl {
    LocalControl {
        key: graph_control_key(
            &NodeKey("issue-map".into()),
            &NodeKey(id.into()),
        ),
        entity: Some(RecordId::new(id)),
    }
}

fn graph(nodes: &[&str], edges: &[(&str, &str)]) -> Node {
    Node::Graph {
        key: NodeKey("issue-map".into()),
        height: 16.0.try_into().unwrap(),
        nodes: nodes
            .iter()
            .map(|&id| heiko_ui_client::plan::GraphNode {
                id: NodeKey(id.into()),
                label: "Open issue".into(),
                x: (if id == "a" { 0.25f32 } else { 0.75f32 })
                    .try_into()
                    .unwrap(),
                y: 0.5f32.try_into().unwrap(),
                tone: GraphTone::Neutral,
                focus: false,
                binding: Some(BindingRef(if id == "a" { 1 } else { 2 })),
            })
            .collect(),
        edges: edges
            .iter()
            .map(|&(from, to)| [NodeKey(from.into()), NodeKey(to.into())])
            .collect(),
    }
}

fn graph_press(state: &mut GraphFixture, handle: Handle) {
    if let Some(target) = state.registry.resolve(&owner("graph"), handle) {
        state.received.push(target.clone());
    }
}

fn graph_view(state: &GraphFixture, _: &mut Cx<GraphFixture>) -> El {
    test_draw(
        &state.registry,
        state.mount,
        &state.bindings,
        Rc::new(|state, handle, _| graph_press(state, handle)),
        state.width,
    )
    .render(&state.plan)
    .unwrap()
    .view
}

fn graph_pixels(runtime: &mut Runtime<GraphFixture>) -> (u32, u32, Vec<u8>) {
    runtime
        .capture_subtree_pixels("graph-edges")
        .unwrap()
        .to_rgba()
        .unwrap()
}

#[test]
fn client_graph_widget_paints_directed_edges_and_activates_stable_nodes() {
    for width in [390.0, 1000.0] {
        let mut registry = Registry::default();
        let mount = registry.mount(owner("graph")).unwrap();
        let a = graph_control("a");
        let b = graph_control("b");
        let target_a = Target {
            id: "a",
            revision: "r1",
        };
        let target_b = Target {
            id: "b",
            revision: "r1",
        };
        registry
            .paint(
                mount,
                [(a.clone(), target_a.clone()), (b.clone(), target_b.clone())],
            )
            .unwrap();
        let a_key = control_id(&registry.control_key(mount, &a).unwrap());
        let b_key = control_id(&registry.control_key(mount, &b).unwrap());
        let captured = registry.handle(mount, &a).unwrap();
        let mut runtime = Runtime::new(
            GraphFixture {
                registry,
                mount,
                width,
                plan: Plan::new(
                    graph(&["a", "b"], &[("a", "b")]),
                    Limits::default(),
                )
                .unwrap(),
                bindings: BTreeMap::from([
                    (BindingRef(1), a),
                    (BindingRef(2), b.clone()),
                ]),
                received: Vec::new(),
            },
            graph_view,
            (width, 460.0),
            Env::new(true, 1.0),
        );
        runtime.frame(0.0);
        let (w, h, forward) = graph_pixels(&mut runtime);
        assert_eq!(w, width as u32);
        assert!(h > 100);
        let middle = (h / 2) as usize;
        let row = &forward
            [(middle - 2) * w as usize * 4..(middle + 2) * w as usize * 4];
        let opaque = row
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter_map(|(index, rgba)| {
                (rgba[3] > 10).then_some(index % w as usize)
            })
            .collect::<Vec<_>>();
        let first = *opaque.iter().min().expect("measurable rendered edge");
        let last = *opaque.iter().max().unwrap();
        assert!((first as f32 - width * 0.25).abs() < 3.0);
        assert!((last as f32 - width * 0.75).abs() < 3.0);

        runtime.try_click(&a_key).unwrap();
        assert_eq!(runtime.state.received, std::slice::from_ref(&target_a));
        runtime.state.plan =
            Plan::new(graph(&["b", "a"], &[("b", "a")]), Limits::default())
                .unwrap();
        runtime.invalidate();
        runtime.frame(1.0 / 60.0);
        let (_, _, backward) = graph_pixels(&mut runtime);
        assert_ne!(
            forward, backward,
            "the arrow must reverse along the same line"
        );
        assert!(runtime.accessibility_action(
            &b_key,
            rune::accesskit::Action::Click,
            None
        ));
        runtime.frame(1.0 / 60.0);
        assert_eq!(
            runtime.state.received,
            [target_a.clone(), target_b.clone()]
        );
        assert_eq!(
            runtime.state.registry.resolve(&owner("graph"), captured),
            Some(&target_a)
        );

        runtime
            .state
            .registry
            .paint(mount, [(b, target_b.clone())])
            .unwrap();
        runtime.state.plan =
            Plan::new(graph(&["b"], &[]), Limits::default()).unwrap();
        runtime.invalidate();
        runtime.frame(1.0 / 60.0);
        graph_press(&mut runtime.state, captured);
        assert_eq!(runtime.state.received, [target_a, target_b]);
        assert!(runtime.find(&a_key).is_none());
    }
}

#[test]
fn client_graph_widget_rejects_malformed_graphs_before_publishing() {
    use heiko_ui_client::plan::Coordinate;
    assert!(Coordinate::try_from(f32::NAN).is_err());
    assert!(Coordinate::try_from(f32::INFINITY).is_err());
    assert!(Coordinate::try_from(-0.5).is_err());
    assert!(
        Plan::new(graph(&["a", "a"], &[]), Limits::default())
            .unwrap_err()
            .message
            .contains("duplicate")
    );
    assert!(
        Plan::new(graph(&["a"], &[("a", "b")]), Limits::default())
            .unwrap_err()
            .message
            .contains("endpoint")
    );

    let mut registry = Registry::<Target>::default();
    let mount = registry.mount(owner("graph")).unwrap();
    let valid = Plan::new(graph(&["a"], &[]), Limits::default()).unwrap();
    let result = test_draw::<(), _>(
        &registry,
        mount,
        &BTreeMap::new(),
        Rc::new(|_, _, _| panic!("an invalid frame cannot act")),
        390.0,
    )
    .render(&valid);
    assert!(
        matches!(result, Err(error) if error.contains("no matching binding"))
    );
}

#[test]
fn client_draw_renders_prose_code_rule_switch_and_input_options() {
    let mut registry = Registry::default();
    let mount = registry.mount(owner("primitives")).unwrap();
    let sw_on = LocalControl {
        entity: None,
        key: NodeKey("sw-on".into()),
    };
    let sw_off = LocalControl {
        entity: None,
        key: NodeKey("sw-off".into()),
    };
    let submit_ctrl = LocalControl {
        entity: None,
        key: NodeKey("token".into()),
    };
    registry
        .paint(
            mount,
            [
                (
                    sw_on.clone(),
                    Target {
                        id: "sw-on",
                        revision: "r1",
                    },
                ),
                (
                    sw_off.clone(),
                    Target {
                        id: "sw-off",
                        revision: "r1",
                    },
                ),
                (
                    submit_ctrl.clone(),
                    Target {
                        id: "token",
                        revision: "r1",
                    },
                ),
            ],
        )
        .unwrap();
    let bindings = BTreeMap::from([
        (BindingRef(1), sw_on),
        (BindingRef(2), sw_off),
        (BindingRef(3), submit_ctrl),
    ]);
    let plan = Plan::new(
        Node::Stack {
            key: None,
            children: vec![
                Node::Prose {
                    key: Some(NodeKey("prose".into())),
                    markdown: "# Title\n\nBody with `code`.".into(),
                },
                Node::Code {
                    key: Some(NodeKey("code".into())),
                    lang: Some("rust".into()),
                    text: "fn hi() {}".into(),
                },
                Node::Rule {
                    key: Some(NodeKey("rule".into())),
                },
                Node::Styled {
                    style: Style {
                        variant: Some(ButtonVariant::Switch),
                        selected: Some(true),
                        ..Style::default()
                    },
                    content: Box::new(Node::Button {
                        key: NodeKey("sw-on".into()),
                        label: "Enabled".into(),
                        binding: BindingRef(1),
                    }),
                },
                Node::Styled {
                    style: Style {
                        variant: Some(ButtonVariant::Switch),
                        selected: Some(false),
                        ..Style::default()
                    },
                    content: Box::new(Node::Button {
                        key: NodeKey("sw-off".into()),
                        label: "Disabled".into(),
                        binding: BindingRef(2),
                    }),
                },
                Node::Input {
                    key: NodeKey("token".into()),
                    label: "Token".into(),
                    field: "token".into(),
                    editor: heiko_ui_client::plan::Editor::Secret,
                    placeholder: Some("Enter token".into()),
                    submit: Some(BindingRef(3)),
                },
            ],
        },
        Limits::default(),
    )
    .unwrap();

    let draw = test_draw::<(), _>(
        &registry,
        mount,
        &bindings,
        Rc::new(|_, _, _| {}),
        600.0,
    );
    let edit = rune::TextEdit::new("").secure();
    let frame = draw
        .render_with_shortcuts(
            &plan,
            &|key, label| {
                Some(
                    rune::text_input(&edit, rune::TextStyle::new(14.0, 400.0))
                        .key(key.0.clone())
                        .label(label),
                )
            },
            &|_| None,
        )
        .unwrap();
    assert_eq!(frame.controls.len(), 3);
}

pub(super) struct StaticPlanFixture {
    pub(super) registry: Registry<Target>,
    pub(super) mount: MountId,
    pub(super) bindings: BTreeMap<BindingRef, LocalControl>,
    pub(super) plan: Plan,
    pub(super) width: f32,
}

pub(super) fn static_plan_view(
    state: &StaticPlanFixture,
    _: &mut Cx<StaticPlanFixture>,
) -> El {
    test_draw::<StaticPlanFixture, _>(
        &state.registry,
        state.mount,
        &state.bindings,
        Rc::new(|_, _, _| {}),
        state.width,
    )
    .render(&state.plan)
    .unwrap()
    .view
}

pub(super) fn element_size(
    elements: &[rune::ElementInfo],
    key: &str,
) -> (f32, f32) {
    let rect = elements
        .iter()
        .find(|el| el.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing element {key:?}"))
        .rect;
    (rect[2], rect[3])
}

#[test]
fn client_typography_matches_gpui_display_and_section_weights() {
    for (width, expected_title_size) in [(1200.0, 18.0), (390.0, 21.0)] {
        let mut registry = Registry::<Target>::default();
        let mount = registry.mount(owner("typography")).unwrap();
        let plan = Plan::new(
            Node::Header {
                header: Box::new(Node::Row {
                    key: None,
                    children: vec![
                        Node::Styled {
                            style: Style {
                                text: Some(TextHierarchy::Heading),
                                ..Style::default()
                            },
                            content: Box::new(Node::Text {
                                key: None,
                                text: "Issues".into(),
                            }),
                        },
                        Node::Styled {
                            style: Style {
                                text: Some(TextHierarchy::Body),
                                ..Style::default()
                            },
                            content: Box::new(Node::Text {
                                key: None,
                                text: "New run".into(),
                            }),
                        },
                    ],
                }),
                content: Box::new(Node::Stack {
                    key: None,
                    children: vec![
                        Node::Styled {
                            style: Style {
                                text: Some(TextHierarchy::Title),
                                ..Style::default()
                            },
                            content: Box::new(Node::Text {
                                key: None,
                                text: "What should this run do?".into(),
                            }),
                        },
                        Node::Styled {
                            style: Style {
                                text: Some(TextHierarchy::Heading),
                                ..Style::default()
                            },
                            content: Box::new(Node::Text {
                                key: None,
                                text: "Section heading".into(),
                            }),
                        },
                    ],
                }),
            },
            Limits::default(),
        )
        .unwrap();
        let mut runtime = Runtime::new(
            StaticPlanFixture {
                registry,
                mount,
                bindings: BTreeMap::new(),
                plan,
                width,
            },
            static_plan_view,
            (width, 600.0),
            Env::new(true, 1.0),
        );
        heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
        runtime.frame(0.0);
        let elements = runtime.elements();
        let style_of = |label: &str| {
            elements
                .iter()
                .find(|el| el.text.as_deref() == Some(label))
                .and_then(|el| el.text_style.as_ref())
                .unwrap_or_else(|| panic!("missing text {label:?}"))
        };
        let title = style_of("What should this run do?");
        assert_eq!(title.size, expected_title_size);
        assert_eq!(title.weight, Weight::SEMIBOLD.0);
        let section = style_of("Section heading");
        let larger = if width < 720.0 { 1.5 } else { 0.0 };
        assert_eq!(section.size, Type::BASE.size + larger);
        assert_eq!(section.weight, Weight::SEMIBOLD.0);
        let header_heading = style_of("Issues");
        assert_eq!(header_heading.size, Type::CONTROL.size);
        assert_eq!(header_heading.weight, Weight::MEDIUM.0);
        let header_body = style_of("New run");
        assert_eq!(header_body.size, Type::CONTROL.size);
        assert_eq!(header_body.weight, Weight::MEDIUM.0);
    }
}

#[test]
fn client_status_marks_render_as_16px_rounded_square_badges() {
    fn mark_view(name: &&'static str, _: &mut Cx<&'static str>) -> El {
        let theme = Theme::heiko();
        row().items_start().child(
            named_mark(name, 18.0, &theme)
                .unwrap_or_else(|| panic!("missing mark {name}"))
                .key("mark"),
        )
    }

    for name in [
        "working", "done", "review", "ask", "failed", "stopped", "held",
        "flagged", "goal",
    ] {
        let mut runtime =
            Runtime::new(name, mark_view, (64.0, 64.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        let (w, h) = element_size(&runtime.elements(), "mark");
        assert_eq!(w, MARK_BADGE_SIZE, "{name}");
        assert_eq!(h, MARK_BADGE_SIZE, "{name}");
    }
}

#[test]
fn client_sidebar_selected_rows_fill_width_and_rail_footer_keeps_rail_chrome() {
    let mut registry = Registry::<Target>::default();
    let mount = registry.mount(owner("sidebar")).unwrap();
    let top_ctrl = LocalControl {
        key: NodeKey("open-issues".into()),
        entity: None,
    };
    let child_ctrl = LocalControl {
        key: NodeKey("open-child".into()),
        entity: None,
    };
    let footer_ctrl = LocalControl {
        key: NodeKey("open-plugins".into()),
        entity: None,
    };
    registry
        .paint(
            mount,
            [
                (
                    top_ctrl.clone(),
                    Target {
                        id: "issues",
                        revision: "r1",
                    },
                ),
                (
                    child_ctrl.clone(),
                    Target {
                        id: "child",
                        revision: "r1",
                    },
                ),
                (
                    footer_ctrl.clone(),
                    Target {
                        id: "plugins",
                        revision: "r1",
                    },
                ),
            ],
        )
        .unwrap();
    let top_id = control_id(&registry.control_key(mount, &top_ctrl).unwrap());
    let child_id =
        control_id(&registry.control_key(mount, &child_ctrl).unwrap());
    let footer_id =
        control_id(&registry.control_key(mount, &footer_ctrl).unwrap());
    let bindings = BTreeMap::from([
        (BindingRef(1), top_ctrl),
        (BindingRef(2), child_ctrl),
        (BindingRef(3), footer_ctrl),
    ]);
    let rail = Node::Footer {
        content: Box::new(Node::Stack {
            key: None,
            children: vec![
                Node::Row {
                    key: None,
                    children: vec![
                        Node::Styled {
                            style: Style {
                                selected: Some(true),
                                grow: Some(true),
                                ..Style::default()
                            },
                            content: Box::new(Node::Button {
                                key: NodeKey("open-issues".into()),
                                label: "Issues".into(),
                                binding: BindingRef(1),
                            }),
                        },
                        Node::Styled {
                            style: Style {
                                text: Some(TextHierarchy::Caption),
                                ..Style::default()
                            },
                            content: Box::new(Node::Text {
                                key: None,
                                text: "3".into(),
                            }),
                        },
                    ],
                },
                Node::Row {
                    key: None,
                    children: vec![
                        Node::Styled {
                            style: Style {
                                text: Some(TextHierarchy::Caption),
                                ..Style::default()
                            },
                            content: Box::new(Node::Text {
                                key: None,
                                text: "  ".into(),
                            }),
                        },
                        Node::Styled {
                            style: Style {
                                selected: Some(true),
                                mark: Some("ready".into()),
                                grow: Some(true),
                                ..Style::default()
                            },
                            content: Box::new(Node::Button {
                                key: NodeKey("open-child".into()),
                                label: "rotation-jitter".into(),
                                binding: BindingRef(2),
                            }),
                        },
                    ],
                },
            ],
        }),
        footer: Box::new(Node::Styled {
            style: Style {
                spacing: Some(Spacing::None),
                ..Style::default()
            },
            content: Box::new(Node::Stack {
                key: None,
                children: vec![Node::Row {
                    key: None,
                    children: vec![Node::Styled {
                        style: Style {
                            grow: Some(true),
                            ..Style::default()
                        },
                        content: Box::new(Node::Button {
                            key: NodeKey("open-plugins".into()),
                            label: "Plugins".into(),
                            binding: BindingRef(3),
                        }),
                    }],
                }],
            }),
        }),
    };
    let plan = Plan::new(
        Node::Split {
            width: 244,
            side: SplitSide::Left,
            rail: Box::new(rail),
            content: Box::new(Node::Text {
                key: None,
                text: "Main".into(),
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
        (1200.0, 800.0),
        Env::new(true, 1.0),
    );
    heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
    runtime.frame(0.0);
    let elements = runtime.elements();
    let (top_w, top_h) = element_size(&elements, &top_id);
    let (child_w, _) = element_size(&elements, &child_id);
    let (footer_w, footer_h) = element_size(&elements, &footer_id);
    assert!(
        top_w > 180.0,
        "selected rail nav button should fill rail width, got {top_w}"
    );
    assert!(
        child_w > 180.0,
        "indented child run button should fill remaining rail width, got {child_w}"
    );
    assert!(
        footer_w > 200.0,
        "rail footer button should stay full-width rail nav, got {footer_w}"
    );
    assert_eq!(top_h, size::ROW);
    assert_eq!(footer_h, size::ROW);
}
