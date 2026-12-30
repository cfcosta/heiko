use hegel::{TestCase, generators as gs};
use heiko_ui_client::plan::Node as ClientNode;
use heiko_ui_data::theme::Palette;
use heiko_ui_tree_rune::prose::draw_markdown_prose_with_links;
use rune::{
    Cx,
    El,
    ElementInfo,
    Env,
    Key,
    KeyEvent,
    Mods,
    Runtime,
    ScrollSpec,
    col,
};

use super::{Harness, assert_layout_within_bounds, render_harness};

fn element(elements: &[ElementInfo], expected: &str) -> ElementInfo {
    elements
        .iter()
        .find(|el| !el.exiting && el.text.as_deref() == Some(expected))
        .unwrap_or_else(|| panic!("missing Markdown text {expected:?}"))
        .clone()
}

fn click<S: 'static>(runtime: &mut Runtime<S>, x: f32, y: f32) {
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(1.0 / 60.0);
}

fn key<S: 'static>(runtime: &mut Runtime<S>, key: Key, cmd: bool) {
    let event = KeyEvent {
        key,
        mods: Mods {
            cmd,
            ..Mods::default()
        },
    };
    runtime.key(event.clone());
    runtime.key_up(event);
    runtime.frame(1.0 / 60.0);
}

#[test]
fn live_rune_prose_draws_gfm_and_copies_logical_bytes_at_each_width() {
    let code = format!("let answer = {};", "very_long_identifier".repeat(7));
    let logical = "A flat-printed example with theme.rs and שלום وأهلاً 🦀";
    let markdown = format!(
        "# Flat Printed UI\n\nA **flat-printed** *example* with `theme.rs` and שלום وأهلاً 🦀\n\n\
         > Quoted note with `code`.\n\n\
         - First item\n  - Nested item\n  - [x] Completed task\n- Second item\n\n\
         | Column | Value |\n| :--- | ---: |\n| Theme | Heiko |\n| Tokens | 42 |\n\n\
         ```rust\n{code}\n```"
    );
    for width in [375.0, 680.0, 1440.0] {
        let viewport = (width, 850.0);
        let mut runtime = Runtime::new(
            Harness::new(
                ClientNode::Prose {
                    key: None,
                    markdown: markdown.clone(),
                },
                width,
            ),
            render_harness,
            viewport,
            Env::new(true, 1.0),
        );
        heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
        let clipboard = rune::clipboard::memory();
        runtime.use_clipboard(&clipboard);
        runtime.frame(0.0);
        assert_layout_within_bounds(&runtime, width);

        let elements = runtime.elements();
        for expected in [
            "Flat Printed UI",
            logical,
            "Quoted note with code.",
            "First item",
            "Nested item",
            "☑ Completed task",
            "Second item",
            "Column",
            "Value",
            "Theme",
            "Heiko",
            "Tokens",
            "42",
            &code,
        ] {
            let item = element(&elements, expected);
            assert!(
                item.visible[2] > 0.0 && item.visible[3] > 0.0,
                "{expected:?}"
            );
        }
        let displayed_code = element(&elements, &code);
        assert!(displayed_code.wrap);
        if width == 375.0 {
            let height = displayed_code.text_size.unwrap()[1];
            assert!(
                height > 2.0 * displayed_code.text_style.unwrap().line_height
            );
        }
        for expected in [logical, &code] {
            let item = element(&elements, expected);
            let [x, y, _, _] = item.visible;
            let first_line = item.text_style.unwrap().line_height;
            click(&mut runtime, x + 5.0, y + first_line / 2.0);
            key(&mut runtime, Key::Command('a'), true);
            assert_eq!(runtime.selected_text().as_deref(), Some(expected));
            key(&mut runtime, Key::Command('c'), true);
            assert_eq!(
                clipboard.content().unwrap().text().as_bytes(),
                expected.as_bytes()
            );
        }
    }
}

struct Article {
    source: String,
    width: f32,
    height: f32,
    opened: Vec<String>,
}

