//! Integration and property tests for `heiko-ui-tree-rune`.

mod live_rune_prose;
mod shared_rune_tokens;

use std::{collections::BTreeMap, rc::Rc};

use hegel::{Generator as _, TestCase, generators as gs};
use heiko_ui_data::{
    probe::{ProbeRect, SCROLLER, runs_out_rect},
    theme::{Palette, ToolKind},
};
use heiko_ui_plugin::{Link, tree::FOLDED_ROWS};
use heiko_ui_tree_rune::{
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
    MAX_CHILDREN,
    MAX_DEPTH,
    Node,
    Segment,
    State,
    StepState,
    Tab,
    Tone,
    open_key,
    tab_key,
};
use rune::{Cx, El, Env, Runtime, col};
use serde_json::{Map, Value, json};

#[derive(Default)]
struct Harness {
    tree: Option<Node>,
    ui: BTreeMap<String, Value>,
    acts: Vec<Act>,
    width: f32,
    height: f32,
    owner: Option<String>,
}

impl Harness {
    fn new(tree: Node, width: f32, height: f32) -> Self {
        Self {
            tree: Some(tree),
            ui: BTreeMap::new(),
            acts: Vec::new(),
            width,
            height,
            owner: None,
        }
    }
}

fn render_harness(state: &Harness, _cx: &mut Cx<Harness>) -> El {
    let on_act = Rc::new(|s: &mut Harness, act: Act| {
        if let Act::Ui { ref key, ref value } = act {
            match value {
                Some(v) => {
                    s.ui.insert(key.clone(), v.clone());
                }
                None => {
                    s.ui.remove(key);
                }
            }
        }
        s.acts.push(act);
    });

    let draw = Draw::<Harness>::new(&Palette::HEIKO, "root")
        .ui(&state.ui)
        .on_act(on_act)
        .width(state.width)
        .window((state.width, state.height));
    let draw = match &state.owner {
        Some(owner) => draw.prefix(owner.clone()),
        None => draw,
    };

    let child = state.tree.as_ref().map_or_else(col, |node| draw.draw(node));

    col()
        .w(state.width)
        .min_w(0.0)
        .max_w(state.width)
        .child(child)
}

fn assert_layout_within_bounds(rt: &Runtime<Harness>, width: f32) {
    let elements = rt.elements();
    let boxes: Vec<(&str, ProbeRect)> = elements
        .iter()
        .map(|el| {
            let kind = if el.scroll_axes[0] { SCROLLER } else { el.role };
            let rect = ProbeRect {
                x: el.rect[0],
                y: el.rect[1],
                width: el.rect[2],
                height: el.rect[3],
            };
            (kind, rect)
        })
        .collect();

    for (info, &(kind, rect)) in elements.iter().zip(&boxes) {
        if rect.width <= 0.0 || rect.height <= 0.0 {
            continue;
        }
        assert!(
            !runs_out_rect(kind, rect, boxes.iter().copied(), width),
            "element {:?} (role={}, key={:?}, text={:?}) ran out of width {width}: rect={rect:?}",
            info.path,
            info.role,
            info.key,
            info.text,
        );
    }
}

fn sample_link() -> Link {
    Link {
        plugin: None,
        page: "details".to_owned(),
        params: BTreeMap::new(),
    }
}

