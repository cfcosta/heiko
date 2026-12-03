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
use heiko_ui_kit::{
    probe,
    theme::{Theme, ToolKind},
};
use heiko_ui_tree::{
    Act,
    BoardCard,
    BoardColumn,
    ButtonSize,
    Draw,
    GapSize,
    GraphNode,
    Ink,
    KeyValue,
    Kind,
    MarkState,
    Node,
    Segment,
    SquareLook,
    StepState,
    Tab,
    TickLabel,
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
        let theme = Theme::heiko();
        let acted = self.acted.clone();
        let width = *self.width.borrow();
        let draw = Draw::new(&theme, "laws")
            .on_act(Rc::new(move |act, _| acted.borrow_mut().push(act)))
            .width(width)
            .window((width, 900.));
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
            // What follows a leading square is not a control: it may be
            // room alone, and so of no height.
            if el.kind != "row-rest" && (w <= 0. || h <= 0.) {
                problems.push(format!(
                    "{}({:?}) zero size ({w:.1}x{h:.1})",
                    el.kind, el.id
                ));
            }
            if probe::runs_out(el, &elements, width) {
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
    const INKS: [Ink; 10] = [
        Ink::Neutral,
        Ink::Good,
        Ink::Warn,
        Ink::Bad,
        Ink::Info,
        Ink::Teal,
        Ink::Cyan,
        Ink::Purple,
        Ink::Yellow,
        Ink::Bright,
    ];
    INKS[below(tc, INKS.len())]
}

/// A number under `count`.
fn below(tc: &TestCase, count: usize) -> usize {
    tc.draw(gs::integers::<usize>().min_value(0).max_value(count - 1))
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
    words[below(tc, words.len())].to_owned()
}

/// What a control says: a word or two. A button or a segment never
/// shrinks under its label.
fn draw_word(tc: &TestCase) -> String {
    let words = ["ok", "cancel", "retry", "start a run", "P2"];
    words[below(tc, words.len())].to_owned()
}

fn link() -> heiko_ui_plugin::view::Link {
    heiko_ui_plugin::view::Link::page("notes")
}

fn next(counter: &mut usize) -> String {
    *counter += 1;
    format!("n{}", *counter)
}

/// A piece small enough for a table's cell, a board's card or a line:
/// words, marks and measures, with any text where text is data.
fn draw_cell(tc: &TestCase, counter: &mut usize) -> Node {
    let id = next(counter);
    match below(tc, 20) {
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
        6 => Node::Toned {
            text: draw_label(tc),
            tone: draw_tone(tc),
            mono: tc.draw(gs::booleans()),
        },
        7 => Node::Button {
            label: format!("btn-{id}"),
            action: format!("act-{id}"),
            args: json!({ "id": id }),
            kind: [Kind::Primary, Kind::Secondary, Kind::Danger, Kind::Hot]
                [below(tc, 4)],
            icon: None,
            size: [ButtonSize::Small, ButtonSize::Medium, ButtonSize::Large]
                [below(tc, 3)],
            wide: tc.draw(gs::booleans()),
            detail: tc.draw(gs::booleans()).then(|| draw_label(tc)),
        },
        8 => Node::Button {
            label: String::new(),
            action: format!("act-{id}"),
            args: json!({ "id": id }),
            kind: Kind::Secondary,
            icon: Some(["plus", "search", "no-such-icon"][below(tc, 3)].into()),
            size: ButtonSize::Small,
            wide: false,
            detail: None,
        },
        9 => Node::Link {
            label: draw_label(tc),
            to: link(),
        },
        10 => Node::Ticks {
            lit: tc.draw(gs::integers::<u32>().max_value(30)),
            total: tc.draw(gs::integers::<u32>().max_value(30)),
            tone: draw_ink(tc),
            marked: tc.draw(
                gs::vecs(gs::integers::<u32>().max_value(30)).max_size(3),
            ),
            labels: (0..below(tc, 3))
                .map(|n| TickLabel {
                    at: n as u32 * 7,
                    text: format!("0.{n}"),
                })
                .collect(),
        },
        11 => Node::Pips {
            tones: (0..below(tc, 6)).map(|_| draw_ink(tc)).collect(),
        },
        12 => Node::Mark {
            state: [
                MarkState::Working,
                MarkState::Asks,
                MarkState::Failing,
                MarkState::Met,
                MarkState::Limit,
                MarkState::Cap,
                MarkState::Idle,
            ][below(tc, 7)],
            count: tc
                .draw(gs::booleans())
                .then(|| tc.draw(gs::integers::<u32>().max_value(120))),
        },
        13 => Node::Stamp {
            label: draw_label(tc),
            tone: draw_ink(tc),
        },
        14 => Node::Square {
            label: if tc.draw(gs::booleans()) {
                draw_word(tc)
            } else {
                String::new()
            },
            style: [
                SquareLook::Quiet,
                SquareLook::Outlined,
                SquareLook::Filled,
            ][below(tc, 3)],
            tone: draw_ink(tc),
            action: tc.draw(gs::booleans()).then(|| format!("act-{id}")),
            args: json!({ "id": id }),
        },
        15 => Node::Slip {
            text: draw_label(tc),
            tone: draw_ink(tc),
            dashed: tc.draw(gs::booleans()),
            to: tc.draw(gs::booleans()).then(link),
        },
        16 => Node::Figure {
            text: ["4", "14:00", "0.82"][below(tc, 3)].to_owned(),
        },
        17 => Node::Kanji {
            text: ["的", "R1", "is-3f2a"][below(tc, 3)].to_owned(),
            tone: draw_ink(tc),
        },
        18 => Node::Icon {
            name: ["memory", "plus", "no-such-icon"][below(tc, 3)].to_owned(),
            tone: draw_tone(tc),
        },
        _ => Node::Status {
            text: draw_label(tc),
            detail: tc.draw(gs::booleans()).then(|| draw_word(tc)),
            tone: draw_tone(tc),
        },
    }
}

/// Any piece that holds no other.
fn draw_leaf(tc: &TestCase, counter: &mut usize) -> Node {
    let id = next(counter);
    match below(tc, 40) {
        0 => Node::Title {
            text: draw_label(tc),
            subtitle: tc.draw(gs::booleans()).then(|| draw_label(tc)),
            tone: draw_ink(tc),
        },
        1 => Node::Empty {
            text: draw_label(tc),
        },
        2 => Node::Rows {
            rows: (0..below(tc, 4))
                .map(|i| KeyValue {
                    key: format!("k{i}"),
                    value: draw_label(tc),
                })
                .collect(),
        },
        3 => Node::Markdown {
            text: format!(
                "# {}\n\n- `{id}`\n- {}\n\n| a | b |\n|---|---|\n| 1 | 2 |",
                draw_label(tc),
                draw_label(tc)
            ),
        },
        4 => Node::Progress {
            share: [-1., 0., 0.004, 0.5, 1., 7.][below(tc, 6)],
            label: tc.draw(gs::booleans()).then(|| draw_label(tc)),
        },
        5 => Node::Code {
            lang: tc.draw(gs::booleans()).then(|| "rust".to_owned()),
            text: format!("fn {id}() {{\n    {}\n}}", draw_label(tc)),
            first_line: tc.draw(gs::booleans()).then_some(41),
        },
        6 => Node::Rule,
        7 => Node::Gap {
            size: [GapSize::Small, GapSize::Medium, GapSize::Large]
                [below(tc, 3)],
        },
        8 => Node::Switch {
            label: draw_label(tc),
            detail: tc.draw(gs::booleans()).then(|| draw_label(tc)),
            on: tc.draw(gs::booleans()),
            action: format!("act-{id}"),
            args: json!({ "id": id }),
        },
        9 => Node::Input {
            id,
            placeholder: tc.draw(gs::booleans()).then(|| draw_label(tc)),
            multiline: tc.draw(gs::booleans()),
            submit: Some("send".to_owned()),
            keep: false,
            secret: tc.draw(gs::booleans()),
            focus: None,
        },
        10 => Node::Qr {
            text: draw_label(tc),
            size: 120.,
            offset: tc.draw(gs::booleans()),
        },
        11 => Node::Diff {
            text: format!(
                "@@ -1,2 +1,2 @@\n context\n-{}\n+{}\n",
                draw_label(tc),
                draw_label(tc)
            ),
            path: tc.draw(gs::booleans()).then(|| "src/lib.rs".to_owned()),
        },
        12 => Node::Marked {
            text: draw_label(tc),
            spans: (0..below(tc, 3))
                .map(|_| {
                    (
                        tc.draw(gs::integers::<u32>().max_value(60)),
                        tc.draw(gs::integers::<u32>().max_value(60)),
                    )
                })
                .collect(),
        },
        13 => Node::Spacer,
        14 => Node::Graph {
            height: [2., 12.5, 90.][below(tc, 3)],
            nodes: (0..below(tc, 5))
                .map(|n| GraphNode {
                    id: format!("g{n}"),
                    label: tc.draw(gs::booleans()).then(|| draw_label(tc)),
                    x: [-0.5, 0., 0.3, 0.5, 1., 1.5][below(tc, 6)],
                    y: [0., 0.5, 1.][below(tc, 3)],
                    tone: draw_tone(tc),
                    focus: tc.draw(gs::booleans()),
                    to: tc.draw(gs::booleans()).then(link),
                })
                .collect(),
            edges: (0..below(tc, 5))
                .map(|_| {
                    (format!("g{}", below(tc, 6)), format!("g{}", below(tc, 6)))
                })
                .collect(),
        },
        15 => Node::Segments {
            choices: (0..below(tc, 4))
                .map(|n| Segment {
                    label: draw_word(tc),
                    value: json!(n),
                })
                .collect(),
            picked: json!(below(tc, 4)),
            action: format!("act-{id}"),
            args: json!({ "id": id }),
        },
        16 => Node::Step {
            label: "a".to_owned(),
            tool: ["read", "exec_command", "memory_recall"][below(tc, 3)]
                .to_owned(),
            kind: [
                None,
                Some(ToolKind::Look),
                Some(ToolKind::Search),
                Some(ToolKind::Change),
                Some(ToolKind::Run),
                Some(ToolKind::Reach),
                Some(ToolKind::People),
            ][below(tc, 7)],
            subject: draw_label(tc),
            receipt: if tc.draw(gs::booleans()) {
                draw_label(tc)
            } else {
                String::new()
            },
            state: [
                StepState::Done,
                StepState::Running,
                StepState::Failed,
                StepState::Waits,
                StepState::Stopped,
            ][below(tc, 5)],
        },
        17 => Node::Invalid {
            why: draw_label(tc),
        },
        // Pieces only the interface draws, which keeps none here.
        18 => match below(tc, 7) {
            0 => Node::Image {
                key: id,
                mime: "image/png".to_owned(),
                fetch: json!({}),
                height: None,
            },
            1 => Node::Terminal {
                id,
                text: draw_label(tc),
                cols: 80,
                rows: 24,
                live: false,
                fold: tc.draw(gs::booleans()),
            },
            2 => Node::Ticker {
                id,
                since: 0,
                until: tc.draw(gs::booleans()).then_some(90_000),
            },
            3 => Node::Due { id, at: 0 },
            4 => Node::Ago { id, at: 0 },
            5 => Node::Fetched {
                key: id,
                fetch: json!({}),
            },
            _ => Node::Toggle {
                rest: serde_json::Map::new(),
            },
        },
        _ => draw_cell(tc, counter),
    }
}

fn draw_cells(tc: &TestCase, most: usize, counter: &mut usize) -> Vec<Node> {
    (0..below(tc, most + 1))
        .map(|_| draw_cell(tc, counter))
        .collect()
}

/// A board of any shape: no columns, empty columns, cards of nothing,
/// titles of any length.
fn draw_board(tc: &TestCase, counter: &mut usize) -> Node {
    Node::Board {
        action: "move".to_owned(),
        columns: (0..below(tc, 6))
            .map(|c| BoardColumn {
                id: format!("col-{c}"),
                title: draw_label(tc),
                cards: (0..below(tc, 4))
                    .map(|_| BoardCard {
                        id: next(counter),
                        children: draw_cells(tc, 3, counter),
                    })
                    .collect(),
            })
            .collect(),
    }
}

/// A table whose rows hold any number of cells, whatever its head and
/// its widths say. No column's share is so small that a control cannot
/// fit in it: how the width is shared is the plugin's to say.
fn draw_table(tc: &TestCase, counter: &mut usize) -> Node {
    Node::Table {
        head: (0..below(tc, 5)).map(|_| draw_label(tc)).collect(),
        rows: (0..below(tc, 5))
            .map(|_| draw_cells(tc, 4, counter))
            .collect(),
        widths: (0..below(tc, 6))
            .map(|_| [1., 1.5, 2.][below(tc, 3)])
            .collect(),
    }
}

fn draw_node(tc: &TestCase, depth: usize, counter: &mut usize) -> Node {
    if depth == 0 {
        return draw_leaf(tc, counter);
    }
    let id = next(counter);
    let held = |most: usize, counter: &mut usize| -> Vec<Node> {
        (0..below(tc, most + 1))
            .map(|_| draw_node(tc, depth - 1, counter))
            .collect()
    };
    match below(tc, 20) {
        0 => Node::Stack {
            children: held(3, counter),
        },
        1 => Node::Row {
            children: held(3, counter),
        },
        2 => Node::Card {
            children: held(2, counter),
        },
        3 => Node::Band {
            children: held(2, counter),
        },
        4 => Node::Section {
            id,
            title: draw_label(tc),
            open: tc.draw(gs::booleans()),
            small: tc.draw(gs::booleans()),
            lead: draw_cells(tc, 2, counter),
            children: held(2, counter),
        },
        5 => Node::Tabs {
            id,
            tabs: (0..below(tc, 4))
                .map(|_| Tab {
                    label: draw_label(tc),
                    children: held(1, counter),
                })
                .collect(),
        },
        6 => draw_board(tc, counter),
        7 => Node::Header {
            title: draw_label(tc),
            meta: tc.draw(gs::booleans()).then(|| draw_label(tc)),
            actions: draw_cells(tc, 2, counter),
        },
        8 => draw_table(tc, counter),
        9 => Node::List {
            items: held(3, counter),
        },
        // What leads a line keeps its width, so it holds a word or two
        // and leaves the last its room.
        10 => Node::Line {
            children: (0..below(tc, 3))
                .map(|_| Node::Mono {
                    text: draw_word(tc),
                })
                .chain(std::iter::once(draw_cell(tc, counter)))
                .collect(),
        },
        11 => Node::Scroll {
            height: [None, Some(0.), Some(6.), Some(400.)][below(tc, 4)],
            children: held(3, counter),
        },
        12 => Node::Rail {
            children: held(3, counter),
        },
        13 => Node::Keys {
            id,
            keys: vec!["enter".to_owned()],
            through: Vec::new(),
            action: "key".to_owned(),
            focus: None,
            children: held(2, counter),
        },
        14 => Node::Modal {
            title: draw_label(tc),
            children: held(2, counter),
            dismiss: tc.draw(gs::booleans()).then(|| "close".to_owned()),
        },
        _ => draw_leaf(tc, counter),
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

/// Law: a board of any shape (no columns, empty columns, cards of
/// nothing, titles of any length) keeps the layout laws at any width,
/// side by side or as tabs.
#[test]
fn a_board_of_any_shape_keeps_the_layout_laws() {
    let mut harness = Harness::new(800.);
    hegel::hegel(|tc| {
        let width = tc
            .draw(gs::integers::<u16>().min_value(320).max_value(1440))
            as f32;
        let mut counter = 0;
        harness.show(draw_board(&tc, &mut counter), width);
        harness.assert_layout_clean(width);
    });
}

fn column(id: &str, title: &str, cards: Vec<Vec<Node>>) -> BoardColumn {
    BoardColumn {
        id: id.to_owned(),
        title: title.to_owned(),
        cards: cards
            .into_iter()
            .enumerate()
            .map(|(n, children)| BoardCard {
                id: format!("{id}-{n}"),
                children,
            })
            .collect(),
    }
}

/// Pinned: a board with no columns, one whose columns are all empty,
/// and one with a card of nothing beside a card whose title and pill
/// are one endless word, wide and on a phone.
#[test]
fn a_board_takes_nothing_empty_columns_and_endless_titles() {
    let endless = ENDLESS;
    let boards = [
        Vec::new(),
        vec![
            column("a", "Ready", Vec::new()),
            column("b", endless, Vec::new()),
        ],
        vec![
            column(
                "a",
                endless,
                vec![
                    Vec::new(),
                    vec![
                        Node::Text {
                            text: endless.repeat(3),
                        },
                        Node::Pill {
                            text: endless.to_owned(),
                            tone: Tone::Info,
                        },
                        Node::Link {
                            label: endless.to_owned(),
                            to: link(),
                        },
                    ],
                ],
            ),
            column("b", "Done", Vec::new()),
        ],
    ];
    let mut harness = Harness::new(800.);
    for columns in boards {
        for width in [320., 419., 420., 1440.] {
            harness.show(
                Node::Board {
                    action: "move".to_owned(),
                    columns: columns.clone(),
                },
                width,
            );
            harness.assert_layout_clean(width);
        }
    }
}

/// Law: a table whose rows are ragged (more cells than the head, fewer,
/// none; more widths than columns, or none) keeps the layout laws at
/// any width.
#[test]
fn a_table_with_ragged_rows_keeps_the_layout_laws() {
    let mut harness = Harness::new(800.);
    hegel::hegel(|tc| {
        let width = tc
            .draw(gs::integers::<u16>().min_value(320).max_value(1440))
            as f32;
        let mut counter = 0;
        harness.show(draw_table(&tc, &mut counter), width);
        harness.assert_layout_clean(width);
    });
}

/// Pinned: no head over a row of nothing, and a row twice as wide as
/// its head and its widths, as columns and as a phone's wrapped rows.
#[test]
fn a_table_takes_no_head_an_empty_row_and_a_wide_one() {
    let cell = |text: &str| Node::Stamp {
        label: text.to_owned(),
        tone: Ink::Info,
    };
    let tables = [
        (Vec::new(), vec![Vec::new()], Vec::new()),
        (
            vec!["Rule".to_owned(), "State".to_owned()],
            vec![
                (0..4).map(|n| cell(&format!("cell {n}"))).collect(),
                Vec::new(),
                vec![cell("one")],
            ],
            vec![2., 1.],
        ),
    ];
    let mut harness = Harness::new(800.);
    for (head, rows, widths) in tables {
        for width in [320., 719., 720., 1440.] {
            harness.show(
                Node::Table {
                    head: head.clone(),
                    rows: rows.clone(),
                    widths: widths.clone(),
                },
                width,
            );
            harness.assert_layout_clean(width);
        }
    }
}

/// The bars each drawn row of bars says it has.
fn bars_drawn(harness: &mut Harness) -> Vec<usize> {
    harness
        .probed()
        .into_iter()
        .filter(|el| el.kind == "bars")
        .map(|el| el.text.parse().expect("a count of bars"))
        .collect()
}

fn ticks(lit: u32, total: u32, marked: Vec<u32>, labels: Vec<u32>) -> Node {
    Node::Ticks {
        lit,
        total,
        tone: Ink::Bad,
        marked,
        labels: labels
            .into_iter()
            .map(|at| TickLabel {
                at,
                text: format!("0.{at}"),
            })
            .collect(),
    }
}

/// Law: ticks with any lit, total, marks and labels draw without a
/// panic, inside their width, and never with more bars than the kit
/// allows or than their total.
#[test]
fn ticks_never_draw_more_bars_than_the_kit_allows() {
    use heiko_ui_kit::components::BARS;

    let mut harness = Harness::new(800.);
    hegel::hegel(|tc| {
        let width = tc
            .draw(gs::integers::<u16>().min_value(320).max_value(1440))
            as f32;
        let total = tc.draw(gs::integers::<u32>());
        let node = ticks(
            tc.draw(gs::integers::<u32>()),
            total,
            tc.draw(gs::vecs(gs::integers::<u32>()).max_size(8)),
            tc.draw(gs::vecs(gs::integers::<u32>()).max_size(8)),
        );
        harness.show(node, width);
        harness.assert_layout_clean(width);
        let drawn = bars_drawn(&mut harness);
        assert!(drawn.len() <= 1, "one row of bars: {drawn:?}");
        for bars in drawn {
            assert!(bars <= BARS && bars <= total as usize, "{bars} bars");
        }
    });
}

/// Pinned: ticks of nothing draw no bar; more lit than there are, marks
/// and labels past the end, and the largest total draw the kit's most.
#[test]
fn ticks_of_nothing_overfull_and_huge() {
    use heiko_ui_kit::components::BARS;

    let mut harness = Harness::new(800.);
    for (node, bars) in [
        (ticks(5, 0, vec![0, 7], vec![0]), None),
        (
            ticks(9, 3, vec![2, 3, u32::MAX], vec![3, u32::MAX]),
            Some(3),
        ),
        (
            ticks(u32::MAX, u32::MAX, vec![u32::MAX - 1], vec![0]),
            Some(BARS),
        ),
        (ticks(0, 21, Vec::new(), Vec::new()), Some(BARS)),
    ] {
        for width in [320., 1440.] {
            harness.show(node.clone(), width);
            harness.assert_layout_clean(width);
            assert_eq!(bars_drawn(&mut harness), Vec::from_iter(bars));
        }
    }
}

const ENDLESS: &str = "verylongunbrokentokenwithoutanyspacesatall1234567890";

/// Pinned: a header's small print that is one endless word wraps inside
/// the head, and does not run out of a phone's width.
#[test]
fn a_header_keeps_endless_small_print_inside_its_width() {
    let mut harness = Harness::new(320.);
    harness.show(
        Node::Header {
            title: "ok".to_owned(),
            meta: Some(ENDLESS.to_owned()),
            actions: Vec::new(),
        },
        320.,
    );
    harness.assert_layout_clean(320.);
}

/// Pinned: a link that is one endless word is cut inside whatever holds
/// it, at a phone's width.
#[test]
fn an_endless_link_stays_inside_what_holds_it() {
    let endless = || Node::Link {
        label: ENDLESS.to_owned(),
        to: link(),
    };
    let word = || Node::Mono {
        text: "start a run".to_owned(),
    };
    let held = [
        ("alone", endless()),
        (
            "a row",
            Node::Row {
                children: vec![word(), endless()],
            },
        ),
        (
            "a line",
            Node::Line {
                children: vec![word(), endless()],
            },
        ),
        (
            "a header",
            Node::Header {
                title: "ok".to_owned(),
                meta: None,
                actions: vec![endless(), endless()],
            },
        ),
        (
            "a small section",
            Node::Section {
                id: "s".to_owned(),
                title: "ok".to_owned(),
                open: true,
                small: true,
                lead: vec![endless(), endless()],
                children: vec![endless()],
            },
        ),
        (
            "a list in a row",
            Node::Row {
                children: vec![Node::List {
                    items: vec![endless()],
                }],
            },
        ),
        (
            "a card in a rail",
            Node::Rail {
                children: vec![Node::Card {
                    children: vec![endless()],
                }],
            },
        ),
        (
            "a table",
            Node::Table {
                head: Vec::new(),
                rows: vec![vec![endless(), endless()]],
                widths: Vec::new(),
            },
        ),
    ];
    let mut harness = Harness::new(320.);
    let mut problems = Vec::new();
    for (name, node) in held {
        harness.show(node, 320.);
        let found =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                harness.assert_layout_clean(320.)
            }));
        if found.is_err() {
            problems.push(name);
        }
    }
    assert!(problems.is_empty(), "runs out of: {problems:?}");
}