fn article(state: &Article, _: &mut Cx<Article>) -> El {
    col()
        .key("article")
        .size(state.width, state.height)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(draw_markdown_prose_with_links(
            &state.source,
            &Palette::HEIKO,
            |s: &mut Article, url| s.opened.push(url.to_owned()),
        ))
}

fn render_article(source: String, width: f32, height: f32) -> Runtime<Article> {
    let state = Article {
        source,
        width,
        height,
        opened: Vec::new(),
    };
    let mut runtime =
        Runtime::new(state, article, (width, height), Env::new(true, 1.0));
    heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
    runtime.frame(0.0);
    runtime
}

#[hegel::test(test_cases = 36)]
fn live_rune_prose_routes_only_the_generated_allowed_link(tc: TestCase) {
    let slug = tc.draw(
        gs::text()
            .alphabet("abcdef0123456789")
            .min_size(1)
            .max_size(10),
    );
    let width = tc.draw(gs::sampled_from(vec![375.0, 680.0, 1440.0]));
    let prefix =
        tc.draw(gs::sampled_from(vec!["**Review**", "*Review*", "`Review`"]));
    let marker =
        tc.draw(gs::sampled_from(vec!["", "> ", "- ", "- Parent\n  - "]));
    let allowed = format!("https://example.com/{slug}");
    let denied = format!("javascript:{slug}");
    let source =
        format!("{marker}{prefix} [issue]({allowed}) [script]({denied})");
    let mut runtime = render_article(source, width, 450.0);
    let expected = "Review issue script";
    assert!(element(&runtime.elements(), expected).visible[3] > 0.0);
    assert!(
        runtime.find(&denied).is_none(),
        "unsupported link registered"
    );
    let (x, y) = runtime.find(&allowed).expect("usable allowed link");
    click(&mut runtime, x, y);
    assert_eq!(runtime.state.opened, std::slice::from_ref(&allowed));

    let mut keyboard =
        render_article(runtime.state.source.clone(), width, 450.0);
    key(&mut keyboard, Key::Tab, false);
    key(&mut keyboard, Key::Enter, false);
    assert_eq!(keyboard.state.opened, [allowed]);
}

#[test]
fn live_rune_prose_retains_a_reading_anchor_after_appending_markdown() {
    let anchor = "Reading anchor";
    let mut paragraphs = vec!["Past content"; 12];
    paragraphs.push(anchor);
    paragraphs.extend(["More content"; 12]);
    let mut runtime = render_article(paragraphs.join("\n\n"), 375.0, 225.0);
    let initial = element(&runtime.elements(), anchor);
    runtime.update(|_, tx| tx.scroll_to_y("article", initial.rect[1] - 40.0));
    runtime.frame(1.0 / 60.0);
    let before = element(&runtime.elements(), anchor);
    assert!((before.rect[1] - 40.0).abs() < 0.5);
    assert!(before.visible[3] > 0.0);
    runtime.update(|state, _| {
        state.source.push_str("\n\nA newly streamed paragraph.")
    });
    runtime.frame(1.0 / 60.0);
    let after = element(&runtime.elements(), anchor);
    assert_eq!(after.rect, before.rect);
    assert_eq!(after.visible, before.visible);
    assert!(
        element(&runtime.elements(), "A newly streamed paragraph.").rect[3]
            > 0.0
    );
}

#[test]
fn link_targets_preserve_the_original_href_and_reject_incomplete_authorities() {
    use heiko_ui_tree_rune::prose::LinkTarget::{self, Mail, Web};
    let good = "HTTPS://example.org/a?name=hello%20world#section";
    let mail = "mailto:help@example.org";
    assert_eq!(LinkTarget::parse(good), Some(Web(good)));
    assert_eq!(LinkTarget::parse(mail), Some(Mail(mail)));
    for bad in [
        "https:/missing",
        "https://",
        "https:///path",
        "http://?q",
        "https://.invalid",
        "https://a:b:c",
        "https://bad\nhost",
        "http://space here",
        "http://\\evil",
        "mailto:",
        "mailto:/etc",
        "mailto:?subject=Hello",
        "file:///tmp/x",
        "javascript:alert(1)",
        "data:,no",
        "//example.org",
    ] {
        assert_eq!(LinkTarget::parse(bad), None, "{bad:?}");
    }
    let long = format!("https://example.org/{}", "x".repeat(2048));
    assert_eq!(LinkTarget::parse(&long), None);
}