fn all_node_variants() -> Vec<Node> {
    let mut setting_map = Map::new();
    setting_map.insert("key".to_owned(), json!("flag"));

    vec![
        Node::Text {
            text: "Plain body text".into(),
        },
        Node::Rich {
            text: "Text with `inline_code` and **bold** words".into(),
        },
        Node::Mono {
            text: "crates/heiko-ui-tree-rune/src/lib.rs".into(),
        },
        Node::Num {
            text: "42 files".into(),
        },
        Node::Say {
            text: "Assistant prose with `cargo nextest` and **emphasis**.".into(),
        },
        Node::Heading {
            text: "SECTION LABEL".into(),
        },
        Node::Header {
            title: "Page Header".into(),
            meta: vec![Node::Num { text: "3 open".into() }],
            actions: vec![Node::primary_button(
                "Create",
                ButtonSize::Medium,
                "create",
                json!({}),
            )],
        },
        Node::Markdown {
            text: "# Heading\n\nParagraph with **bold**, *italic*, `code`, and [link](https://example.com).\n\n- item one\n- item two\n\n> quoted line\n\n```rust\nfn main() {}\n```\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n---".into(),
        },
        Node::Icon {
            name: "memory".into(),
            tone: Tone::Info,
        },
        Node::Icon {
            name: "nonexistent-icon".into(),
            tone: Tone::Neutral,
        },
        Node::Badge {
            text: "7".into(),
            hot: true,
        },
        Node::Pill {
            text: "P1".into(),
            mono: true,
        },
        Node::Pill {
            text: "fact".into(),
            mono: false,
        },
        Node::Status {
            state: State::Working,
            count: Some(3),
            label: Some("3 working".into()),
        },
        Node::Rows {
            rows: vec![
                KeyValue {
                    key: "Branch".into(),
                    value: "main".into(),
                },
                KeyValue {
                    key: "Status".into(),
                    value: "clean".into(),
                },
            ],
        },
        Node::Table {
            head: vec!["Name".into(), "State".into()],
            rows: vec![vec![
                Node::text("heiko-ui-tree-rune"),
                Node::Status {
                    state: State::Met,
                    count: None,
                    label: None,
                },
            ]],
            widths: vec![2.0, 1.0],
        },
        Node::Title {
            text: "Ledger".into(),
            subtitle: Some("What changed recently".into()),
        },
        Node::List {
            items: vec![Node::text("First"), Node::text("Second")],
        },
        Node::Code {
            lang: Some("rust".into()),
            text: "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}".into(),
            first_line: Some(10),
        },
        Node::Toned {
            text: "All tests passed".into(),
            tone: Tone::Good,
            mono: false,
        },
        Node::Toned {
            text: "error[E0425]: cannot find value".into(),
            tone: Tone::Bad,
            mono: true,
        },
        Node::Stack {
            children: vec![Node::text("Top"), Node::text("Bottom")],
        },
        Node::Row {
            children: vec![
                Node::status(State::Done, "Done"),
                Node::text("Completed step"),
            ],
        },
        Node::Line {
            children: vec![Node::mono("src/lib.rs"), Node::text("updated")],
        },
        Node::Scroll {
            height: Some(8.0),
            children: vec![Node::text("Line 1"), Node::text("Line 2")],
        },
        Node::Rule,
        Node::Gap {
            size: GapSize::Medium,
        },
        Node::Card {
            children: vec![Node::text("Inside card")],
        },
        Node::Ask {
            text: "Proceed with landing?".into(),
            answers: vec![
                Node::primary_button("Yes", ButtonSize::Large, "yes", json!({})),
                Node::ghost_button("No", ButtonSize::Large, "no", json!({})),
            ],
            children: vec![Node::quiet("Changes are verified.")],
        },
        Node::Change {
            id: Some("kzv123".into()),
            title: "Implement Rune tree renderer".into(),
            mono: false,
            named: true,
            trailing: vec![Node::Badge {
                text: "2".into(),
                hot: false,
            }],
            to: Some(sample_link()),
            action: None,
            args: Value::Null,
        },
        Node::RuleRow {
            name: "R1".into(),
            text: "Never commit broken builds".into(),
            checks: "cargo nextest run --release".into(),
            example: Some("all green".into()),
            total: 10,
            marks: vec![3, 7],
            labels: vec![
                BarLabel {
                    at: 0,
                    text: "0%".into(),
                },
                BarLabel {
                    at: 9,
                    text: "100%".into(),
                },
            ],
            state: State::Met,
            count: Some(2),
            actions: vec![Node::ghost_button("Run", ButtonSize::Small, "run", json!({}))],
        },
        Node::Server {
            state: State::Met,
            name: "sqlite-mcp".into(),
            command: "npx sqlite-mcp".into(),
            actions: vec![Node::ghost_button(
                "Restart",
                ButtonSize::Small,
                "restart",
                json!({}),
            )],
            children: vec![Node::Tool {
                name: "query".into(),
            }],
        },
        Node::Tool {
            name: "exec_command".into(),
        },
        Node::Note {
            title: "Architecture note".into(),
            pill: Some("ADR".into()),
            links: Some("4 links".into()),
            age: Some("2d".into()),
            text: "Rune replaces GPUI for headless and native UI.".into(),
            to: None,
            action: Some("open_note".into()),
            args: json!({"id": "n1"}),
        },
        Node::Setting {
            label: "Theme mode".into(),
            children: vec![Node::Segments {
                choices: vec![
                    Segment {
                        label: "Dark".into(),
                        value: json!("dark"),
                    },
                    Segment {
                        label: "Light".into(),
                        value: json!("light"),
                    },
                ],
                picked: json!("dark"),
                action: "set_theme".into(),
                args: json!({}),
            }],
        },
        Node::Switch {
            label: "Compact idle chats".into(),
            detail: Some("Saves memory when idle".into()),
            on: true,
            action: "toggle_compact".into(),
            args: json!({"enabled": false}),
        },
        Node::Section {
            id: "details".into(),
            title: "Details".into(),
            open: true,
            small: false,
            lead: vec![],
            children: vec![Node::text("Section content")],
        },
        Node::Input {
            id: "prompt".into(),
            placeholder: Some("Type here...".into()),
            multiline: false,
            submit: Some("send".into()),
            keep: false,
            secret: false,
            local: false,
            focus: None,
        },
        Node::Search {
            id: "filter".into(),
            placeholder: Some("Filter items...".into()),
            submit: Some("filter".into()),
            focus: None,
        },
        Node::Keys {
            id: "nav".into(),
            keys: vec!["j".into(), "k".into()],
            through: vec![],
            action: "nav_key".into(),
            focus: None,
            children: vec![Node::text("Key-driven region")],
        },
        Node::Image {
            key: "img-1".into(),
            mime: "image/png".into(),
            fetch: json!({}),
            height: Some(6.0),
        },
        Node::Qr {
            text: "https://heiko.local/pair?code=123456".into(),
            size: 120.0,
        },
        Node::Fetched {
            key: "sub-1".into(),
            fetch: json!({}),
        },
        Node::Diff {
            text: "@@ -1,2 +1,2 @@\n-let old = 1;\n+let new = 2;\n let keep = 3;\n".into(),
            path: Some("src/lib.rs".into()),
        },
        Node::Marked {
            text: "fn find_match(haystack: &str) -> bool".into(),
            spans: vec![(4, 13)],
        },
        Node::Terminal {
            id: "term-1".into(),
            text: "\x1b[32mok\x1b[0m build finished\r\n".into(),
            cols: 60,
            rows: 6,
            live: false,
            fold: true,
        },
        Node::Ticker {
            id: "tick-1".into(),
            since: 1_000,
            until: Some(85_000),
        },
        Node::Due {
            id: "due-1".into(),
            at: 2_000_000_000_000,
        },
        Node::Ago {
            id: "ago-1".into(),
            at: 1_700_000_000_000,
        },
        Node::Spacer,
        Node::Graph {
            height: 10.0,
            nodes: vec![
                GraphNode {
                    id: "a".into(),
                    label: Some("Root".into()),
                    x: 0.25,
                    y: 0.5,
                    tone: Tone::Info,
                    focus: true,
                    to: None,
                },
                GraphNode {
                    id: "b".into(),
                    label: Some("Leaf".into()),
                    x: 0.75,
                    y: 0.5,
                    tone: Tone::Good,
                    focus: false,
                    to: Some(sample_link()),
                },
            ],
            edges: vec![("a".into(), "b".into())],
        },
        Node::Board {
            action: "move_card".into(),
            columns: vec![
                BoardColumn {
                    id: "todo".into(),
                    title: "Todo".into(),
                    cards: vec![BoardCard {
                        id: "c1".into(),
                        children: vec![Node::text("Write tests")],
                    }],
                },
                BoardColumn {
                    id: "done".into(),
                    title: "Done".into(),
                    cards: vec![],
                },
            ],
        },
        Node::Tabs {
            id: "main-tabs".into(),
            before: vec![Node::Num { text: "2".into() }],
            tabs: vec![
                Tab {
                    label: "Overview".into(),
                    badge: Some("1".into()),
                    hot: false,
                    children: vec![Node::text("Overview body")],
                },
                Tab {
                    label: "Logs".into(),
                    badge: None,
                    hot: false,
                    children: vec![Node::text("Logs body")],
                },
            ],
        },
        Node::Empty {
            text: "Nothing here yet".into(),
        },
        Node::Button {
            label: "Save".into(),
            action: "save".into(),
            args: json!({"id": 1}),
            kind: Kind::Primary,
            icon: Some("check".into()),
            size: ButtonSize::Medium,
            wide: false,
        },
        Node::Button {
            label: String::new(),
            action: "close".into(),
            args: Value::Null,
            kind: Kind::Ghost,
            icon: Some("close".into()),
            size: ButtonSize::Small,
            wide: false,
        },
        Node::Segments {
            choices: vec![
                Segment {
                    label: "Daily".into(),
                    value: json!("day"),
                },
                Segment {
                    label: "Weekly".into(),
                    value: json!("week"),
                },
            ],
            picked: json!("day"),
            action: "cadence".into(),
            args: json!({"scope": "all"}),
        },
        Node::Link {
            label: "Open details".into(),
            to: sample_link(),
        },
        Node::Toggle {
            rest: setting_map.clone(),
        },
        Node::Choice {
            rest: setting_map.clone(),
        },
        Node::Field { rest: setting_map },
        Node::Bars {
            lit: 6,
            total: 10,
            look: BarsLook::Hot,
            marks: vec![8],
            labels: vec![BarLabel {
                at: 0,
                text: "usage".into(),
            }],
        },
        Node::Step {
            tool: "read".into(),
            kind: Some(ToolKind::Look),
            subject: "src/lib.rs".into(),
            receipt: "24 lines".into(),
            state: StepState::Done,
            icon: None,
        },
        Node::Figure {
            text: "99.4%".into(),
        },
        Node::Invalid {
            why: "bad piece".into(),
        },
    ]
}

