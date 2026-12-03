//! Whole-renderer property laws for `heiko-ui-tree` (Law #1):
//!
//! 1. **Total renderer & layout cleanliness:** any recursively generated
//!    `Node` tree renders across arbitrary viewport widths (`320..=1440`)
//!    without panicking, with every probed control having non-zero size
//!    and staying inside `0..=width`.
//! 2. **Click fidelity:** clicking any rendered `Button` by its probed
//!    center emits the exact `Act::Plugin { action, args }` declared in
//!    the `Node`.
//! 3. **Resize round-trip:** resizing `w1 -> w2 -> w1` keeps layout clean
//!    at every step and preserves the rendered interactive controls.

use std::{cell::RefCell, rc::Rc};

use gpui::{
    Context,
    IntoElement,
    Modifiers,
    Render,
    TestAppContext,
    VisualTestContext,
    Window,
    div,
    prelude::*,
    px,
    size,
};
use hegel::{TestCase, generators as gs};
use heiko_ui_kit::{probe, theme::Theme};
use heiko_ui_tree::{
    Act,
    BoardCard,
    BoardColumn,
    ButtonSize,
    Draw,
    GapSize,
    Ink,
    KeyValue,
    Kind,
    Node,
    Tab,
    Tone,
};
use serde_json::json;

type Acted = Rc<RefCell<Vec<Act>>>;

struct Sandbox {
    node: Rc<RefCell<Node>>,
    width: Rc<RefCell<f32>>,
    acted: Acted,
}

impl Render for Sandbox {
    fn render(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        probe::clear(cx);
        let theme = Theme::tokyo_night();
        let acted = self.acted.clone();
        let width = *self.width.borrow();
        let mut draw = Draw::new(&theme, "laws")
            .on_act(Rc::new(move |act, _| acted.borrow_mut().push(act)));
        draw.width = width;
        let drawn = draw.draw(&self.node.borrow(), cx);
        div().w(px(width)).child(drawn)
    }
}

struct Harness {
    cx: VisualTestContext,
    node: Rc<RefCell<Node>>,
    width: Rc<RefCell<f32>>,
    acted: Acted,
}

impl Harness {
    fn new(width: f32) -> Self {
        let mut app = TestAppContext::single();
        app.update(|cx| {
            heiko_ui_kit::init(cx);
            probe::install(cx);
        });
        let node = Rc::new(RefCell::new(Node::Empty {
            text: String::new(),
        }));
        let width_cell = Rc::new(RefCell::new(width));
        let acted: Acted = Rc::default();
        let window = app.open_window(size(px(width), px(900.)), {
            let (node, width_cell, acted) =
                (node.clone(), width_cell.clone(), acted.clone());
            move |_, _| Sandbox {
                node,
                width: width_cell,
                acted,
            }
        });
        let cx = VisualTestContext::from_window(window.into(), &app);
        Self {
            cx,
            node,
            width: width_cell,
            acted,
        }
    }

