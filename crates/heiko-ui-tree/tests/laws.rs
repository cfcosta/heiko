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
    BarLabel,
    BarsLook,
    BoardCard,
    BoardColumn,
    ButtonSize,
    Draw,
    GapSize,
    GraphNode,
    KeyValue,
    Kind,
    Node,
    Segment,
    State,
    StepState,
    Tab,
    Tone,
};
use serde_json::json;

type Acted = Rc<RefCell<Vec<Act>>>;

struct Sandbox {
    node: Rc<RefCell<Node>>,
    width: Rc<RefCell<f32>>,
    origin: Rc<RefCell<(f32, f32)>>,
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
            .window((width, 900.))
            .origin(*self.origin.borrow());
        let drawn = draw.draw(&self.node.borrow(), cx);
        div().w(px(width)).child(drawn)
    }
}

struct Harness {
    cx: VisualTestContext,
    node: Rc<RefCell<Node>>,
    width: Rc<RefCell<f32>>,
    origin: Rc<RefCell<(f32, f32)>>,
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
        let origin = Rc::new(RefCell::new((0., 0.)));
        let acted: Acted = Rc::default();
        let window = app.open_window(size(px(width), px(900.)), {
            let (node, width_cell, origin, acted) = (
                node.clone(),
                width_cell.clone(),
                origin.clone(),
                acted.clone(),
            );
            move |_, _| Sandbox {
                node,
                width: width_cell,
                origin,
                acted,
            }
        });
        let cx = VisualTestContext::from_window(window.into(), &app);
        Self {
            cx,
            node,
            width: width_cell,
            origin,
            acted,
        }
    }

    /// Shows `node` on a screen `width` wide whose corner is at `origin`
    /// in a window `window` wide, as the phone preview draws a phone.
    fn show_at(
        &mut self,
        node: Node,
        width: f32,
        origin: (f32, f32),
        window: f32,
    ) {
        *self.node.borrow_mut() = node;
        *self.width.borrow_mut() = width;
        *self.origin.borrow_mut() = origin;
        self.acted.borrow_mut().clear();
        self.cx.simulate_resize(size(px(window), px(900.)));
        self.cx.run_until_parked();
        self.cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    fn show(&mut self, node: Node, width: f32) {
        *self.node.borrow_mut() = node;
        *self.width.borrow_mut() = width;
        *self.origin.borrow_mut() = (0., 0.);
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

const STATES: [State; 10] = [
    State::Working,
    State::Done,
    State::Met,
    State::Stopped,
    State::Ask,
    State::Ready,
    State::Flagged,
    State::Held,
    State::Goal,
    State::Idle,
];

fn draw_state(tc: &TestCase) -> State {
    STATES[below(tc, STATES.len())]
}

const KINDS: [Kind; 3] = [Kind::Primary, Kind::Plain, Kind::Ghost];
const SIZES: [ButtonSize; 3] =
    [ButtonSize::Small, ButtonSize::Medium, ButtonSize::Large];

/// A count, or none.
fn draw_count(tc: &TestCase) -> Option<u32> {
    tc.draw(gs::booleans())
        .then(|| tc.draw(gs::integers::<u32>().max_value(120)))
}

/// Labels under a row of bars.
fn draw_bar_labels(tc: &TestCase) -> Vec<BarLabel> {
    (0..below(tc, 3))
        .map(|n| BarLabel {
            at: n as u32 * 7,
            text: format!("0.{n}"),
        })
        .collect()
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
        },
        4 => Node::Badge {
            text: draw_label(tc),
            hot: tc.draw(gs::booleans()),
        },
        5 => Node::Pill {
            text: draw_label(tc),
            mono: tc.draw(gs::booleans()),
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
            kind: KINDS[below(tc, 3)],
            icon: tc
                .draw(gs::booleans())
                .then(|| ["plus", "no-such-icon"][below(tc, 2)].into()),
            size: SIZES[below(tc, 3)],
            wide: tc.draw(gs::booleans()),
        },
        8 => Node::Button {
            label: String::new(),
            action: format!("act-{id}"),
            args: json!({ "id": id }),
            kind: KINDS[below(tc, 3)],
            icon: Some(["plus", "search", "no-such-icon"][below(tc, 3)].into()),
            size: SIZES[below(tc, 3)],
            wide: false,
        },
        9 => Node::Link {
            label: draw_label(tc),
            to: link(),
        },
        10 => Node::Bars {
            lit: tc.draw(gs::integers::<u32>().max_value(30)),
            total: tc.draw(gs::integers::<u32>().max_value(30)),
            look: [BarsLook::Calm, BarsLook::Hot][below(tc, 2)],
            marks: tc.draw(
                gs::vecs(gs::integers::<u32>().max_value(30)).max_size(3),
            ),
            labels: draw_bar_labels(tc),
        },
        11 => Node::Num {
            text: draw_label(tc),
        },
        12 | 13 => Node::Status {
            state: draw_state(tc),
            count: draw_count(tc),
            label: tc.draw(gs::booleans()).then(|| draw_label(tc)),
        },
        14 => Node::Tool {
            name: draw_label(tc),
        },
        15 => Node::Say {
            text: format!("{} and `{}`", draw_label(tc), id),
        },
        16 => Node::Figure {
            text: ["4", "14:00", "0.82"][below(tc, 3)].to_owned(),
        },
        _ => Node::Icon {
            name: ["memory", "plus", "no-such-icon"][below(tc, 3)].to_owned(),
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
        4 => Node::Note {
            title: draw_label(tc),
            pill: tc.draw(gs::booleans()).then(|| draw_word(tc)),
            links: tc.draw(gs::booleans()).then(|| "2 links".to_owned()),
            age: tc.draw(gs::booleans()).then(|| "3 days ago".to_owned()),
            text: if tc.draw(gs::booleans()) {
                draw_label(tc)
            } else {
                String::new()
            },
            to: tc.draw(gs::booleans()).then(link),
            action: tc.draw(gs::booleans()).then(|| format!("act-{id}")),
            args: json!({ "id": id }),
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
            // A line icon by name, one the kit lacks too.
            icon: [None, Some("goal"), Some("note"), Some("no-such-icon")]
                [below(tc, 4)]
            .map(str::to_owned),
        },
        17 => Node::Invalid {
            why: draw_label(tc),
        },
        19 => Node::Search {
            id,
            placeholder: tc.draw(gs::booleans()).then(|| draw_label(tc)),
            submit: tc.draw(gs::booleans()).then(|| "find".to_owned()),
            focus: None,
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

/// A row of a list of changes, with any id, title and trailing pieces.
fn draw_change(tc: &TestCase, counter: &mut usize) -> Node {
    let id = next(counter);
    Node::Change {
        id: tc.draw(gs::booleans()).then(|| draw_word(tc)),
        title: draw_label(tc),
        mono: tc.draw(gs::booleans()),
        named: false,
        trailing: draw_cells(tc, 2, counter),
        to: tc.draw(gs::booleans()).then(link),
        action: tc.draw(gs::booleans()).then(|| format!("act-{id}")),
        args: json!({ "id": id }),
    }
}

/// A rule's row, with any thresholds, state and actions.
fn draw_rule_row(tc: &TestCase, counter: &mut usize) -> Node {
    Node::RuleRow {
        name: ["R1", "R12", "is-3f2a"][below(tc, 3)].to_owned(),
        text: draw_label(tc),
        checks: if tc.draw(gs::booleans()) {
            format!("checks {}", draw_label(tc))
        } else {
            String::new()
        },
        example: tc.draw(gs::booleans()).then(|| draw_label(tc)),
        total: tc.draw(gs::integers::<u32>().max_value(30)),
        marks: tc
            .draw(gs::vecs(gs::integers::<u32>().max_value(30)).max_size(3)),
        labels: draw_bar_labels(tc),
        state: draw_state(tc),
        count: draw_count(tc),
        actions: draw_cells(tc, 2, counter),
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
        // A list of changes, and a change with something else.
        3 => Node::Card {
            children: (0..below(tc, 4))
                .map(|_| draw_change(tc, counter))
                .chain(tc.draw(gs::booleans()).then(|| Node::Rule))
                .collect(),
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
                    badge: tc.draw(gs::booleans()).then(|| draw_word(tc)),
                    hot: tc.draw(gs::booleans()),
                    children: held(1, counter),
                })
                .collect(),
            before: draw_cells(tc, 1, counter),
        },
        6 => draw_board(tc, counter),
        7 => Node::Header {
            title: draw_label(tc),
            meta: draw_cells(tc, 2, counter),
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
        12 => draw_rule_row(tc, counter),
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
        15 => Node::Server {
            state: draw_state(tc),
            name: draw_word(tc),
            command: draw_label(tc),
            actions: draw_cells(tc, 3, counter),
            children: held(2, counter),
        },
        16 => Node::Setting {
            label: draw_label(tc),
            children: draw_cells(tc, 2, counter),
        },
        17 => draw_change(tc, counter),
        18 => Node::Ask {
            text: draw_label(tc),
            answers: draw_cells(tc, 3, counter),
            children: held(2, counter),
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
                kind: KINDS[i % 3],
                icon: None,
                size: SIZES[i % 3],
                wide: false,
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
                            mono: true,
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
    let cell = |text: &str| Node::Pill {
        text: text.to_owned(),
        mono: true,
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

fn bars(lit: u32, total: u32, marks: Vec<u32>, labels: Vec<u32>) -> Node {
    Node::Bars {
        lit,
        total,
        look: BarsLook::Hot,
        marks,
        labels: labels
            .into_iter()
            .map(|at| BarLabel {
                at,
                text: format!("0.{at}"),
            })
            .collect(),
    }
}

/// Law: bars with any lit, total, marks and labels draw without a
/// panic, inside their width, and never with more bars than the kit
/// allows or than their total. A rule's thresholds are held to the
/// same.
#[test]
fn bars_never_draw_more_bars_than_the_kit_allows() {
    use heiko_ui_kit::components::BARS;

    let mut harness = Harness::new(800.);
    hegel::hegel(|tc| {
        let width = tc
            .draw(gs::integers::<u16>().min_value(320).max_value(1440))
            as f32;
        let total = tc.draw(gs::integers::<u32>());
        let lit = tc.draw(gs::integers::<u32>());
        let marks = tc.draw(gs::vecs(gs::integers::<u32>()).max_size(8));
        let labels = tc.draw(gs::vecs(gs::integers::<u32>()).max_size(8));
        let node = if tc.draw(gs::booleans()) {
            bars(lit, total, marks, labels)
        } else {
            Node::RuleRow {
                name: "R1".to_owned(),
                text: "ok".to_owned(),
                checks: String::new(),
                example: None,
                total,
                marks,
                labels: labels
                    .into_iter()
                    .map(|at| BarLabel {
                        at,
                        text: format!("0.{at}"),
                    })
                    .collect(),
                state: State::Met,
                count: None,
                actions: Vec::new(),
            }
        };
        harness.show(node, width);
        harness.assert_layout_clean(width);
        let drawn = bars_drawn(&mut harness);
        assert!(drawn.len() <= 1, "one row of bars: {drawn:?}");
        for bars in drawn {
            assert!(bars <= BARS && bars <= total as usize, "{bars} bars");
        }
    });
}

/// Pinned: bars of nothing draw no bar; more lit than there are, marks
/// and labels past the end, and the largest total draw the kit's most.
#[test]
fn bars_of_nothing_overfull_and_huge() {
    use heiko_ui_kit::components::BARS;

    let mut harness = Harness::new(800.);
    for (node, count) in [
        (bars(5, 0, vec![0, 7], vec![0]), None),
        (bars(9, 3, vec![2, 3, u32::MAX], vec![3, u32::MAX]), Some(3)),
        (
            bars(u32::MAX, u32::MAX, vec![u32::MAX - 1], vec![0]),
            Some(BARS),
        ),
        (bars(0, 21, Vec::new(), Vec::new()), Some(BARS)),
    ] {
        for width in [320., 1440.] {
            harness.show(node.clone(), width);
            harness.assert_layout_clean(width);
            assert_eq!(bars_drawn(&mut harness), Vec::from_iter(count));
        }
    }
}

const ENDLESS: &str = "verylongunbrokentokenwithoutanyspacesatall1234567890";

/// Pinned: a change row in a row, with a short title and one endless
/// word at its end, stays inside a phone's width (the resize law found
/// it running to 452 of 360).
#[test]
fn a_change_row_keeps_an_endless_trailing_word_inside_its_width() {
    let mut harness = Harness::new(360.);
    harness.show(
        Node::Row {
            children: vec![Node::Change {
                id: None,
                title: "ok".to_owned(),
                mono: false,
                named: false,
                trailing: vec![Node::Text {
                    text: ENDLESS.to_owned(),
                }],
                to: None,
                action: None,
                args: serde_json::Value::Null,
            }],
        },
        360.,
    );
    harness.assert_layout_clean(360.);
}

/// Pinned: a header's small print that is one endless word wraps inside
/// the head, and does not run out of a phone's width.
#[test]
fn a_header_keeps_endless_small_print_inside_its_width() {
    let mut harness = Harness::new(320.);
    harness.show(
        Node::Header {
            title: "ok".to_owned(),
            meta: vec![Node::Num {
                text: ENDLESS.to_owned(),
            }],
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
                meta: vec![endless()],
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
            "a card in a stack",
            Node::Stack {
                children: vec![Node::Card {
                    children: vec![endless()],
                }],
            },
        ),
        (
            "an ask",
            Node::Ask {
                text: ENDLESS.to_owned(),
                answers: vec![Node::Button {
                    label: "hooks.rs".to_owned(),
                    action: "pick".to_owned(),
                    args: serde_json::Value::Null,
                    kind: Kind::Primary,
                    icon: None,
                    size: ButtonSize::Large,
                    wide: false,
                }],
                children: vec![endless()],
            },
        ),
        (
            "a change",
            Node::Card {
                children: vec![Node::Change {
                    id: Some("R6".to_owned()),
                    title: ENDLESS.to_owned(),
                    mono: true,
                    named: false,
                    trailing: vec![endless()],
                    to: None,
                    action: None,
                    args: serde_json::Value::Null,
                }],
            },
        ),
        (
            "a server",
            Node::Server {
                state: State::Ask,
                name: "db".to_owned(),
                command: ENDLESS.to_owned(),
                actions: vec![endless()],
                children: vec![endless()],
            },
        ),
        (
            "a setting",
            Node::Setting {
                label: ENDLESS.to_owned(),
                children: vec![endless()],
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

/// Pinned: bars whose label is one endless word, beside other things
/// in a row, keep inside a phone's width.
#[test]
fn bars_with_an_endless_label_stay_in_a_row() {
    let mut harness = Harness::new(320.);
    harness.show(
        Node::Row {
            children: vec![Node::Bars {
                lit: 10,
                total: 20,
                look: BarsLook::Calm,
                marks: Vec::new(),
                labels: vec![BarLabel {
                    at: 0,
                    text: ENDLESS.to_owned(),
                }],
            }],
        },
        320.,
    );
    harness.assert_layout_clean(320.);
}

/// Pinned: a row that is a status and then room alone draws, and the
/// status is there to find by its name.
#[test]
fn a_status_before_room_alone_is_drawn() {
    let mut harness = Harness::new(360.);
    harness.show(
        Node::Row {
            children: vec![
                Node::Status {
                    state: State::Flagged,
                    count: Some(1),
                    label: Some("1 flagged".to_owned()),
                },
                Node::Spacer,
            ],
        },
        360.,
    );
    harness.assert_layout_clean(360.);
    let found: Vec<String> = harness
        .probed()
        .into_iter()
        .filter(|el| el.kind == "status")
        .map(|el| el.text)
        .collect();
    assert_eq!(found, ["1 flagged"]);
}

/// How wide the status `count` of `state` is drawn, at `width`.
fn status_width(
    harness: &mut Harness,
    state: State,
    count: Option<u32>,
    width: f32,
) -> f32 {
    harness.show(
        Node::Status {
            state,
            count,
            label: None,
        },
        width,
    );
    harness.assert_layout_clean(width);
    let status = harness
        .probed()
        .into_iter()
        .find(|el| el.kind == "status")
        .expect("a status is drawn");
    status.bounds.size.width.into()
}

/// A status shows its count beside its icon only when more than one
/// thing is in its state: no count, a count of none and a count of one
/// are the icon alone, as wide as it, at a phone's and a desktop's
/// widths.
#[test]
fn a_status_counts_only_more_than_one() {
    let mut harness = Harness::new(800.);
    hegel::hegel(|tc| {
        let width = WIDTHS[below(&tc, WIDTHS.len())];
        let state = draw_state(&tc);
        let count = tc.draw(gs::integers::<u32>().max_value(10_000));
        let alone = status_width(&mut harness, state, None, width);
        let counted = status_width(&mut harness, state, Some(count), width);
        if count > 1 {
            assert!(counted > alone, "{count} is not drawn: {counted}");
        } else {
            assert_eq!(counted, alone, "a count of {count} is drawn");
        }
    });
}

/// Pinned: the mark of one flagged call is the flag alone, never a
/// `1` beside it.
#[test]
fn a_status_of_one_is_its_icon_alone() {
    let mut harness = Harness::new(390.);
    let alone = status_width(&mut harness, State::Flagged, None, 390.);
    let one = status_width(&mut harness, State::Flagged, Some(1), 390.);
    let two = status_width(&mut harness, State::Flagged, Some(2), 390.);
    assert_eq!(one, alone);
    assert!(two > alone);
}

/// The widths the project's screens are drawn at: a small phone, the
/// boards' phone, a narrow window, the boards' desktop, a wide one.
const WIDTHS: [f32; 5] = [320., 390., 720., 1000., 1440.];

fn small_button(label: &str) -> Node {
    Node::Button {
        label: label.to_owned(),
        action: label.to_lowercase(),
        args: json!({}),
        kind: Kind::Ghost,
        icon: None,
        size: ButtonSize::Small,
        wide: false,
    }
}

/// Pinned: the constitution's page as its board has it (a header with
/// totals, tabs with counts, rules that are clear and that hold calls,
/// settings), at a phone's and a desktop's widths.
#[test]
fn the_rules_page_keeps_the_layout_laws_on_a_phone_and_a_desktop() {
    let total = |state, count: u32, label: &str| Node::Status {
        state,
        count: Some(count),
        label: Some(label.to_owned()),
    };
    let rule =
        |name: &str, text: &str, state, count: Option<u32>| Node::RuleRow {
            name: name.to_owned(),
            text: text.to_owned(),
            checks: "checks edit.newText, write.content".to_owned(),
            example: count.is_some().then(|| {
                "let secs: u64 = header.to_str().unwrap();".to_owned()
            }),
            total: 20,
            marks: vec![5, 15],
            labels: vec![
                BarLabel {
                    at: 3,
                    text: "0.30".to_owned(),
                },
                BarLabel {
                    at: 14,
                    text: "0.80".to_owned(),
                },
            ],
            state,
            count,
            actions: vec![small_button("Edit"), small_button("Remove")],
        };
    let segments = |labels: &[&str], picked: usize| Node::Segments {
        choices: labels
            .iter()
            .enumerate()
            .map(|(n, label)| Segment {
                label: (*label).to_owned(),
                value: json!(n),
            })
            .collect(),
        picked: json!(picked),
        action: "set".to_owned(),
        args: json!({}),
    };
    let page = Node::stack([
        Node::Header {
            title: "Constitution".to_owned(),
            meta: vec![
                Node::Num {
                    text: "5 checked".to_owned(),
                },
                total(State::Stopped, 1, "1 blocked"),
                total(State::Flagged, 1, "1 flagged"),
                total(State::Held, 1, "1 held"),
            ],
            actions: vec![Node::Button {
                label: "Add a rule".to_owned(),
                action: "add".to_owned(),
                args: json!({}),
                kind: Kind::Plain,
                icon: Some("plus".to_owned()),
                size: ButtonSize::Medium,
                wide: false,
            }],
        },
        Node::Tabs {
            id: "views".to_owned(),
            tabs: vec![
                Tab {
                    label: "Rules".to_owned(),
                    badge: Some("6".to_owned()),
                    hot: false,
                    children: vec![
                        rule(
                            "R1",
                            "Never delete outside target/.",
                            State::Flagged,
                            Some(1),
                        ),
                        rule("R2", ENDLESS, State::Stopped, Some(120)),
                        rule(
                            "R3",
                            "Every sqlx query uses the checked macros.",
                            State::Met,
                            None,
                        ),
                    ],
                },
                Tab {
                    label: "Review".to_owned(),
                    badge: Some("1".to_owned()),
                    hot: true,
                    children: Vec::new(),
                },
            ],
            // The search of what the tabs filter shares their row.
            before: vec![Node::Search {
                id: "q".to_owned(),
                placeholder: Some("Search rules".to_owned()),
                submit: None,
                focus: None,
            }],
        },
        Node::Header {
            title: "Settings".to_owned(),
            meta: Vec::new(),
            actions: Vec::new(),
        },
        Node::Setting {
            label: "When the decider can't answer".to_owned(),
            children: vec![segments(&["Let through", "Refuse"], 0)],
        },
        Node::Setting {
            label: "Answers sent back per run".to_owned(),
            children: vec![segments(&["1", "2", "3"], 2)],
        },
    ]);
    let mut harness = Harness::new(800.);
    for width in WIDTHS {
        harness.show(page.clone(), width);
        harness.assert_layout_clean(width);
        let rules = harness
            .probed()
            .into_iter()
            .filter(|el| el.kind == "rule")
            .count();
        assert_eq!(rules, 3, "at {width}");
    }
}

/// Pinned: memory's and the servers' pages as their boards have them
/// (a search field beside tabs with counts, notes; servers with their
/// tools, an entry and an error), at a phone's and a desktop's widths.
#[test]
fn notes_and_servers_keep_the_layout_laws_on_a_phone_and_a_desktop() {
    let note =
        |title: &str, pill: Option<&str>, links: Option<&str>| Node::Note {
            title: title.to_owned(),
            pill: pill.map(str::to_owned),
            links: links.map(str::to_owned),
            age: Some("2 days ago".to_owned()),
            text: "429 means we sent too much; 503 means they are overloaded."
                .to_owned(),
            to: Some(link()),
            action: None,
            args: serde_json::Value::Null,
        };
    let tools = |names: &[&str]| -> Vec<Node> {
        names
            .iter()
            .map(|name| Node::Tool {
                name: (*name).to_owned(),
            })
            .collect()
    };
    let page = Node::stack([
        Node::Row {
            children: vec![
                Node::Search {
                    id: "q".to_owned(),
                    placeholder: Some("Search notes".to_owned()),
                    submit: None,
                    focus: None,
                },
                Node::Spacer,
                Node::Badge {
                    text: "8".to_owned(),
                    hot: false,
                },
            ],
        },
        note(
            "429 vs 503 in the Responses API",
            Some("fact"),
            Some("1 link"),
        ),
        note(ENDLESS, Some("convention"), None),
        note("Tests use the fake OpenAI server", None, None),
        Node::Num {
            text:
                "~/.config/heiko/mcp.json, ~/Code/heiko-agent/.heiko/mcp.json"
                    .to_owned(),
        },
        Node::Server {
            state: State::Ask,
            name: "db".to_owned(),
            command: "./scripts/db-mcp --readonly".to_owned(),
            actions: Vec::new(),
            children: vec![
                Node::Code {
                    lang: Some("json".to_owned()),
                    text: "{\n  \"command\": \"./scripts/db-mcp\"\n}"
                        .to_owned(),
                    first_line: None,
                },
                Node::Row {
                    children: vec![
                        Node::text(
                            "The project's .heiko/mcp.json starts it. It \
                             asks again if the entry changes.",
                        ),
                        Node::Spacer,
                        Node::Button {
                            label: "Approve".to_owned(),
                            action: "approve".to_owned(),
                            args: json!({}),
                            kind: Kind::Primary,
                            icon: None,
                            size: ButtonSize::Large,
                            wide: false,
                        },
                    ],
                },
            ],
        },
        Node::Server {
            state: State::Met,
            name: "git".to_owned(),
            command: "uvx mcp-server-git".to_owned(),
            actions: ["Details", "Reconnect", "Edit", "Remove"]
                .into_iter()
                .map(small_button)
                .collect(),
            children: vec![Node::Row {
                children: tools(&["git_status", "git_push", ENDLESS])
                    .into_iter()
                    .chain([
                        Node::Spacer,
                        Node::text("This project only"),
                        Node::Segments {
                            choices: vec![
                                Segment {
                                    label: "Off".to_owned(),
                                    value: json!(false),
                                },
                                Segment {
                                    label: "On".to_owned(),
                                    value: json!(true),
                                },
                            ],
                            picked: json!(true),
                            action: "enable".to_owned(),
                            args: json!({}),
                        },
                    ])
                    .collect(),
            }],
        },
        Node::Server {
            state: State::Stopped,
            name: "browser".to_owned(),
            command: "npx @playwright/mcp".to_owned(),
            actions: vec![small_button("Reconnect")],
            children: vec![Node::Toned {
                text:
                    "the environment variable 'PLAYWRIGHT_BROWSERS' is not set"
                        .to_owned(),
                tone: Tone::Bad,
                mono: true,
            }],
        },
    ]);
    let mut harness = Harness::new(800.);
    for width in WIDTHS {
        harness.show(page.clone(), width);
        harness.assert_layout_clean(width);
        let notes = harness
            .probed()
            .into_iter()
            .filter(|el| el.kind == "note")
            .count();
        assert_eq!(notes, 3, "at {width}");
    }
}

/// Pinned: an inbox item's detail as its boards have it (a card of one
/// change, what was said, an entry in its well), at a phone's and a
/// desktop's widths; and a click on a change carries out its action.
#[test]
fn a_detail_of_changes_and_prose_keeps_the_laws_and_takes_a_click() {
    let detail = Node::stack([
        Node::Card {
            children: vec![
                Node::Change {
                    id: Some("R6".to_owned()),
                    title: "The final answer names the tests that ran."
                        .to_owned(),
                    mono: false,
                    named: false,
                    trailing: Vec::new(),
                    to: None,
                    action: Some("open-rule".to_owned()),
                    args: json!({ "rule": "R6" }),
                },
                Node::Change {
                    id: None,
                    title: "./scripts/db-mcp --readonly".to_owned(),
                    mono: true,
                    named: false,
                    trailing: vec![Node::Status {
                        state: State::Ask,
                        count: None,
                        label: None,
                    }],
                    to: Some(link()),
                    action: None,
                    args: serde_json::Value::Null,
                },
            ],
        },
        Node::Say {
            text: "Make the HTTP client honor `retry-after` on 429s".to_owned(),
        },
        Node::Code {
            lang: Some("json".to_owned()),
            text: "{\n  \"args\": [\"--readonly\"]\n}".to_owned(),
            first_line: None,
        },
    ]);
    let mut harness = Harness::new(800.);
    for width in WIDTHS {
        harness.show(detail.clone(), width);
        harness.assert_layout_clean(width);
    }
    let row = harness
        .probed()
        .into_iter()
        .find(|el| el.kind == "change" && el.text.starts_with("The final"))
        .expect("the change is drawn");
    harness
        .cx
        .simulate_click(row.bounds.center(), Modifiers::none());
    harness.cx.run_until_parked();
    assert_eq!(
        *harness.acted.borrow(),
        [Act::Plugin {
            action: "open-rule".to_owned(),
            args: json!({ "rule": "R6" }),
        }]
    );
}

/// Pinned, found by `total_renderer_never_panics_and_never_overflows`: a
/// change whose trailing pieces are wider than a phone gives them the
/// row and no more, and a server's actions wrap inside its head.
#[test]
fn trailing_pieces_wider_than_a_phone_stay_in_the_row() {
    let wide = || -> Vec<Node> {
        ["Send it back", "Let it through", "Open the run", "Remove"]
            .into_iter()
            .map(small_button)
            .chain([Node::Bars {
                lit: 3,
                total: 20,
                look: BarsLook::Hot,
                marks: vec![6],
                labels: Vec::new(),
            }])
            .collect()
    };
    let mut harness = Harness::new(320.);
    for node in [
        Node::Change {
            id: Some("P2".to_owned()),
            title: "ok".to_owned(),
            mono: false,
            named: false,
            trailing: wide(),
            to: None,
            action: None,
            args: serde_json::Value::Null,
        },
        Node::Server {
            state: State::Met,
            name: "git".to_owned(),
            command: "uvx mcp-server-git".to_owned(),
            actions: wide(),
            children: Vec::new(),
        },
        Node::Setting {
            label: "ok".to_owned(),
            children: wide(),
        },
        Node::Header {
            title: "ok".to_owned(),
            meta: wide(),
            actions: wide(),
        },
    ] {
        for width in [320., 390.] {
            harness.show(node.clone(), width);
            harness.assert_layout_clean(width);
        }
    }
}

/// Pinned, found by `total_renderer_never_panics_and_never_overflows`:
/// tabs that share their row with pieces before them, a tab or a piece
/// wider than a phone, stay inside the row.
#[test]
fn tabs_beside_a_search_stay_in_the_row() {
    let long = "a moderately long label with spaces";
    let tabs = |before: Node| Node::Tabs {
        id: "kinds".to_owned(),
        tabs: vec![Tab {
            label: long.to_owned(),
            badge: Some("8".to_owned()),
            hot: false,
            children: Vec::new(),
        }],
        before: vec![before],
    };
    let search = Node::Search {
        id: "q".to_owned(),
        placeholder: Some("Search notes".to_owned()),
        submit: None,
        focus: None,
    };
    let change = Node::Change {
        id: None,
        title: long.to_owned(),
        mono: false,
        named: false,
        trailing: Vec::new(),
        to: None,
        action: None,
        args: serde_json::Value::Null,
    };
    let mut harness = Harness::new(320.);
    for node in [tabs(search), tabs(change)] {
        for width in [320., 390.] {
            harness.show(node.clone(), width);
            harness.assert_layout_clean(width);
        }
    }
}

/// Pinned, found by `total_renderer_never_panics_and_never_overflows`:
/// a note whose title and line are one endless word stays inside a
/// phone, cut at its edge.
#[test]
fn a_note_of_one_endless_word_stays_inside() {
    let endless = "verylongunbrokentokenwithoutanyspacesatall1234567890";
    let note = Node::Note {
        title: endless.to_owned(),
        pill: Some("fact".to_owned()),
        links: Some("2 links".to_owned()),
        age: Some("2 days ago".to_owned()),
        text: endless.to_owned(),
        to: None,
        action: None,
        args: serde_json::Value::Null,
    };
    let mut harness = Harness::new(320.);
    for node in [note.clone(), Node::stack([note.clone(), note])] {
        for width in [320., 390.] {
            harness.show(node.clone(), width);
            harness.assert_layout_clean(width);
        }
    }
}

/// Pinned, found by `total_renderer_never_panics_and_never_overflows`:
/// a rule whose action is one endless word stays inside a phone.
#[test]
fn a_rule_with_an_endless_action_stays_inside() {
    let rule = Node::RuleRow {
        name: "R1".to_owned(),
        text: "ok".to_owned(),
        checks: String::new(),
        example: None,
        total: 0,
        marks: Vec::new(),
        labels: Vec::new(),
        state: State::Working,
        count: None,
        actions: vec![Node::Text {
            text: "verylongunbrokentokenwithoutanyspacesatall1234567890"
                .to_owned(),
        }],
    };
    let mut harness = Harness::new(320.);
    for width in [320., 390.] {
        harness.show(rule.clone(), width);
        harness.assert_layout_clean(width);
    }
}

/// A button is as tall as its size says: 24 px in a row, 28 px in a bar
/// or on a page (the primary one 30 px), 30 px on a card. No kind is
/// smaller than its size: a plain one in a header is not a row's.
#[test]
fn a_button_is_as_tall_as_its_size_says() {
    let button = |label: &str, kind, size| Node::Button {
        label: label.to_owned(),
        action: "go".to_owned(),
        args: json!({}),
        kind,
        icon: None,
        size,
        wide: false,
    };
    let mut cases = Vec::new();
    for (kind, name) in [
        (Kind::Primary, "primary"),
        (Kind::Plain, "plain"),
        (Kind::Ghost, "ghost"),
    ] {
        for (size, tall) in [
            (ButtonSize::Small, 24.),
            (
                ButtonSize::Medium,
                if kind == Kind::Primary { 30. } else { 28. },
            ),
            (ButtonSize::Large, 30.),
        ] {
            cases.push((format!("{name}-{tall}"), kind, size, tall));
        }
    }
    let mut harness = Harness::new(900.);
    // On a page, and as a header's action.
    for in_header in [false, true] {
        let buttons: Vec<Node> = cases
            .iter()
            .map(|(label, kind, size, _)| button(label, *kind, *size))
            .collect();
        let node = if in_header {
            Node::Header {
                title: "Constitution".to_owned(),
                meta: Vec::new(),
                actions: buttons,
            }
        } else {
            Node::Row { children: buttons }
        };
        harness.show(node, 900.);
        harness.assert_layout_clean(900.);
        for (label, _, _, tall) in &cases {
            let drawn = harness
                .cx
                .debug_bounds(Box::leak(
                    format!("button:{label}").into_boxed_str(),
                ))
                .unwrap_or_else(|| panic!("no button {label}"));
            let height: f32 = drawn.size.height.into();
            assert!(
                (height - tall).abs() < 0.01,
                "{label} (header: {in_header}) is {height} px tall"
            );
        }
    }
    // A large one on a phone is a finger tall.
    harness.show(button("answer", Kind::Plain, ButtonSize::Large), 390.);
    let drawn = harness
        .cx
        .debug_bounds("button:answer")
        .expect("the button");
    assert_eq!(f32::from(drawn.size.height), 44.);
}

/// A section's heading is its control (ADR 0075): no word says "open"
/// or "fold" on it, small or not, closed or open.
#[test]
fn a_section_says_neither_open_nor_fold() {
    let mut harness = Harness::new(720.);
    for (open, small) in
        [(false, true), (true, true), (false, false), (true, false)]
    {
        harness.show(
            Node::Section {
                id: "s".to_owned(),
                title: "Recalled 3 notes".to_owned(),
                open,
                small,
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
        assert!(words.is_empty(), "open={open} small={small}: {words:?}");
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
                    mono: false,
                },
            ],
            children: Vec::new(),
        },
        360.,
    );
    harness.assert_layout_clean(360.);
}

/// Pinned: `Node::Line` with a wide leading child, `Node::Input` and
/// `Node::Bars` inside narrow containers, `Node::Change` with
/// `named = true`, and a `Node::Table` with >MAX_CHILDREN headers and
/// ragged rows all stay inside their width without overflowing.
#[test]
fn narrow_line_input_bars_named_change_and_ragged_table_hold_layout_laws() {
    let mut harness = Harness::new(320.);
    let line = Node::Line {
        children: vec![
            Node::Text {
                text: ENDLESS.to_owned(),
            },
            Node::Mono {
                text: "tail".to_owned(),
            },
        ],
    };
    let named_change = Node::Change {
        id: Some("R6".to_owned()),
        title: "The final answer is held".to_owned(),
        mono: false,
        named: true,
        trailing: vec![Node::Status {
            state: State::Held,
            count: Some(2),
            label: None,
        }],
        to: None,
        action: None,
        args: serde_json::Value::Null,
    };
    let narrow_table = Node::Table {
        head: (0..200).map(|i| format!("col-{i}")).collect(),
        rows: vec![
            vec![
                Node::Input {
                    id: "f".to_owned(),
                    placeholder: Some("placeholder".to_owned()),
                    submit: None,
                    keep: false,
                    multiline: false,
                    secret: false,
                    focus: None,
                },
                Node::Bars {
                    lit: 5,
                    total: 20,
                    look: BarsLook::Calm,
                    marks: vec![6, 12],
                    labels: Vec::new(),
                },
            ],
            vec![Node::Text {
                text: "short ragged row".to_owned(),
            }],
        ],
        widths: Vec::new(),
    };
    for node in [line, named_change, narrow_table] {
        for width in [320., 640.] {
            harness.show(node.clone(), width);
            harness.assert_layout_clean(width);
        }
    }
}

/// Pinned: on a phone, tabs stay on one line that scrolls sideways
/// (`.ptabs`): a long label runs on in the row, not past the phone, and
/// tabs with none to show draw no empty row (the law found both).
#[test]
fn a_phones_tabs_scroll_and_none_draw_nothing() {
    let mut harness = Harness::new(320.);
    let tab = |label: &str| Tab {
        label: label.to_owned(),
        badge: Some("2".to_owned()),
        hot: false,
        children: vec![Node::text("held")],
    };
    for tabs in [
        vec![
            tab("a moderately long label with spaces"),
            tab("verylongunbrokentokenwithoutanyspacesatall1234567890"),
            tab("Done"),
        ],
        Vec::new(),
    ] {
        harness.show(
            Node::Tabs {
                id: "views".to_owned(),
                tabs,
                before: vec![Node::text("before the tabs")],
            },
            320.,
        );
        harness.assert_layout_clean(320.);
    }
}

/// The segments of one choice, at `width`: their tops, from left to right.
fn segment_tops(
    harness: &mut Harness,
    choices: &[&str],
    width: f32,
) -> Vec<f32> {
    harness.show(
        Node::Segments {
            choices: choices
                .iter()
                .map(|label| Segment {
                    label: (*label).to_owned(),
                    value: json!(label),
                })
                .collect(),
            picked: json!(choices[0]),
            action: "pick".to_owned(),
            args: json!({}),
        },
        width,
    );
    harness.assert_layout_clean(width);
    harness
        .probed()
        .into_iter()
        .filter(|el| el.kind == "segment")
        .map(|el| f32::from(el.bounds.origin.y))
        .collect()
}

/// On a phone a choice's segments are one line, which scrolls sideways
/// as a phone's tabs do; they never wrap into a second row.
#[test]
fn a_phones_segments_stay_on_one_line() {
    let mut harness = Harness::new(320.);
    hegel::hegel(|tc| {
        let width =
            tc.draw(gs::integers::<u16>().min_value(320).max_value(767)) as f32;
        let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(8));
        let labels: Vec<String> = (0..count).map(|_| draw_word(&tc)).collect();
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        let tops = segment_tops(&mut harness, &labels, width);
        assert_eq!(tops.len(), count);
        assert!(tops.iter().all(|top| *top == tops[0]), "{tops:?}");
    });
}

/// Pinned: the New agent form's four models on a phone wrapped onto
/// two lines.
#[test]
fn the_new_agents_models_are_one_line_on_a_phone() {
    let mut harness = Harness::new(358.);
    let models = [
        "gpt-6.2-sol",
        "gpt-6-luna",
        "gpt-6.2-astra",
        "gpt-6.1-terra",
    ];
    let tops = segment_tops(&mut harness, &models, 358.);
    assert_eq!(tops.len(), 4);
    assert!(tops.iter().all(|top| *top == tops[0]), "{tops:?}");
}

/// Where the words of a row led by a mark start, at `width`.
fn words_left(harness: &mut Harness, words: &str, width: f32) -> f32 {
    harness.show(
        Node::row([
            Node::Status {
                state: State::Met,
                count: None,
                label: None,
            },
            Node::stack([Node::Mono {
                text: words.to_owned(),
            }]),
        ]),
        width,
    );
    harness.assert_layout_clean(width);
    let mono = harness
        .probed()
        .into_iter()
        .find(|el| el.kind == "mono")
        .expect("the words are drawn");
    f32::from(mono.bounds.origin.x)
}

/// A row that leads with a mark keeps its words on the mark's line at
/// any width: they start where they start for a short word, and wrap
/// beside the mark.
#[test]
fn words_after_a_mark_stay_beside_it() {
    let mut harness = Harness::new(320.);
    let short = words_left(&mut harness, "ok", 1440.);
    assert!(short > 0., "the words start after the mark");
    hegel::hegel(|tc| {
        let width = tc
            .draw(gs::integers::<u16>().min_value(320).max_value(1440))
            as f32;
        let words = draw_label(&tc);
        let left = words_left(&mut harness, &words, width);
        assert_eq!(left, short, "{words:?}");
    });
}

/// Pinned: on a phone, the longest of a plugin's tests dropped under
/// its mark.
#[test]
fn a_long_test_name_stays_beside_its_mark_on_a_phone() {
    let mut harness = Harness::new(358.);
    let short = words_left(&mut harness, "push · says why it refused", 358.);
    let long = words_left(
        &mut harness,
        "push · lets a run force-push its own bookmark",
        358.,
    );
    assert_eq!(long, short);
}

/// The buttons of a modal drawn on a screen `width` wide whose corner
/// is at `origin`: their left and right edges.
fn modal_buttons(
    harness: &mut Harness,
    width: f32,
    origin: (f32, f32),
    window: f32,
) -> Vec<(f32, f32)> {
    harness.show_at(
        Node::Modal {
            title: "Add server".to_owned(),
            children: vec![Node::row([
                small_button("Cancel"),
                small_button("Save"),
            ])],
            dismiss: None,
        },
        width,
        origin,
        window,
    );
    harness
        .probed()
        .into_iter()
        .filter(|el| el.kind == "button")
        .map(|el| {
            let left = f32::from(el.bounds.origin.x);
            (left, left + f32::from(el.bounds.size.width))
        })
        .collect()
}

/// A modal lies over the screen it is drawn for, wherever that screen
/// is in its window: the phone preview's phone, below a phone's bar.
#[test]
fn a_modal_lies_over_its_own_screen() {
    let mut harness = Harness::new(1440.);
    hegel::hegel(|tc| {
        let width = tc
            .draw(gs::integers::<u16>().min_value(320).max_value(1440))
            as f32;
        let room = 1440 - width as u16;
        let left = tc.draw(gs::integers::<u16>().max_value(room)) as f32;
        let top = tc.draw(gs::integers::<u16>().max_value(60)) as f32;
        let buttons = modal_buttons(&mut harness, width, (left, top), 1440.);
        assert_eq!(buttons.len(), 2);
        for (from, to) in buttons {
            assert!(from >= left && to <= left + width + 1., "{from}..{to}");
        }
    });
}

/// Pinned: the phone preview drew MCP's Add server modal at the
/// window's corner, off the phone in its middle.
#[test]
fn a_modal_is_on_the_phone_in_the_preview() {
    let mut harness = Harness::new(1440.);
    let left = (1440. - 390.) / 2.;
    for (from, to) in modal_buttons(&mut harness, 390., (left, 28.), 1440.) {
        assert!(from >= left && to <= left + 390., "{from}..{to}");
    }
}