#[test]
fn every_node_variant_renders_cleanly_at_desktop_and_phone_sizes() {
    for (width, height) in [(1280.0_f32, 800.0_f32), (390.0_f32, 844.0_f32)] {
        let tree = Node::Stack {
            children: all_node_variants(),
        };
        let mut rt = Runtime::new(
            Harness::new(tree, width, height),
            render_harness,
            (width, height),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        assert!(!rt.elements().is_empty());
        assert_layout_within_bounds(&rt, width);

        // Also render Modal at both sizes.
        let modal_tree = Node::Modal {
            title: "Confirm action".into(),
            children: vec![Node::text("Are you sure?")],
            dismiss: Some("cancel".into()),
        };
        let mut modal_rt = Runtime::new(
            Harness::new(modal_tree, width, height),
            render_harness,
            (width, height),
            Env::new(true, 1.0),
        );
        modal_rt.frame(0.0);
        assert!(modal_rt.find("root:modal").is_some());
        assert_layout_within_bounds(&modal_rt, width);
    }
}

#[test]
fn button_click_dispatches_plugin_act_into_state() {
    let tree = Node::Stack {
        children: vec![
            Node::primary_button(
                "Deploy",
                ButtonSize::Medium,
                "deploy",
                json!({"env": "prod"}),
            ),
            Node::Button {
                label: String::new(),
                action: "dismiss".into(),
                args: json!({"id": 7}),
                kind: Kind::Ghost,
                icon: Some("close".into()),
                size: ButtonSize::Small,
                wide: false,
            },
        ],
    };
    let mut rt = Runtime::new(
        Harness::new(tree, 1280.0, 800.0),
        render_harness,
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let (x, y) = rt.find("root.0:button").expect("primary button found");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);

    let (ix, iy) = rt.find("root.1:button").expect("icon button found");
    rt.pointer_down(ix, iy);
    rt.pointer_up(ix, iy);
    rt.frame(1.0 / 60.0);

    assert_eq!(
        rt.state.acts,
        vec![
            Act::Plugin {
                action: "deploy".into(),
                args: json!({"env": "prod"}),
            },
            Act::Plugin {
                action: "dismiss".into(),
                args: json!({"id": 7}),
            },
        ]
    );
}

#[test]
fn tabs_click_dispatches_ui_act_and_switches_tab() {
    let tree = Node::Tabs {
        id: "views".into(),
        before: vec![],
        tabs: vec![
            Tab {
                label: "First".into(),
                badge: None,
                hot: false,
                children: vec![Node::text("First tab body")],
            },
            Tab {
                label: "Second".into(),
                badge: Some("2".into()),
                hot: true,
                children: vec![Node::text("Second tab body")],
            },
        ],
    };
    let mut rt = Runtime::new(
        Harness::new(tree, 1280.0, 800.0),
        render_harness,
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("First tab body"))
    );

    let (x, y) = rt.find("root:tab1").expect("second tab found");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);

    assert_eq!(
        rt.state.acts,
        vec![Act::Ui {
            key: tab_key("views"),
            value: Some(Value::from(1)),
        }]
    );
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("Second tab body"))
    );
}