/// Pinned: a progress whose label is one endless word, beside other
/// things in a row, keeps its bars inside a phone's width.
#[test]
fn a_progress_with_an_endless_label_keeps_its_bars_in_a_row() {
    let mut harness = Harness::new(320.);
    harness.show(
        Node::Row {
            children: vec![Node::Progress {
                share: 0.5,
                label: Some(ENDLESS.to_owned()),
            }],
        },
        320.,
    );
    harness.assert_layout_clean(320.);
}

/// Pinned: a row that is a square and then room alone draws: what
/// follows the square has no height, and is no control.
#[test]
fn a_square_before_room_alone_is_no_zero_size_control() {
    let mut harness = Harness::new(360.);
    harness.show(
        Node::Row {
            children: vec![
                Node::Square {
                    label: "1".to_owned(),
                    style: SquareLook::Outlined,
                    tone: Ink::Info,
                    action: None,
                    args: serde_json::Value::Null,
                },
                Node::Spacer,
            ],
        },
        360.,
    );
    harness.assert_layout_clean(360.);
    assert!(harness.probed().iter().any(|el| el.kind == "square"));
}

/// A small section is a line of the feed, and the line is its control
/// (ADR 0075): no word says "open" or "fold" on it, closed or open.
#[test]
fn a_small_section_says_neither_open_nor_fold() {
    let mut harness = Harness::new(720.);
    for open in [false, true] {
        harness.show(
            Node::Section {
                id: "s".to_owned(),
                title: "Recalled 3 notes".to_owned(),
                open,
                small: true,
                lead: Vec::new(),
                children: vec![Node::Text {
                    text: "a note".to_owned(),
                }],
            },
            720.,
        );
        harness.assert_layout_clean(720.);
        let words: Vec<String> = harness
            .probed()
            .into_iter()
            .filter(|el| el.text == "open" || el.text == "fold")
            .map(|el| format!("{}({:?})", el.kind, el.text))
            .collect();
        assert!(words.is_empty(), "open={open}: {words:?}");
    }
}

/// Pinned: what leads a small section shares its one line: a word
/// beside one endless word is squeezed, but never to nothing.
#[test]
fn a_small_sections_lead_squeezes_no_piece_to_nothing() {
    let mut harness = Harness::new(360.);
    harness.show(
        Node::Section {
            id: "s".to_owned(),
            title: "ok".to_owned(),
            open: false,
            small: true,
            lead: vec![
                Node::Text {
                    text: ENDLESS.to_owned(),
                },
                Node::Pill {
                    text: "ok".to_owned(),
                    tone: Tone::Neutral,
                },
            ],
            children: Vec::new(),
        },
        360.,
    );
    harness.assert_layout_clean(360.);
}