    fn show(&mut self, node: Node, width: f32) {
        *self.node.borrow_mut() = node;
        *self.width.borrow_mut() = width;
        self.acted.borrow_mut().clear();
        self.cx.simulate_resize(size(px(width), px(900.)));
        self.cx.run_until_parked();
        self.cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    fn probed(&mut self) -> Vec<probe::ProbedElement> {
        self.cx.update(|_, cx| probe::snapshot(cx))
    }

    fn assert_layout_clean(&mut self, width: f32) {
        let elements = self.probed();
        let mut problems = Vec::new();
        for el in &elements {
            let x: f32 = el.bounds.origin.x.into();
            let w: f32 = el.bounds.size.width.into();
            let h: f32 = el.bounds.size.height.into();
            if w <= 0. || h <= 0. {
                problems.push(format!(
                    "{}({:?}) zero size ({w:.1}x{h:.1})",
                    el.kind, el.id
                ));
            }
            if x < -1. || x + w > width + 1. {
                problems.push(format!(
                    "{}({:?}) overflows: x={x:.1}..{:.1} outside 0..{width:.1}",
                    el.kind,
                    el.id,
                    x + w
                ));
            }
        }
        assert!(
            problems.is_empty(),
            "layout violations at width={width}:\n- {}",
            problems.join("\n- ")
        );
    }
}

fn draw_tone(tc: &TestCase) -> Tone {
    match tc.draw(gs::integers::<u8>().min_value(0).max_value(4)) {
        0 => Tone::Neutral,
        1 => Tone::Good,
        2 => Tone::Warn,
        3 => Tone::Bad,
        _ => Tone::Info,
    }
}

fn draw_ink(tc: &TestCase) -> Ink {
    match tc.draw(gs::integers::<u8>().min_value(0).max_value(5)) {
        0 => Ink::Neutral,
        1 => Ink::Good,
        2 => Ink::Warn,
        3 => Ink::Bad,
        4 => Ink::Info,
        _ => Ink::Bright,
    }
}

fn draw_label(tc: &TestCase) -> String {
    let words = [
        "ok",
        "cancel",
        "retry",
        "short label",
        "a moderately long label with spaces",
        "verylongunbrokentokenwithoutanyspacesatall1234567890",
    ];
    let idx = tc.draw(
        gs::integers::<usize>()
            .min_value(0)
            .max_value(words.len() - 1),
    );
    words[idx].to_owned()
}

fn draw_node(tc: &TestCase, depth: usize, counter: &mut usize) -> Node {
    let id = {
        *counter += 1;
        format!("n{}", *counter)
    };
    let max_kind = if depth == 0 { 10 } else { 19 };
    match tc.draw(gs::integers::<u8>().min_value(0).max_value(max_kind)) {
        0 => Node::Text {
            text: draw_label(tc),
        },
        1 => Node::Rich {
            text: format!("**{}** and `{}`", draw_label(tc), id),
        },
        2 => Node::Mono {
            text: draw_label(tc),
        },
        3 => Node::Heading {
            text: draw_label(tc),
            tone: draw_ink(tc),
        },
        4 => Node::Badge {
            text: draw_label(tc),
            tone: draw_tone(tc),
        },
        5 => Node::Pill {
            text: draw_label(tc),
            tone: draw_tone(tc),
        },
        6 => Node::Status {
            text: draw_label(tc),
            detail: tc.draw(gs::booleans()).then(|| draw_label(tc)),
            tone: draw_tone(tc),
        },
        7 => Node::Title {
            text: draw_label(tc),
            subtitle: tc.draw(gs::booleans()).then(|| draw_label(tc)),
            tone: draw_ink(tc),
        },
        8 => Node::Toned {
            text: draw_label(tc),
            tone: draw_tone(tc),
            mono: tc.draw(gs::booleans()),
        },
        9 => Node::Button {
            label: format!("btn-{id}"),
            action: format!("act-{id}"),
            args: json!({ "id": id }),
            kind: match tc.draw(gs::integers::<u8>().min_value(0).max_value(2))
            {
                0 => Kind::Primary,
                1 => Kind::Secondary,
                _ => Kind::Danger,
            },
            icon: None,
            size: ButtonSize::Medium,
            wide: tc.draw(gs::booleans()),
            detail: None,
        },
        10 => Node::Empty {
            text: draw_label(tc),
        },
        11 => Node::Rows {
            rows: (0..tc
                .draw(gs::integers::<usize>().min_value(0).max_value(3)))
                .map(|i| KeyValue {
                    key: format!("k{i}"),
                    value: draw_label(tc),
                })
                .collect(),
        },
        12 => {
            let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(3));
            Node::Stack {
                children: (0..n)
                    .map(|_| draw_node(tc, depth - 1, counter))
                    .collect(),
            }
        }
        13 => {
            let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(3));
            Node::Row {
                children: (0..n)
                    .map(|_| draw_node(tc, depth - 1, counter))
                    .collect(),
            }
        }
        14 => {
            let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(2));
            Node::Card {
                children: (0..n)
                    .map(|_| draw_node(tc, depth - 1, counter))
                    .collect(),
            }
        }
        15 => {
            let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(2));
            Node::Band {
                children: (0..n)
                    .map(|_| draw_node(tc, depth - 1, counter))
                    .collect(),
            }
        }
        16 => {
            let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(2));
            let lead_n =
                tc.draw(gs::integers::<usize>().min_value(0).max_value(2));
            Node::Section {
                id,
                title: draw_label(tc),
                open: tc.draw(gs::booleans()),
                small: tc.draw(gs::booleans()),
                lead: (0..lead_n).map(|_| draw_node(tc, 0, counter)).collect(),
                children: (0..n)
                    .map(|_| draw_node(tc, depth - 1, counter))
                    .collect(),
            }
        }
        17 => {
            let tab_n =
                tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
            Node::Tabs {
                id,
                tabs: (0..tab_n)
                    .map(|i| Tab {
                        label: format!("Tab {i}"),
                        children: vec![draw_node(tc, depth - 1, counter)],
                    })
                    .collect(),
            }
        }
        18 => {
            let cols =
                tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
            Node::Board {
                action: "move".to_owned(),
                columns: (0..cols)
                    .map(|c| BoardColumn {
                        id: format!("col-{c}"),
                        title: format!("Col {c}"),
                        cards: vec![BoardCard {
                            id: format!("card-{c}"),
                            children: vec![draw_node(tc, 0, counter)],
                        }],
                    })
                    .collect(),
            }
        }
        _ => Node::Gap {
            size: GapSize::Medium,
        },
    }
}