#[test]
fn section_fold_and_terminal_fold_dispatch_ui_acts() {
    let tree = Node::Stack {
        children: vec![
            Node::Section {
                id: "advanced".into(),
                title: "Advanced".into(),
                open: false,
                small: false,
                lead: vec![],
                children: vec![Node::text("Secret settings")],
            },
            Node::Terminal {
                id: "build".into(),
                text: "line 1\r\nline 2\r\n".into(),
                cols: 40,
                rows: 4,
                live: false,
                fold: true,
            },
        ],
    };
    let mut rt = Runtime::new(
        Harness::new(tree, 1280.0, 800.0),
        render_harness,
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(
        !rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("Secret settings"))
    );

    let (sx, sy) = rt.find("root.0:section").expect("section header found");
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    rt.frame(1.0 / 60.0);

    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("Secret settings"))
    );

    let (tx, ty) = rt
        .find("root.1:expand")
        .expect("terminal expand link found");
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(1.0 / 60.0);

    assert_eq!(
        rt.state.acts,
        vec![
            Act::Ui {
                key: open_key("advanced"),
                value: Some(Value::Bool(true)),
            },
            Act::Ui {
                key: "build.expanded".into(),
                value: Some(Value::Bool(true)),
            },
        ]
    );
}

fn terminal_snapshot(
    width: f32,
    content: String,
    cols: u16,
    rows: u16,
    fold: bool,
) -> Runtime<Harness> {
    let mut state = Harness::new(
        Node::Terminal {
            id: "build".into(),
            text: content,
            cols,
            rows,
            live: false,
            fold,
        },
        width,
        780.0,
    );
    state.owner = Some("original".into());
    let mut runtime = Runtime::new(
        state,
        render_harness,
        (width, 780.0),
        Env::new(true, 1.0),
    );
    runtime.frame(0.0);
    runtime
}

fn terminal_text(runtime: &Runtime<Harness>) -> Vec<String> {
    runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| element.text)
        .collect()
}

#[test]
fn live_terminal_snapshot_folds_styled_unicode_and_partial_input_for_its_owner()
{
    for width in [320.0, 900.0] {
        let first = "$ cargo test";
        let second = "漢 ok";
        let mut text = format!(
            "\x1b[1;32m{first}\x1b[0m\r\n\x1b[38;2;134;213;230m漢\x1b[0m ok"
        );
        let mut lines = vec![first.to_owned(), second.to_owned()];
        for n in 2..=FOLDED_ROWS + 1 {
            let line = format!("output-{n:02}");
            text.push_str("\r\n");
            text.push_str(&line);
            lines.push(line);
        }
        text.push_str("\x1b[31");
        let mut runtime = terminal_snapshot(width, text, 80, 22, true);
        let mut folded = lines[..usize::from(FOLDED_ROWS)].to_vec();
        folded.push("show all".into());
        assert_eq!(terminal_text(&runtime), folded);
        assert_layout_within_bounds(&runtime, width);
        assert!(runtime.state.acts.is_empty());

        runtime.try_click("root:expand").unwrap();
        lines.push("show less".into());
        assert_eq!(terminal_text(&runtime), lines);
        assert_eq!(
            runtime.state.acts,
            [Act::Ui {
                key: "original/build.expanded".into(),
                value: Some(Value::Bool(true))
            },]
        );
        assert_layout_within_bounds(&runtime, width);
        assert_eq!(
            terminal_text(&terminal_snapshot(
                width,
                String::new(),
                80,
                22,
                false
            )),
            [" "]
        );
    }
}