fn render_split(node: ClientNode, width: f32, height: f32) -> Runtime<Harness> {
    let mut runtime = Runtime::new(
        Harness::new(node, width),
        |state: &Harness, cx: &mut Cx<Harness>| {
            render_harness(state, cx).h_full()
        },
        (width, height),
        Env::new(true, 1.0),
    );
    heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
    runtime.frame(0.0);
    runtime
}

#[test]
fn nested_left_split_with_footer_stays_within_viewport_bounds() {
    use heiko_ui_client::plan::SplitSide;

    let inbox_preview = ClientNode::Footer {
        footer: Box::new(ClientNode::Text {
            key: None,
            text: "Send".into(),
        }),
        content: Box::new(ClientNode::Prose {
            key: None,
            markdown: "Built **Greece from GRU**.".into(),
        }),
    };
    let inbox_split = ClientNode::Split {
        width: 320,
        side: SplitSide::Left,
        rail: Box::new(ClientNode::Text {
            key: None,
            text: "Waiting".into(),
        }),
        content: Box::new(inbox_preview),
    };
    let right_chat = ClientNode::Split {
        width: 324,
        side: SplitSide::Right,
        rail: Box::new(ClientNode::Prose {
            key: None,
            markdown: "**Milo** reply".into(),
        }),
        content: Box::new(inbox_split),
    };
    let outer = ClientNode::Split {
        width: 240,
        side: SplitSide::Left,
        rail: Box::new(ClientNode::Text {
            key: None,
            text: "heiko".into(),
        }),
        content: Box::new(right_chat),
    };
    let runtime = render_split(outer, 1280.0, 800.0);
    assert_layout_within_bounds(&runtime, 1280.0);
    let send = element(&runtime.elements(), "Send");
    assert!(
        send.rect[1] + send.rect[3] <= 800.0,
        "footer button clipped below viewport: {:?}",
        send.rect
    );
    assert!(
        send.visible[3] >= send.rect[3] - 0.5,
        "footer button vertically clipped: rect={:?} visible={:?}",
        send.rect,
        send.visible
    );
}

#[hegel::test(test_cases = 24)]
fn nested_desktop_splits_never_clip_footers_across_viewports(tc: TestCase) {
    use heiko_ui_client::plan::SplitSide;

    let width = tc.draw(gs::sampled_from(vec![1120.0, 1280.0, 1440.0]));
    let height = tc.draw(gs::sampled_from(vec![640.0, 800.0, 960.0]));
    let with_right = tc.draw(gs::booleans());

    let inner_content = ClientNode::Footer {
        footer: Box::new(ClientNode::Text {
            key: None,
            text: "Send".into(),
        }),
        content: Box::new(ClientNode::Text {
            key: None,
            text: "Body".into(),
        }),
    };
    let inner_split = ClientNode::Split {
        width: 300,
        side: SplitSide::Left,
        rail: Box::new(ClientNode::Text {
            key: None,
            text: "List".into(),
        }),
        content: Box::new(inner_content),
    };
    let middle = if with_right {
        ClientNode::Split {
            width: 324,
            side: SplitSide::Right,
            rail: Box::new(ClientNode::Text {
                key: None,
                text: "Chat".into(),
            }),
            content: Box::new(inner_split),
        }
    } else {
        inner_split
    };
    let outer = ClientNode::Split {
        width: 240,
        side: SplitSide::Left,
        rail: Box::new(ClientNode::Text {
            key: None,
            text: "Nav".into(),
        }),
        content: Box::new(middle),
    };
    let runtime = render_split(outer, width, height);
    assert_layout_within_bounds(&runtime, width);
    let send = element(&runtime.elements(), "Send");
    assert!(
        send.rect[1] + send.rect[3] <= height,
        "footer button clipped at {width}x{height}: {:?}",
        send.rect
    );
}