#[test]
fn total_renderer_never_panics_and_never_overflows() {
    let mut harness = Harness::new(800.);
    hegel::hegel(|tc| {
        let width = tc
            .draw(gs::integers::<u16>().min_value(320).max_value(1440))
            as f32;
        let mut counter = 0;
        let node = draw_node(&tc, 2, &mut counter);
        harness.show(node, width);
        harness.assert_layout_clean(width);
    });
}

#[test]
fn click_fidelity_emits_exact_declared_action() {
    let mut harness = Harness::new(800.);
    hegel::hegel(|tc| {
        let width = tc
            .draw(gs::integers::<u16>().min_value(360).max_value(1440))
            as f32;
        let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(6));
        let pick =
            tc.draw(gs::integers::<usize>().min_value(0).max_value(count - 1));
        let buttons: Vec<Node> = (0..count)
            .map(|i| Node::Button {
                label: format!("Action {i}"),
                action: format!("do-{i}"),
                args: json!({ "idx": i, "tag": format!("t{i}") }),
                kind: Kind::Secondary,
                icon: None,
                size: ButtonSize::Medium,
                wide: false,
                detail: None,
            })
            .collect();
        harness.show(Node::Stack { children: buttons }, width);
        harness.assert_layout_clean(width);

        let target_label = format!("Action {pick}");
        let el = harness
            .probed()
            .into_iter()
            .find(|e| e.text == target_label)
            .unwrap_or_else(|| {
                panic!("missing rendered button {target_label:?}")
            });
        harness
            .cx
            .simulate_click(el.bounds.center(), Modifiers::none());
        harness.cx.run_until_parked();

        let expected = Act::Plugin {
            action: format!("do-{pick}"),
            args: json!({ "idx": pick, "tag": format!("t{pick}") }),
        };
        let got: Vec<Act> = harness.acted.borrow().clone();
        assert_eq!(got, vec![expected]);
    });
}

#[test]
fn resize_round_trip_preserves_rendered_controls() {
    let mut harness = Harness::new(800.);
    hegel::hegel(|tc| {
        let w1 = tc.draw(gs::integers::<u16>().min_value(360).max_value(1440))
            as f32;
        let w2 = tc.draw(gs::integers::<u16>().min_value(360).max_value(1440))
            as f32;
        let mut counter = 0;
        let node = draw_node(&tc, 2, &mut counter);

        harness.show(node.clone(), w1);
        harness.assert_layout_clean(w1);
        let first: Vec<(String, &'static str)> = harness
            .probed()
            .into_iter()
            .map(|e| (e.id, e.kind))
            .collect();

        harness.show(node.clone(), w2);
        harness.assert_layout_clean(w2);

        harness.show(node, w1);
        harness.assert_layout_clean(w1);
        let after: Vec<(String, &'static str)> = harness
            .probed()
            .into_iter()
            .map(|e| (e.id, e.kind))
            .collect();

        assert_eq!(first, after);
    });
}

#[test]
fn section_inside_row_fits_narrow_viewport() {
    let mut harness = Harness::new(360.);
    harness.show(
        Node::Row {
            children: vec![Node::Section {
                id: "s1".to_owned(),
                title: "a moderately long label with spaces".to_owned(),
                open: false,
                small: false,
                lead: Vec::new(),
                children: Vec::new(),
            }],
        },
        360.,
    );
    harness.assert_layout_clean(360.);
}

#[test]
fn square_in_row_keeps_long_text_beside_not_below() {
    use heiko_ui_tree::SquareLook;

    let mut harness = Harness::new(360.);
    harness.show(
        Node::Row {
            children: vec![
                Node::Square {
                    label: String::new(),
                    style: SquareLook::Quiet,
                    tone: Ink::Info,
                    action: None,
                    args: serde_json::Value::Null,
                },
                Node::Toned {
                    text: "Compare default auto, a matching committed plan, \
                           and unitPlan = null on a pinned representative \
                           workspace for cold first builds."
                        .to_owned(),
                    tone: Tone::Neutral,
                    mono: false,
                },
            ],
        },
        360.,
    );
    harness.assert_layout_clean(360.);
    let probed = harness.probed();
    let sq = probed
        .iter()
        .find(|el| el.kind == "square")
        .expect("square must be probed");
    let text = probed
        .iter()
        .find(|el| el.kind == "row-rest")
        .expect("row body beside square must be probed");
    let sq_right: f32 =
        f32::from(sq.bounds.origin.x) + f32::from(sq.bounds.size.width);
    let sq_bottom: f32 =
        f32::from(sq.bounds.origin.y) + f32::from(sq.bounds.size.height);
    let text_x: f32 = text.bounds.origin.x.into();
    let text_y: f32 = text.bounds.origin.y.into();
    assert!(
        text_x >= sq_right - 1.0,
        "text must sit beside square (text_x={text_x:.1} < sq_right={sq_right:.1})"
    );
    assert!(
        text_y < sq_bottom,
        "text must not wrap below square (text_y={text_y:.1} >= sq_bottom={sq_bottom:.1})"
    );
}