#[hegel::test(test_cases = 80)]
fn live_terminal_snapshot_generated_rows_match_an_independent_wrap_model(
    tc: TestCase,
) {
    let cols = tc.draw(gs::integers::<u16>().min_value(10).max_value(38));
    let width = f32::from(
        tc.draw(gs::integers::<u16>().min_value(320).max_value(1060)),
    );
    let sizes = tc.draw(
        gs::vecs(gs::integers::<usize>().min_value(1).max_value(66))
            .min_size(1)
            .max_size(4),
    );
    let mut wire = String::new();
    let mut expected = Vec::new();
    for (index, len) in sizes.into_iter().enumerate() {
        if index != 0 {
            wire.push_str("\r\n");
        }
        let row = std::iter::repeat_n(char::from(b'a' + index as u8), len)
            .collect::<String>();
        wire.push_str("\x1b[1m");
        wire.push_str(&row);
        wire.push_str("\x1b[0m");
        expected.extend(
            row.as_bytes()
                .chunks(usize::from(cols))
                .map(|bytes| std::str::from_utf8(bytes).unwrap().to_owned()),
        );
    }
    let mut runtime = terminal_snapshot(width, wire, cols, 36, false);
    assert_eq!(terminal_text(&runtime), expected);
    assert_layout_within_bounds(&runtime, width);
    runtime.state.width = 390.0;
    runtime.set_viewport((390.0, 780.0), 1.0);
    runtime.frame(1.0 / 60.0);
    assert_eq!(terminal_text(&runtime), expected);
    assert_layout_within_bounds(&runtime, 390.0);
    assert!(runtime.state.acts.is_empty());
}

#[test]
fn board_compact_tabs_and_desktop_drag_drop_dispatch_acts() {
    let board = Node::Board {
        action: "move_issue".into(),
        columns: vec![
            BoardColumn {
                id: "todo".into(),
                title: "Todo".into(),
                cards: vec![BoardCard {
                    id: "issue-1".into(),
                    children: vec![Node::text("Fix parser")],
                }],
            },
            BoardColumn {
                id: "doing".into(),
                title: "Doing".into(),
                cards: vec![],
            },
        ],
    };

    // Phone width: board collapses to tabs and clicking tab 1 dispatches Act::Ui.
    let mut phone_rt = Runtime::new(
        Harness::new(board.clone(), 390.0, 844.0),
        render_harness,
        (390.0, 844.0),
        Env::new(true, 1.0),
    );
    phone_rt.frame(0.0);
    let (tx, ty) = phone_rt
        .find("root:tab1")
        .expect("compact board tab1 found");
    phone_rt.pointer_down(tx, ty);
    phone_rt.pointer_up(tx, ty);
    phone_rt.frame(1.0 / 60.0);
    assert_eq!(
        phone_rt.state.acts,
        vec![Act::Ui {
            key: tab_key("root:board"),
            value: Some(Value::from(1)),
        }]
    );

    // Desktop width: dragging card from column 0 to column 1 dispatches Act::Plugin.
    let mut desk_rt = Runtime::new(
        Harness::new(board, 1280.0, 800.0),
        render_harness,
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    desk_rt.frame(0.0);
    let (cx, cy) = desk_rt.find("root.0.0:card").expect("card found");
    let (dx, dy) = desk_rt.find("root.1:column").expect("target column found");
    desk_rt.pointer_down(cx, cy);
    desk_rt.pointer_move(cx + 12.0, cy);
    desk_rt.pointer_move(dx, dy);
    desk_rt.pointer_up(dx, dy);
    desk_rt.frame(1.0 / 60.0);

    assert_eq!(
        desk_rt.state.acts,
        vec![Act::Plugin {
            action: "move_issue".into(),
            args: json!({
                "card": "issue-1",
                "from": "todo",
                "to": "doing",
            }),
        }]
    );
}

#[test]
fn excessive_stack_depth_reports_error_without_unreachable_leaf() {
    // Build a stack nested MAX_DEPTH + 4 levels deep.
    let mut deep = Node::text("unreachable leaf");
    for _ in 0..(MAX_DEPTH + 4) {
        deep = Node::Stack {
            children: vec![deep],
        };
    }
    let mut rt = Runtime::new(
        Harness::new(deep, 1280.0, 800.0),
        render_harness,
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("the view nests too deep"))
    );
    assert!(
        !rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("unreachable leaf"))
    );
}

const STACK_VIEWPORTS: [(f32, f32); 2] = [(390.0, 844.0), (1280.0, 800.0)];
const STACK_COUNTS: [usize; 6] = [
    0,
    1,
    MAX_CHILDREN - 1,
    MAX_CHILDREN,
    MAX_CHILDREN + 1,
    MAX_CHILDREN + 50,
];
const STACK_OVERFLOW: &str = "the stack exceeds its child limit";

fn stack_harness(
    viewport: (f32, f32),
    count: usize,
    button: bool,
) -> Runtime<Harness> {
    let tree = Node::Stack {
        children: (0..count)
            .map(|index| {
                let label = format!("item-{index}");
                if button && index == 0 {
                    Node::primary_button(
                        label,
                        ButtonSize::Medium,
                        "select_item",
                        json!({"index": 0}),
                    )
                } else {
                    Node::text(label)
                }
            })
            .collect(),
    };
    let mut rt = Runtime::new(
        Harness::new(tree, viewport.0, viewport.1),
        render_harness,
        viewport,
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt
}

fn assert_stack_text(
    rt: &Runtime<Harness>,
    viewport: (f32, f32),
    count: usize,
) {
    let elements = rt.elements();
    let actual: Vec<_> = elements
        .iter()
        .filter_map(|element| element.text.as_deref())
        .collect();
    let expected: Vec<_> = if count <= MAX_CHILDREN {
        (0..count).map(|index| format!("item-{index}")).collect()
    } else {
        vec![STACK_OVERFLOW.to_owned()]
    };
    assert_eq!(actual, expected, "{count} children at {viewport:?}");
}

#[test]
fn stack_child_limit_renders_every_label_in_order_or_one_explicit_error() {
    for viewport in STACK_VIEWPORTS {
        for count in STACK_COUNTS {
            let rt = stack_harness(viewport, count, false);
            assert_stack_text(&rt, viewport, count);
        }
    }
}

#[test]
fn stack_child_limit_dispatches_at_exact_capacity_and_refuses_overflow() {
    const BUTTON: &str = "root.0:button";
    for viewport in STACK_VIEWPORTS {
        let allowed = stack_harness(viewport, MAX_CHILDREN, true);
        let previous = allowed.find(BUTTON).expect("button at the exact limit");
        for count in STACK_COUNTS {
            let mut rt = stack_harness(viewport, count, true);
            assert_stack_text(&rt, viewport, count);
            if (1..=MAX_CHILDREN).contains(&count) {
                let (x, y) =
                    rt.find(BUTTON).expect("button in an allowed stack");
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
                rt.frame(1.0 / 60.0);
                assert_eq!(
                    rt.state.acts,
                    [Act::Plugin {
                        action: "select_item".into(),
                        args: json!({"index": 0}),
                    }],
                    "{count} children at {viewport:?}",
                );
            } else {
                assert!(
                    rt.find(BUTTON).is_none(),
                    "{count} children at {viewport:?}"
                );
                let (x, y) = previous;
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
                rt.frame(1.0 / 60.0);
                assert!(
                    rt.state.acts.is_empty(),
                    "{count} children at {viewport:?}"
                );
            }
        }
    }
}

fn short_text() -> impl hegel::PrintableGenerator<String> {
    gs::text().codec("ascii").max_size(24)
}

#[hegel::composite]
fn arb_leaf(tc: &TestCase) -> Node {
    let tag: u8 = tc.draw(gs::integers::<u8>().min_value(0).max_value(18));
    match tag {
        0 => Node::Text {
            text: tc.draw(short_text()),
        },
        1 => Node::Rich {
            text: format!(
                "{} `code` **{}**",
                tc.draw(short_text()),
                tc.draw(short_text())
            ),
        },
        2 => Node::Mono {
            text: tc.draw(short_text()),
        },
        3 => Node::Num {
            text: tc.draw(short_text()),
        },
        4 => Node::Say {
            text: tc.draw(short_text()),
        },
        5 => Node::Heading {
            text: tc.draw(short_text()),
        },
        6 => Node::Badge {
            text: tc.draw(short_text()),
            hot: tc.draw(gs::booleans()),
        },
        7 => Node::Pill {
            text: tc.draw(short_text()),
            mono: tc.draw(gs::booleans()),
        },
        8 => Node::Status {
            state: tc.draw(
                gs::sampled_from(vec![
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
                ])
                .print_as_debug(),
            ),
            count: tc.draw(gs::optional(gs::integers::<u32>().max_value(99))),
            label: None,
        },
        9 => Node::Rule,
        10 => Node::Gap {
            size: tc.draw(
                gs::sampled_from(vec![
                    GapSize::Small,
                    GapSize::Medium,
                    GapSize::Large,
                ])
                .print_as_debug(),
            ),
        },
        11 => Node::Button {
            label: tc.draw(short_text()),
            action: "act".into(),
            args: Value::Null,
            kind: tc.draw(
                gs::sampled_from(vec![Kind::Primary, Kind::Plain, Kind::Ghost])
                    .print_as_debug(),
            ),
            icon: None,
            size: tc.draw(
                gs::sampled_from(vec![
                    ButtonSize::Small,
                    ButtonSize::Medium,
                    ButtonSize::Large,
                ])
                .print_as_debug(),
            ),
            wide: tc.draw(gs::booleans()),
        },
        12 => Node::Bars {
            lit: tc.draw(gs::integers::<u32>().max_value(20)),
            total: tc.draw(gs::integers::<u32>().min_value(1).max_value(20)),
            look: tc.draw(
                gs::sampled_from(vec![BarsLook::Calm, BarsLook::Hot])
                    .print_as_debug(),
            ),
            marks: vec![],
            labels: vec![],
        },
        13 => Node::Code {
            lang: Some("rust".into()),
            text: tc.draw(short_text()),
            first_line: tc.draw(gs::optional(
                gs::integers::<u32>().min_value(1).max_value(100),
            )),
        },
        14 => Node::Toned {
            text: tc.draw(short_text()),
            tone: tc.draw(
                gs::sampled_from(vec![
                    Tone::Neutral,
                    Tone::Good,
                    Tone::Warn,
                    Tone::Bad,
                    Tone::Info,
                ])
                .print_as_debug(),
            ),
            mono: tc.draw(gs::booleans()),
        },
        15 => Node::Figure {
            text: tc.draw(short_text()),
        },
        16 => Node::Empty {
            text: tc.draw(short_text()),
        },
        17 => Node::Step {
            tool: tc.draw(short_text()),
            kind: None,
            subject: tc.draw(short_text()),
            receipt: tc.draw(short_text()),
            state: tc.draw(
                gs::sampled_from(vec![
                    StepState::Done,
                    StepState::Running,
                    StepState::Failed,
                    StepState::Waits,
                    StepState::Stopped,
                ])
                .print_as_debug(),
            ),
            icon: None,
        },
        _ => Node::Invalid {
            why: tc.draw(short_text()),
        },
    }
}

#[hegel::composite]
fn arb_tree(tc: &TestCase, budget: usize) -> Node {
    if budget == 0 || tc.draw(gs::weighted_booleans(0.4)) {
        return tc.draw(arb_leaf().print_as_debug());
    }
    let kind: u8 = tc.draw(gs::integers::<u8>().min_value(0).max_value(7));
    let count: usize =
        tc.draw(gs::integers::<usize>().min_value(0).max_value(4));
    let mut children = Vec::with_capacity(count);
    for _ in 0..count {
        children.push(tc.draw(arb_tree(budget - 1).print_as_debug()));
    }
    match kind {
        0 => Node::Stack { children },
        1 => Node::Row { children },
        2 => Node::Line { children },
        3 => Node::Card { children },
        4 => Node::List { items: children },
        5 => Node::Section {
            id: "s".into(),
            title: tc.draw(short_text()),
            open: tc.draw(gs::booleans()),
            small: tc.draw(gs::booleans()),
            lead: vec![],
            children,
        },
        6 => Node::Tabs {
            id: "t".into(),
            before: vec![],
            tabs: vec![Tab {
                label: tc.draw(short_text()),
                badge: None,
                hot: false,
                children,
            }],
        },
        _ => Node::Scroll {
            height: Some(12.0),
            children,
        },
    }
}

#[test]
fn line_with_rich_and_wide_figure_stays_within_phone_width() {
    let tree = Node::Line {
        children: vec![
            Node::Rich {
                text: " `code` ****".into(),
            },
            Node::Figure {
                text: "000000000000000000000000".into(),
            },
        ],
    };
    let mut rt = Runtime::new(
        Harness::new(tree, 390.0, 844.0),
        render_harness,
        (390.0, 844.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert_layout_within_bounds(&rt, 390.0);
}

#[test]
fn artifact_card_stays_within_narrow_inspector_and_phone_widths() {
    let tree = Node::stack([
        Node::heading("Artifacts · 2"),
        Node::Card {
            children: vec![
                Node::Line {
                    children: vec![Node::rich(
                        "**very-long-explorer-prompt-filename-exceeding-sidebar.md**",
                    )],
                },
                Node::num("1.5 KB · f4dabae8 · prompts"),
                Node::row([
                    Node::Button {
                        label: "Preview".into(),
                        action: "act".into(),
                        args: json!({"action": "read", "encoding": "utf8"}),
                        kind: Kind::Plain,
                        icon: None,
                        size: ButtonSize::Small,
                        wide: false,
                    },
                    Node::Button {
                        label: "Base64".into(),
                        action: "act".into(),
                        args: json!({"action": "read", "encoding": "base64"}),
                        kind: Kind::Plain,
                        icon: None,
                        size: ButtonSize::Small,
                        wide: false,
                    },
                ]),
            ],
        },
    ]);

    for (width, height) in [(244.0_f32, 720.0_f32), (390.0_f32, 844.0_f32)] {
        let mut rt = Runtime::new(
            Harness::new(tree.clone(), width, height),
            render_harness,
            (width, height),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        assert_layout_within_bounds(&rt, width);
    }
}

#[hegel::test(test_cases = 40)]
fn arbitrary_recursive_trees_never_panic_and_obey_layout_invariants(
    tc: TestCase,
) {
    // Allow budgets above MAX_DEPTH to exercise depth clamping too.
    let budget: usize = tc.draw(
        gs::integers::<usize>()
            .min_value(0)
            .max_value(MAX_DEPTH + 3),
    );
    let tree = tc.draw(arb_tree(budget).print_as_debug());
    let (width, height) = tc.draw(gs::sampled_from(vec![
        (1280.0_f32, 800.0_f32),
        (390.0_f32, 844.0_f32),
    ]));

    let mut rt = Runtime::new(
        Harness::new(tree, width, height),
        render_harness,
        (width, height),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert_layout_within_bounds(&rt, width);
}

#[test]
fn todo_band_aligns_step_labels_and_toggles_cleanly() {
    let steps = [
        "Find where the loop reads the header",
        "Pass the parsed header to the retry policy",
        "Cap the wait at the policy's longest delay",
        "Add tests against the fake server",
    ];
    let tree = Node::Section {
        id: "todo-band".into(),
        title: String::new(),
        open: true,
        small: true,
        lead: vec![
            Node::Bars {
                lit: 1,
                total: 4,
                look: BarsLook::Calm,
                marks: vec![],
                labels: vec![],
            },
            Node::Num {
                text: "2 of 4".into(),
            },
            Node::Text {
                text: steps[1].into(),
            },
        ],
        children: vec![
            Node::Row {
                children: vec![
                    Node::Status {
                        state: State::Done,
                        count: None,
                        label: None,
                    },
                    Node::Toned {
                        text: steps[0].into(),
                        tone: Tone::Neutral,
                        mono: false,
                    },
                ],
            },
            Node::Row {
                children: vec![
                    Node::Status {
                        state: State::Working,
                        count: None,
                        label: None,
                    },
                    Node::Text {
                        text: steps[1].into(),
                    },
                ],
            },
            Node::Row {
                children: vec![
                    Node::Num { text: "3".into() },
                    Node::Text {
                        text: steps[2].into(),
                    },
                ],
            },
            Node::Row {
                children: vec![
                    Node::Num { text: "4".into() },
                    Node::Text {
                        text: steps[3].into(),
                    },
                ],
            },
        ],
    };

    // Desktop: all four step labels align on one crisp vertical line with uniform height.
    let mut rt = Runtime::new(
        Harness::new(tree.clone(), 760.0, 600.0),
        render_harness,
        (760.0, 600.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert_layout_within_bounds(&rt, 760.0);

    let elements = rt.elements();
    // Skip the lead header text (y smallest) when matching step[1].
    let step_rects: Vec<[f32; 4]> = steps
        .iter()
        .map(|label| {
            elements
                .iter()
                .filter(|e| e.text.as_deref() == Some(*label))
                .max_by(|a, b| a.rect[1].total_cmp(&b.rect[1]))
                .unwrap_or_else(|| panic!("missing step label `{label}`"))
                .rect
        })
        .collect();
    let base_x = step_rects[0][0];
    let base_h = step_rects[0][3];
    for (idx, rect) in step_rects.iter().enumerate() {
        assert!(
            (rect[0] - base_x).abs() <= 0.5,
            "step {idx} x={} does not align with step 0 x={base_x}",
            rect[0]
        );
        assert!(
            (rect[3] - base_h).abs() <= 1.0,
            "step {idx} h={} differs from step 0 h={base_h}",
            rect[3]
        );
    }

    // Expand/collapse toggle works cleanly.
    let (sx, sy) = rt.find("root:section").expect("todo section header found");
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    rt.frame(1.0);
    assert!(
        !rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some(steps[0])),
        "collapsing todo section hides step rows"
    );

    let (sx, sy) = rt
        .find("root:section")
        .expect("collapsed todo section header found");
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    rt.frame(2.0 / 60.0);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some(steps[0])),
        "re-expanding todo section shows step rows"
    );

    // Phone width: lays out cleanly with zero overflow.
    let mut phone = Runtime::new(
        Harness::new(tree, 360.0, 800.0),
        render_harness,
        (360.0, 800.0),
        Env::new(true, 1.0),
    );
    phone.frame(0.0);
    assert_layout_within_bounds(&phone, 360.0);
}

#[test]
fn markdown_prose_links_open_on_click_and_keyboard_in_prose_and_lists() {
    #[derive(Default)]
    struct LinkState {
        markdown: String,
        opened: Vec<String>,
    }

    fn view(state: &LinkState, _cx: &mut Cx<LinkState>) -> El {
        col().w(480.0).min_w(0.0).child(
            heiko_ui_tree_rune::prose::draw_markdown_prose_with_links(
                &state.markdown,
                &Palette::HEIKO,
                |s: &mut LinkState, url| s.opened.push(url.to_owned()),
            ),
        )
    }

    let md = concat!(
        "See [Audit link](https://example.com/audit) in prose.\n\n",
        "- Item with [Nested link](https://example.com/nested)\n",
        "- Unsafe [Script](javascript:alert(1)) stays inert\n",
    );
    let mut rt = Runtime::new(
        LinkState {
            markdown: md.to_owned(),
            opened: Vec::new(),
        },
        view,
        (480.0, 320.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Click ordinary prose link.
    let (ax, ay) = rt
        .find("https://example.com/audit")
        .expect("prose link hit target found");
    rt.pointer_down(ax, ay);
    rt.pointer_up(ax, ay);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.opened, vec!["https://example.com/audit"]);

    // Click nested list link.
    let (lx, ly) = rt
        .find("https://example.com/nested")
        .expect("nested list link hit target found");
    rt.pointer_down(lx, ly);
    rt.pointer_up(lx, ly);
    rt.frame(2.0 / 60.0);
    assert_eq!(
        rt.state.opened,
        vec!["https://example.com/audit", "https://example.com/nested",]
    );

    // Unsupported scheme is not registered as an actionable link.
    assert!(
        rt.find("javascript:alert(1)").is_none(),
        "javascript: link must not register as a pressable link"
    );

    // Keyboard activation (Tab to first link, then Enter).
    rt.state.opened.clear();
    let tab = rune::KeyEvent {
        key: rune::Key::Tab,
        mods: rune::Mods::default(),
    };
    rt.key(tab.clone());
    rt.key_up(tab);
    rt.frame(3.0 / 60.0);
    let enter = rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    };
    rt.key(enter.clone());
    rt.key_up(enter);
    rt.frame(4.0 / 60.0);
    assert_eq!(rt.state.opened, vec!["https://example.com/audit"]);
}

#[test]
fn supported_external_url_property_rejects_unsafe_and_accepts_http_https_mailto()
 {
    hegel::hegel(|tc: TestCase| {
        let slug = tc.draw(
            gs::text()
                .alphabet("abcdefghijklmnopqrstuvwxyz0123456789-_")
                .min_size(1)
                .max_size(16),
        );
        let https = format!("https://example.com/{slug}");
        let http = format!("http://example.com/{slug}");
        let mailto = format!("mailto:{slug}@example.com");
        assert!(heiko_ui_tree_rune::prose::is_supported_external_url(&https));
        assert!(heiko_ui_tree_rune::prose::is_supported_external_url(&http));
        assert!(heiko_ui_tree_rune::prose::is_supported_external_url(
            &mailto
        ));

        let bad_scheme = tc.draw(gs::sampled_from(vec![
            "javascript:",
            "file:///",
            "data:text/plain,",
            "",
        ]));
        let bad = format!("{bad_scheme}{slug}");
        assert!(!heiko_ui_tree_rune::prose::is_supported_external_url(&bad));
    });
}
