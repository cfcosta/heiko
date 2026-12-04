//! The pieces (`src/pieces`), under the layout laws: each one drawn
//! alone at a phone's width, a wider phone's, the narrowest desktop's
//! and the boards' own, has no control of zero size and none that runs
//! out of its width. The pieces that take data hold the same for any
//! data: any counts for bars, any text for rows, any ranges for a
//! matched line, ragged rows for a table.

use std::{cell::RefCell, ops::Range, rc::Rc};

use gpui::{
    AnyElement,
    Context,
    Entity,
    IntoElement,
    Render,
    SharedString,
    TestAppContext,
    VisualTestContext,
    Window,
    div,
    prelude::*,
    px,
    size,
};
use hegel::generators as gs;
use heiko_ui_kit::{
    assets::{Icon, State},
    components::*,
    input::TextInput,
    markdown::Align,
    probe,
    theme::{PHONE_MAX, Theme},
};

/// The widths every piece is drawn at.
const WIDTHS: [f32; 4] = [320., 390., 720., 1440.];

/// Draws a piece for a theme, at a width, with a text field to hold.
type Piece = Rc<dyn Fn(&Theme, f32, &Entity<TextInput>) -> AnyElement>;

struct Sandbox {
    piece: Rc<RefCell<Piece>>,
    width: Rc<RefCell<f32>>,
    input: Entity<TextInput>,
}

impl Render for Sandbox {
    fn render(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        probe::clear(cx);
        let theme = Theme::heiko();
        let width = *self.width.borrow();
        let piece = (self.piece.borrow())(&theme, width, &self.input);
        // The piece's own box is probed too, so a piece with no control
        // in it is still held to its width.
        div().w(px(width)).flex().flex_col().child(probe::attach(
            div().w_full().flex().flex_col().child(piece),
            "piece",
            "piece",
            "piece",
        ))
    }
}

struct Harness {
    cx: VisualTestContext,
    piece: Rc<RefCell<Piece>>,
    width: Rc<RefCell<f32>>,
}

impl Harness {
    fn new() -> Self {
        let mut app = TestAppContext::single();
        app.update(|cx| {
            heiko_ui_kit::init(cx);
            probe::install(cx);
        });
        let empty: Piece = Rc::new(|_, _, _| div().into_any_element());
        let piece = Rc::new(RefCell::new(empty));
        let width = Rc::new(RefCell::new(WIDTHS[0]));
        let window = app.open_window(size(px(WIDTHS[0]), px(900.)), {
            let (piece, width) = (piece.clone(), width.clone());
            move |_, cx| Sandbox {
                piece,
                width,
                input: cx.new(|cx| TextInput::new("Steer the run", cx)),
            }
        });
        let cx = VisualTestContext::from_window(window.into(), &app);
        Self { cx, piece, width }
    }

    fn show(&mut self, piece: Piece, width: f32) {
        *self.piece.borrow_mut() = piece;
        *self.width.borrow_mut() = width;
        self.cx.simulate_resize(size(px(width), px(900.)));
        self.cx.run_until_parked();
        self.cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    /// What breaks the layout laws in what was last shown.
    fn problems(&mut self, width: f32) -> Vec<String> {
        let elements = self.cx.update(|_, cx| probe::snapshot(cx));
        let mut problems = Vec::new();
        for el in &elements {
            let x: f32 = el.bounds.origin.x.into();
            let w: f32 = el.bounds.size.width.into();
            let h: f32 = el.bounds.size.height.into();
            // The piece's own box may be empty (a table of nothing); a
            // control in it may not.
            if el.kind != "piece" && (w <= 0. || h <= 0.) {
                problems.push(format!(
                    "{}({:?}) zero size ({w:.1}x{h:.1})",
                    el.kind, el.id
                ));
            }
            if probe::runs_out(el, &elements, width) {
                problems.push(format!(
                    "{}({:?}) overflows: x={x:.1}..{:.1} outside \
                     0..{width:.1}",
                    el.kind,
                    el.id,
                    x + w
                ));
            }
        }
        problems
    }

    /// Draws `piece` at `width` and holds it to the layout laws.
    fn check(&mut self, name: &str, piece: Piece, width: f32) {
        self.show(piece, width);
        let problems = self.problems(width);
        assert!(
            problems.is_empty(),
            "{name} at {width}:\n{}",
            problems.join("\n")
        );
    }

    /// Draws `piece` at every width.
    fn check_all(&mut self, name: &str, piece: Piece) {
        for width in WIDTHS {
            self.check(name, piece.clone(), width);
        }
    }
}

fn s(text: &'static str) -> SharedString {
    SharedString::new_static(text)
}

fn el(element: impl IntoElement) -> AnyElement {
    element.into_any_element()
}

fn compact(width: f32) -> bool {
    px(width) < PHONE_MAX
}

fn hang(width: f32) -> Hang {
    if compact(width) {
        Hang::Phone
    } else {
        Hang::Feed
    }
}

fn piece(
    draw: impl Fn(&Theme, f32, &Entity<TextInput>) -> AnyElement + 'static,
) -> Piece {
    Rc::new(draw)
}

/// Every piece, by its name, with the boards' sample content.
fn pieces() -> Vec<(&'static str, Piece)> {
    let small = |label: &'static str, t: &Theme| {
        el(btn(label, BtnKind::Plain, BtnSize::Small, t))
    };
    vec![
        (
            "status_icon",
            piece(|t, _, _| {
                el(div().flex().children(
                    State::ALL.into_iter().map(|state| status_icon(state, t)),
                ))
            }),
        ),
        (
            "status_icon_in",
            piece(|t, _, _| el(status_icon_in(State::Asks, t.dim))),
        ),
        (
            "state_count",
            piece(|t, _, _| {
                el(div()
                    .flex()
                    .child(state_count(State::Flagged, 1, t))
                    .child(state_count(State::Met, 0, t)))
            }),
        ),
        (
            "badge",
            piece(|t, _, _| {
                el(div()
                    .flex()
                    .child(badge("3", false, t))
                    .child(badge("8", true, t)))
            }),
        ),
        (
            "pill",
            piece(|t, _, _| {
                el(div()
                    .flex()
                    .child(pill("In progress", t))
                    .child(mono_pill("P1", t))
                    .child(small_pill("P2", t))
                    .child(pill_with(
                        status_icon(State::Working, t),
                        "reviewer",
                        t,
                    )))
            }),
        ),
        ("name_tag", piece(|t, _, _| el(name_tag("is-3f2a", t)))),
        (
            "kbd",
            piece(|t, _, _| {
                el(div()
                    .flex()
                    .child(kbd("ctrl n", t))
                    .child(kbd_on("\u{21b5}", t)))
            }),
        ),
        (
            "avatar",
            piece(|t, _, _| el(div().flex().child(avatar("C", t)))),
        ),
        (
            "maker_mark",
            piece(|t, _, _| {
                el(div()
                    .flex()
                    .child(maker_mark(Maker::You(s("C")), t))
                    .child(maker_mark(Maker::Agent, t)))
            }),
        ),
        (
            "attention_dot",
            piece(|t, _, _| el(div().flex().child(attention_dot(t)))),
        ),
        (
            "icon_box_button",
            piece(|t, _, _| {
                el(div()
                    .flex()
                    .child(icon_box_button("attach", "@", t))
                    .child(icon_box_button_with("search", Icon::Search, t))
                    .child(touch_icon_button("new", Icon::Plus, t)))
            }),
        ),
        (
            "btn",
            piece(|t, _, _| {
                let kinds = [BtnKind::Primary, BtnKind::Plain, BtnKind::Ghost];
                let sizes = [
                    BtnSize::Small,
                    BtnSize::Base,
                    BtnSize::Medium,
                    BtnSize::Touch,
                ];
                el(div()
                    .flex()
                    .flex_wrap()
                    .children(
                        kinds
                            .into_iter()
                            .flat_map(|kind| {
                                sizes.into_iter().map(move |size| (kind, size))
                            })
                            .map(|(kind, size)| btn("Land", kind, size, t)),
                    )
                    .child(btn_with(
                        Some(el(icon_box_button("x", "+", t))),
                        "Send",
                        Some(el(kbd_on("\u{21b5}", t))),
                        BtnKind::Primary,
                        BtnSize::Base,
                        t,
                    )))
            }),
        ),
        (
            "seg_control",
            piece(|t, _, _| {
                el(div().flex().child(seg_control(
                    vec![
                        segment("Let through", true, t),
                        segment("Refuse", false, t),
                    ],
                    t,
                )))
            }),
        ),
        (
            "tab",
            piece(|t, width, _| {
                el(div()
                    .flex()
                    .flex_wrap()
                    .child(tab("Board", true, t))
                    .child(tab("List", false, t))
                    .child(tab_with(
                        Some(el(status_icon(State::Working, t))),
                        "retry-after",
                        Some(el(badge("8", true, t))),
                        false,
                        compact(width),
                        t,
                    )))
            }),
        ),
        (
            "word",
            piece(|t, _, _| el(div().flex().child(word("main", t)))),
        ),
        (
            "with_sentence",
            piece(|t, _, _| {
                el(with_sentence(
                    [
                        Phrase::Said(s("for")),
                        Phrase::Word(el(word("no issue", t))),
                        Phrase::Said(s("in")),
                        Phrase::Word(el(word("heiko-agent", t))),
                        Phrase::Said(s("from")),
                        Phrase::Word(el(word("main", t))),
                        Phrase::Said(s("with")),
                        Phrase::Word(el(word("gpt-6.2-sol", t))),
                        Phrase::Word(el(word("auto", t))),
                    ],
                    t,
                ))
            }),
        ),
        (
            "brand",
            piece(|t, _, _| {
                el(div().flex().child(brand(t)).child(brand_mark(t)))
            }),
        ),
        (
            "project_switcher",
            piece(|t, _, _| {
                el(sidebar(t).child(project_switcher(
                    "H",
                    "heiko-agent",
                    vec![
                        el(project_square("D", SquareLook::Dim, t)),
                        el(project_square("Ho", SquareLook::Filled, t)),
                    ],
                    t,
                )))
            }),
        ),
        (
            "switcher_menu",
            piece(|t, _, _| {
                el(switcher_menu(
                    vec![
                        el(menu_row(
                            Some(el(project_square(
                                "H",
                                SquareLook::Current,
                                t,
                            ))),
                            "heiko-agent",
                            Some(el(badge("6", true, t))),
                            true,
                            t,
                        )),
                        el(menu_rule(t)),
                        el(menu_row(None, "New project", None, false, t)),
                    ],
                    t,
                ))
            }),
        ),
        (
            "side_row",
            piece(|t, _, _| {
                el(sidebar(t)
                    .child(side_section("Runs", t))
                    .child(side_row(
                        Some(el(status_icon(State::Working, t))),
                        "retry-after",
                        None,
                        true,
                        t,
                    ))
                    .child(side_tree(
                        vec![el(side_row(
                            Some(el(status_icon(State::Asks, t))),
                            "plugin-docs",
                            Some(el(row_need("asks", t))),
                            false,
                            t,
                        ))],
                        t,
                    ))
                    .child(side_row(
                        None,
                        "New run",
                        Some(el(kbd("ctrl n", t))),
                        false,
                        t,
                    ))
                    .child(side_row(
                        None,
                        "Older",
                        Some(el(row_meta("1 older run", t))),
                        false,
                        t,
                    ))
                    .child(side_foot().child(side_row(
                        None,
                        "Plugins",
                        Some(el(badge("2", false, t))),
                        false,
                        t,
                    ))))
            }),
        ),
        (
            "content_panel",
            piece(|t, _, _| {
                el(content_panel(t)
                    .child(
                        top_bar(t)
                            .child(crumbs(
                                None,
                                &[s("heiko-agent"), s("Issues"), s("is-3f2a")],
                                t,
                            ))
                            .child(bar_actions(vec![
                                el(btn(
                                    "Fork",
                                    BtnKind::Ghost,
                                    BtnSize::Base,
                                    t,
                                )),
                                el(btn(
                                    "New run on this issue",
                                    BtnKind::Plain,
                                    BtnSize::Base,
                                    t,
                                )),
                            ])),
                    )
                    .child(page_column().child(section_title("Settings", t))))
            }),
        ),
        (
            "crumbs",
            piece(|t, _, _| {
                el(crumbs(
                    Some(el(status_icon(State::Asks, t))),
                    &[s("plugin-docs")],
                    t,
                ))
            }),
        ),
        (
            "thread_column",
            piece(|t, width, _| {
                el(thread(compact(width)).child(
                    thread_column()
                        .child(title_block(
                            Some(s("is-3f2a")),
                            "Honor Retry-After on 429 and 503",
                            Some(s("Servers send Retry-After on 429 and \
                                    503, and the retry loop ignores it.")),
                            compact(width),
                            t,
                        ))
                        .child(sub_heading("Ready to pick up", t))
                        .child(run_tabs(
                            vec![
                                el(tab("retry-after", true, t)),
                                el(tab("backoff, fork", false, t)),
                            ],
                            t,
                        )),
                ))
            }),
        ),
        (
            "prop_panel",
            piece(|t, _, _| {
                el(prop_panel(
                    vec![
                        el(prop_group(
                            None,
                            vec![
                                el(prop_row(
                                    "Column",
                                    pill("In progress", t),
                                    t,
                                )),
                                el(prop_row("Created", "Today 04:31", t)),
                            ],
                            t,
                        )),
                        el(prop_group(
                            Some(s("Repositories")),
                            vec![
                                el(repo_row("heiko-agent", Some((3, 1)), t)),
                                el(repo_row("heiko-plugins", None, t)),
                            ],
                            t,
                        )),
                    ],
                    t,
                ))
            }),
        ),
        (
            "item_row",
            piece(|t, width, _| {
                let look = |selected, answered, alert| ItemLook {
                    selected,
                    answered,
                    alert,
                    touch: compact(width),
                    tall: selected,
                };
                el(list_pane(t)
                    .child(item_row(
                        status_icon(State::Asks, t),
                        "plugin-docs",
                        None,
                        "Asks to work in heiko-plugins too",
                        look(true, false, false),
                        t,
                    ))
                    .child(item_row(
                        status_icon(State::Failing, t),
                        "lane-audit",
                        Some(s("11:47")),
                        "The goal is not met, 2 of 2 continuations used",
                        look(false, false, true),
                        t,
                    ))
                    .child(item_row(
                        status_icon_in(State::ReadyToLand, t.dim),
                        "rotation-jitter",
                        None,
                        "Landed in heiko-agent and heiko-plugins",
                        look(false, true, false),
                        t,
                    )))
            }),
        ),
        (
            "table",
            piece(|t, _, _| {
                let weights = [0.6, 2.4, 0.7];
                el(div()
                    .flex()
                    .flex_col()
                    .child(table_head(
                        vec![el("Issue"), el("Title"), el("Created by")],
                        &[],
                        &weights,
                        t,
                    ))
                    .child(table_group_row("Ready", Some(s("3")), t))
                    .child(table_row(
                        vec![
                            el(num("is-14cd", t)),
                            el("Jitter on top of the hint"),
                            el(cell_row(vec![el(maker_mark(Maker::Agent, t))])),
                        ],
                        &[],
                        &weights,
                        t,
                    )))
            }),
        ),
        (
            "note_row",
            piece(|t, _, _| {
                el(note_row(
                    "Retry policy honors server hints",
                    "decision",
                    Some(s("2 links")),
                    "4 days ago",
                    "When the server sends retry-after, it wins over our \
                     backoff, capped at max_delay.",
                    t,
                ))
            }),
        ),
        (
            "change_row",
            piece(|t, _, _| {
                el(feed_card(false, Hang::Flush, t)
                    .child(change_row(
                        "is-14cd",
                        "Jitter on top of the hint",
                        Some(el(pill("P2", t))),
                        true,
                        false,
                        false,
                        t,
                    ))
                    .child(change_row(
                        "qpvuntsm",
                        "feat(heiko-ai): jittered exponential backoff",
                        None,
                        false,
                        true,
                        false,
                        t,
                    )))
            }),
        ),
        (
            "server_row",
            piece(move |t, _, _| {
                el(server_row(
                    status_icon(State::Met, t),
                    "linear",
                    "https://mcp.linear.app/mcp",
                    vec![small("Details", t), small("Reconnect", t)],
                    vec![
                        el(json_block("{\n  \"command\": \"db-mcp\"\n}", t)),
                        el(tools_row(vec![
                            el(tool_chip("list_issues", t)),
                            el(tool_chip("create_issue", t)),
                        ])),
                        el(error_line(
                            "the environment variable 'PLAYWRIGHT_BROWSERS' \
                             is not set",
                            t,
                        )),
                    ],
                    t,
                ))
            }),
        ),
        (
            "rule_row",
            piece(move |t, _, _| {
                el(rule_row(
                    "R2",
                    "Library code returns errors. No unwrap or expect \
                     outside tests.",
                    "checks edit.newText, write.content",
                    Some(s("let secs: u64 = \
                            header.to_str().unwrap().parse().unwrap();")),
                    thresholds(
                        20,
                        &[5, 15],
                        &[(3, s("0.30")), (14, s("0.80"))],
                        t,
                    ),
                    state_count(State::Failing, 1, t),
                    vec![small("Edit", t), small("Remove", t)],
                    t,
                ))
            }),
        ),
        (
            "setting_row",
            piece(|t, _, _| {
                el(setting_row(
                    "When the decider can't answer",
                    seg_control(
                        vec![
                            segment("Let through", true, t),
                            segment("Refuse", false, t),
                        ],
                        t,
                    ),
                    t,
                ))
            }),
        ),
        (
            "search_field",
            piece(|t, _, input| el(search_field(input, t))),
        ),
        (
            "search_box",
            piece(|t, _, _| el(search_box("a draft, not edited here", t))),
        ),
        (
            "issue_card_of",
            piece(|t, _, _| {
                el(issue_card_of(
                    vec![
                        el(issue_title("Jitter on top of the hint", t)),
                        el(pill("x".repeat(400), t)),
                        el(div().flex().child(link_action("y".repeat(400), t))),
                        el(tab("z".repeat(400), false, t)),
                    ],
                    t,
                ))
            }),
        ),
        (
            "bars",
            piece(|t, _, _| {
                el(div()
                    .flex()
                    .flex_col()
                    .child(bars(19, 20, BarsLook::Alert, &[], t))
                    .child(bars(21_000, 272_000, BarsLook::Calm, &[5, 9], t))
                    .child(bar_labels(
                        20,
                        &[(6, s("review")), (16, s("block"))],
                        false,
                        t,
                    )))
            }),
        ),
        (
            "violation_meter",
            piece(|t, _, _| {
                el(violation_meter(
                    "p(violation)",
                    "0.95",
                    19,
                    20,
                    &[(6, s("review")), (16, s("block"))],
                    t,
                ))
            }),
        ),
        (
            "feed",
            piece(move |t, width, _| {
                el(feed(
                    vec![
                        el(feed_rows(vec![
                            el(feed_row_of(
                                feed_icon(Icon::Down, t),
                                more_link("Earlier steps", t),
                                None,
                                t,
                            )),
                            el(feed_row(
                                feed_icon(Icon::Search, t),
                                "grep",
                                "\"retry_after|RetryPolicy\" \
                                 crates/heiko-ai/src",
                                true,
                                Some(el("5 matches")),
                                t,
                            )),
                            el(feed_card(false, hang(width), t)
                                .child(file_head(
                                    "crates/heiko-ai/src/retry.rs",
                                    Some(s("2 matches")),
                                    true,
                                    t,
                                ))
                                .child(match_line(
                                    5,
                                    "pub struct RetryPolicy {",
                                    std::slice::from_ref(&(11..22)),
                                    t,
                                ))
                                .child(diff_line(
                                    DiffKind::Added,
                                    "    let value = \
                                     headers.get(RETRY_AFTER)?.to_str().ok()?;",
                                    t,
                                ))
                                .child(diff_line(
                                    DiffKind::Removed,
                                    "    todo!()",
                                    t,
                                ))
                                .child(diff_line(DiffKind::Context, "}", t))
                                .child(output_line(
                                    "        FAIL [   0.031s] heiko-ai \
                                     ws::proto::continuation::tests::\
                                     survives_rotation",
                                    OutputLook::Bad,
                                    t,
                                ))
                                .child(output_line(
                                    "[1960 lines omitted]",
                                    OutputLook::Dim,
                                    t,
                                ))
                                .child(output_line(
                                    "     Summary [   4.400s] 52 tests run",
                                    OutputLook::Plain,
                                    t,
                                ))
                                .child(card_foot(
                                    vec![
                                        el(num("exit 100", t)),
                                        el(num("4.4 s", t)),
                                    ],
                                    vec![small("Copy", t)],
                                    false,
                                    t,
                                ))),
                            el(feed_row(
                                status_icon(State::Working, t),
                                "exec_command",
                                "cargo nextest run -p heiko-ai retry::",
                                true,
                                Some(small("Stop", t)),
                                t,
                            )),
                        ])),
                        el(feed_prose(
                            "`RetryPolicy::delay` only knows the attempt \
                             number. I'll pass the parsed header in.",
                            compact(width),
                            t,
                        )),
                    ],
                    t,
                ))
            }),
        ),
        (
            // A script's row, open to its calls (codemode, ADR 0075):
            // each an ordinary row in the card, one with a card of its
            // own, then the script in a well and the card's foot.
            "calls_card",
            piece(move |t, width, _| {
                let call = |glyph, tool, subject, receipt: &'static str| {
                    el(in_card(feed_row(
                        feed_icon(glyph, t),
                        tool,
                        subject,
                        true,
                        Some(el(receipt)),
                        t,
                    )))
                };
                el(feed(
                    vec![el(feed_rows(vec![
                        el(feed_row(
                            feed_icon(Icon::Braces, t),
                            "codemode",
                            "read ×2, ls, vcs_status, grep, exec_command",
                            true,
                            Some(el("1 of 6 failed")),
                            t,
                        )),
                        el(feed_card(false, hang(width), t)
                            .child(card_rows(vec![
                                call(
                                    Icon::File,
                                    "read",
                                    "crates/heiko-ai/src/a/very/long/path/\
                                     that/runs/past/a/phone/retry.rs",
                                    "1,204 lines",
                                ),
                                call(Icon::File, "read", "Cargo.toml", "3 lines"),
                                call(
                                    Icon::Folder,
                                    "ls",
                                    "docs",
                                    "2 folders · 1 file · 6.0 KB",
                                ),
                                call(Icon::Branch, "vcs_status", "", ""),
                                call(
                                    Icon::Search,
                                    "grep",
                                    "\"retry_after\" crates/heiko-ai/src",
                                    "5 matches",
                                ),
                                el(feed_card(false, hang(width), t).child(
                                    match_line(
                                        88,
                                        "    let hint = retry_after(&response);",
                                        std::slice::from_ref(&(15..26)),
                                        t,
                                    ),
                                )),
                                el(in_card(feed_row(
                                    status_icon(State::Failing, t),
                                    "exec_command",
                                    "cargo nextest run --release",
                                    true,
                                    Some(el("exit 100")),
                                    t,
                                ))),
                            ]))
                            .child(output_line(
                                "text(tools.read({path='README.md'}))",
                                OutputLook::Plain,
                                t,
                            ))
                            .child(card_foot(
                                vec![el(num("35 ms", t))],
                                vec![
                                    el(btn(
                                        "Show what it printed",
                                        BtnKind::Ghost,
                                        BtnSize::Small,
                                        t,
                                    )),
                                    el(btn(
                                        "Show the script",
                                        BtnKind::Ghost,
                                        BtnSize::Small,
                                        t,
                                    )),
                                ],
                                false,
                                t,
                            ))),
                    ]))],
                    t,
                ))
            }),
        ),
        (
            "feed_one_item_at_a_time",
            piece(move |t, width, _| {
                let hang = hang(width);
                // A chat drawn item by item: each in its own box, with
                // its own stretch of the turn's line.
                let on_line = |from_top, item: AnyElement| {
                    el(div()
                        .relative()
                        .w_full()
                        .child(feed_line(from_top, t))
                        .child(item))
                };
                el(div()
                    .flex()
                    .flex_col()
                    .child(on_line(
                        false,
                        el(feed_row_saying(
                            feed_icon(tool_icon("memory_read", None), t),
                            "memory",
                            div().child("Recalled 3 notes"),
                            Some(small("Details", t)),
                            t,
                        )),
                    ))
                    .child(on_line(
                        true,
                        el(feed_said(
                            div().child("The note says the hint wins."),
                            compact(width),
                            t,
                        )),
                    ))
                    .child(on_line(
                        true,
                        el(feed_under(hang).child(error_line(
                            "Conflicts in retry.rs: the next turn resolves \
                             them.",
                            t,
                        ))),
                    ))
                    .child(list_pane(t).child(item_row_of(
                        status_icon(State::Working, t),
                        "triage",
                        None,
                        div().child("Wakes at 09:00"),
                        ItemLook {
                            touch: compact(width),
                            ..ItemLook::default()
                        },
                        t,
                    ))))
            }),
        ),
        (
            "refusal_card",
            piece(|t, width, _| {
                el(refusal_card(
                    "+ let secs: u64 = \
                     header.to_str().unwrap().parse().unwrap();",
                    rule_link("Constitution, rule R2", t),
                    "Library code returns errors. No unwrap or expect \
                     outside tests.",
                    Some(el(violation_meter(
                        "p(violation)",
                        "0.95",
                        19,
                        20,
                        &[(6, s("review")), (16, s("block"))],
                        t,
                    ))),
                    hang(width),
                    compact(width),
                    t,
                ))
            }),
        ),
        (
            "ask_card",
            piece(|t, width, _| {
                let size = if compact(width) {
                    BtnSize::Touch
                } else {
                    BtnSize::Medium
                };
                el(ask_card(
                    "The hooks live in heiko-plugins. Work there as well as \
                     in heiko-agent?",
                    vec![
                        el(btn(
                            "Allow heiko-plugins",
                            BtnKind::Primary,
                            size,
                            t,
                        )),
                        el(btn("Keep to heiko-agent", BtnKind::Plain, size, t)),
                    ],
                    hang(width),
                    compact(width),
                    t,
                ))
            }),
        ),
        (
            "end_card",
            piece(|t, width, _| {
                el(div()
                    .flex()
                    .flex_col()
                    .child(end_card(
                        "Landed on main",
                        vec![
                            el(btn(
                                "Push",
                                BtnKind::Primary,
                                BtnSize::Medium,
                                t,
                            )),
                            el(btn(
                                "Compare",
                                BtnKind::Plain,
                                BtnSize::Medium,
                                t,
                            )),
                        ],
                        vec![s("feat(heiko-ai): cap backoff at 30 s, honor \
                                retry-after when present")],
                        false,
                        hang(width),
                        t,
                    ))
                    .child(end_card(
                        "1 change conflicts with main",
                        vec![el(btn(
                            "Resolve in this run",
                            BtnKind::Primary,
                            BtnSize::Medium,
                            t,
                        ))],
                        Vec::new(),
                        true,
                        hang(width),
                        t,
                    )))
            }),
        ),
        (
            "end_card_multi",
            piece(move |t, width, _| {
                el(end_card_multi(
                    "Ready to land on main",
                    vec![
                        el(btn(
                            "Land both",
                            BtnKind::Primary,
                            BtnSize::Medium,
                            t,
                        )),
                        el(btn("Compare", BtnKind::Plain, BtnSize::Medium, t)),
                    ],
                    vec![
                        end_repo_row(
                            "heiko-agent",
                            Some((3, 1)),
                            Some(small("Land", t)),
                            t,
                        ),
                        end_repo_row(
                            "heiko-plugins",
                            Some((12, 0)),
                            Some(small("Land", t)),
                            t,
                        ),
                    ],
                    hang(width),
                    t,
                ))
            }),
        ),
        (
            "you_message",
            piece(|t, _, _| {
                el(you_message(
                    "C",
                    "Document the Luau plugin hooks and manifest schema in \
                     docs/reference/.",
                    t,
                ))
            }),
        ),
        (
            "composer_shell",
            piece(|t, width, input| {
                let look = if compact(width) {
                    ComposerLook::Phone
                } else {
                    ComposerLook::Run
                };
                let shell = |look| {
                    composer_shell(
                        input.clone(),
                        with_sentence(
                            [
                                Phrase::Said(s("with")),
                                Phrase::Word(el(word("gpt-6.2-sol", t))),
                                Phrase::Word(el(word("auto", t))),
                            ],
                            t,
                        ),
                        vec![el(icon_box_button("attach", "@", t))],
                        vec![el(btn(
                            "Send",
                            BtnKind::Primary,
                            BtnSize::Base,
                            t,
                        ))],
                        look,
                        t,
                    )
                };
                el(div()
                    .flex()
                    .flex_col()
                    .child(shell(look))
                    .child(shell(ComposerLook::New)))
            }),
        ),
        (
            "board_column",
            piece(move |t, width, _| {
                let card = |action: Option<AnyElement>| {
                    el(issue_card(
                        "is-3f2a",
                        maker_mark(Maker::You(s("C")), t),
                        "P1",
                        "Honor Retry-After on 429 and 503",
                        vec![el(issue_run(
                            status_icon(State::Working, t),
                            "retry-after",
                        ))],
                        action,
                        t,
                    ))
                };
                el(board_columns(
                    vec![
                        el(board_column(
                            "Ready",
                            "3",
                            vec![card(Some(small("Start a run", t)))],
                            t,
                        )),
                        el(board_column(
                            "In progress",
                            "3",
                            vec![card(None), card(None)],
                            t,
                        )),
                        el(board_column(
                            "Done",
                            "0",
                            vec![el(empty_column(t))],
                            t,
                        )),
                    ],
                    compact(width),
                ))
            }),
        ),
        (
            "phone_top_bar",
            piece(|t, _, _| {
                el(div()
                    .flex()
                    .flex_col()
                    .child(phone_top_bar(
                        phone_project("H", "heiko-agent", t),
                        None,
                        vec![
                            el(touch_icon_button("search", Icon::Search, t)),
                            el(touch_icon_button("new", Icon::Plus, t)),
                        ],
                        t,
                    ))
                    .child(phone_top_bar(
                        phone_back("Issues", t),
                        Some(el(name_tag("is-3f2a", t))),
                        vec![el(touch_icon_button("details", Icon::Runs, t))],
                        t,
                    )))
            }),
        ),
        (
            "phone_tabs",
            piece(|t, _, _| {
                el(phone_tabs(
                    "tabs",
                    vec![
                        el(tab_with(
                            None,
                            "Waiting",
                            Some(el(badge("8", true, t))),
                            true,
                            true,
                            t,
                        )),
                        el(tab_with(None, "Done", None, false, true, t)),
                    ],
                    t,
                ))
            }),
        ),
        (
            "touch_row",
            piece(|t, _, _| {
                el(touch_row(
                    None,
                    "Repositories",
                    Some(el(badge("2", false, t))),
                    false,
                    t,
                ))
            }),
        ),
        (
            // The board's five columns, wider than a phone: the row
            // scrolls, and keeps the laws.
            "phone_tabs_scrolled",
            piece(|t, _, _| {
                let handle = gpui::ScrollHandle::new();
                el(phone_tabs_scrolled(
                    "columns",
                    ["Ready", "In progress", "In review", "Blocked", "Done"]
                        .into_iter()
                        .enumerate()
                        .map(|(n, column)| {
                            el(tab_with(
                                None,
                                column,
                                Some(el(badge(n.to_string(), false, t))),
                                n == 1,
                                true,
                                t,
                            ))
                        })
                        .collect(),
                    &handle,
                    t,
                ))
            }),
        ),
        (
            "phone_nav",
            piece(|t, _, _| {
                el(phone_nav(
                    vec![
                        el(phone_nav_item(
                            Icon::Note,
                            "Inbox",
                            true,
                            Some(el(badge("8", true, t))),
                            t,
                        )),
                        el(phone_nav_item(
                            Icon::Runs,
                            "Issues",
                            false,
                            None,
                            t,
                        )),
                        el(phone_nav_item(Icon::Goal, "Runs", false, None, t)),
                        el(phone_nav_item(Icon::Plus, "More", false, None, t)),
                    ],
                    t,
                ))
            }),
        ),
    ]
}

/// Law: every piece, drawn alone with the boards' content at each of
/// the four widths, has no control of zero size and none outside its
/// width.
#[test]
fn every_piece_keeps_the_layout_laws_at_every_width() {
    let mut harness = Harness::new();
    let mut failed = Vec::new();
    let mut probed = 0;
    for (name, piece) in pieces() {
        for width in WIDTHS {
            harness.show(piece.clone(), width);
            probed += harness.cx.update(|_, cx| probe::snapshot(cx)).len();
            let problems = harness.problems(width);
            if !problems.is_empty() {
                failed.push(format!(
                    "{name} at {width}:\n  {}",
                    problems.join("\n  ")
                ));
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
    // The laws were held by something: every piece's box, and the
    // controls inside the pieces that have them.
    assert!(probed > 4 * 100, "only {probed} boxes were drawn");
}

/// The components screens already call, in the new look, under the
/// same laws.
#[test]
fn the_restyled_components_keep_the_layout_laws_at_every_width() {
    let mut harness = Harness::new();
    let restyled = piece(|t, _, input| {
        el(div()
            .flex()
            .flex_col()
            .child(section_header("A section", Some(s("3 of 8")), t))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .child(button("Primary", ButtonKind::Primary, t))
                    .child(button("Secondary", ButtonKind::Secondary, t))
                    .child(button("Danger", ButtonKind::Danger, t))
                    .child(link_action("link action", t))
                    .child(link("link", t))
                    .child(segment("One", true, t)),
            )
            .child(card(t).child("A card"))
            .child(panel(3., t).child("A panel"))
            .child(band(t).child("A band"))
            .child(notice(
                Icon::Failed,
                "The run failed",
                t.red,
                heiko_ui_kit::theme::Type::SMALL,
                t,
            ))
            .child(field(input, false, t))
            .child(
                div()
                    .flex()
                    .child(switch(true, t))
                    .child(checkbox(true, false, t)),
            )
            .child(table(
                &[Align::Left, Align::Right],
                vec![el("Name"), el("Count")],
                vec![vec![el("retry.rs"), el("29")]],
                t,
            ))
            .child(code_block(Some("rust"), "fn main() {}", t))
            .child(numbered_code_block(None, "a\nb", Some(41), t))
            .child(marked_line(
                "pub struct RetryPolicy {",
                std::slice::from_ref(&(11..22)),
                t,
            ))
            .child(hints(&[("\u{21b5}", "open"), ("esc", "close")], t)))
    });
    harness.check_all("restyled", restyled);
}

// Bars.

/// Law: a row of bars never has more bars than `total` nor more than
/// [`BARS`]; never lights more than it has; lights one as soon as
/// anything is lit; and a total of zero has none.
#[hegel::test(test_cases = 500)]
fn bars_never_outnumber_their_total(tc: hegel::TestCase) {
    let total = tc.draw(gs::integers::<usize>());
    let lit = tc.draw(gs::integers::<usize>());
    let cells = bar_count(total);
    let shown = bars_lit(lit, total);
    assert!(cells <= total && cells <= BARS);
    assert!(shown <= cells);
    if total == 0 {
        assert_eq!((cells, shown), (0, 0));
    } else if lit == 0 {
        assert_eq!(shown, 0);
    } else {
        assert!(shown >= 1);
    }
    if lit >= total {
        assert_eq!(shown, cells);
    }
}

/// Law: bars draw for any counts, marks and labels (lit over total,
/// marks past the end, no bars at all), inside their width.
#[test]
fn bars_draw_for_any_counts_marks_and_labels() {
    let mut harness = Harness::new();
    hegel::hegel(|tc| {
        let total = tc.draw(gs::integers::<usize>());
        let lit = tc.draw(gs::integers::<usize>());
        let marks: Vec<usize> =
            tc.draw(gs::vecs(gs::integers::<usize>()).max_size(6));
        let labels: Vec<usize> =
            tc.draw(gs::vecs(gs::integers::<usize>()).max_size(4));
        let calm = tc.draw(gs::booleans());
        let width = WIDTHS[tc.draw(gs::integers::<usize>().max_value(3))];
        let drawn = piece(move |t, _, _| {
            let labels: Vec<(usize, SharedString)> = labels
                .iter()
                .map(|at| (*at, SharedString::from(format!("0.{at}"))))
                .collect();
            el(div()
                .flex()
                .flex_col()
                .child(bars(
                    lit,
                    total,
                    if calm {
                        BarsLook::Calm
                    } else {
                        BarsLook::Alert
                    },
                    &marks,
                    t,
                ))
                .child(bar_labels(total, &labels, calm, t)))
        });
        harness.check("bars", drawn, width);
    });
}

/// Pinned: no bars at all, and more lit than there are.
#[test]
fn bars_of_nothing_and_bars_overfull() {
    assert_eq!((bar_count(0), bars_lit(5, 0)), (0, 0));
    assert_eq!((bar_count(3), bars_lit(9, 3)), (3, 3));
    assert_eq!(bar_count(usize::MAX), BARS);
    assert_eq!(bars_lit(usize::MAX, usize::MAX), BARS);
    assert_eq!(bars_lit(1, usize::MAX), 1);
    // The context window on the boards: 21k of 272k lights 2 of 20.
    assert_eq!(bars_lit(21_000, 272_000), 2);
    let mut harness = Harness::new();
    harness.check_all(
        "bars of nothing",
        piece(|t, _, _| {
            el(div()
                .flex()
                .flex_col()
                .child(bars(0, 0, BarsLook::Alert, &[0, 7], t))
                .child(bar_labels(0, &[(0, s("review"))], false, t))
                .child(bars(9, 3, BarsLook::Calm, &[2, 3, usize::MAX], t)))
        }),
    );
}

/// Pinned: a row of bars tells the probe how many bars it drew, and a
/// row of none tells it nothing.
#[test]
fn bars_tell_the_probe_how_many_they_drew() {
    let mut harness = Harness::new();
    harness.show(
        piece(|t, _, _| {
            el(div()
                .flex()
                .flex_col()
                .child(bars(0, 0, BarsLook::Alert, &[], t))
                .child(bars(1, 3, BarsLook::Calm, &[], t))
                .child(bars(7, 400, BarsLook::Alert, &[9], t)))
        }),
        390.,
    );
    let drawn: Vec<String> = harness
        .cx
        .update(|_, cx| probe::snapshot(cx))
        .into_iter()
        .filter(|el| el.kind == "bars")
        .map(|el| el.text)
        .collect();
    assert_eq!(drawn, ["3", BARS.to_string().as_str()]);
}

/// Pinned: a board fits its columns side by side from 190 px each, the
/// gaps between them and the room around them; one of no columns is
/// held to one.
#[test]
fn a_board_fits_from_the_width_of_its_columns() {
    assert!(board_fits(1, 230.) && !board_fits(1, 229.));
    assert!(board_fits(5, 1038.) && !board_fits(5, 1037.));
    assert_eq!(board_fits(0, 229.), board_fits(1, 229.));
}

// Rows with any text.

/// Text a run can put in a row: empty, long, and not Latin.
fn any_text(tc: &hegel::TestCase) -> String {
    match tc.draw(gs::integers::<u8>().max_value(5)) {
        0 => String::new(),
        1 => tc.draw(gs::text().max_size(40)),
        2 => "long-without-a-break-".repeat(
            tc.draw(gs::integers::<usize>().min_value(1).max_value(30)),
        ),
        3 => "a long line of words that goes on ".repeat(
            tc.draw(gs::integers::<usize>().min_value(1).max_value(20)),
        ),
        4 => tc.draw(
            gs::text()
                .alphabet("並行日本語عربىעבריתЖ🙂 \n\t")
                .max_size(60),
        ),
        _ => tc.draw(gs::text().max_size(400)),
    }
}

fn rows_of(name: String, line: String, time: String, touch: bool) -> Piece {
    piece(move |t, _, _| {
        el(div()
            .flex()
            .flex_col()
            .child(item_row(
                status_icon(State::Asks, t),
                name.clone(),
                (!time.is_empty()).then(|| time.clone().into()),
                line.clone(),
                ItemLook {
                    touch,
                    ..ItemLook::default()
                },
                t,
            ))
            .child(feed_row(
                feed_icon(Icon::File, t),
                name.clone(),
                line.clone(),
                true,
                Some(el(SharedString::from(time.clone()))),
                t,
            ))
            .child(feed_row(
                status_icon(State::Working, t),
                name.clone(),
                line.clone(),
                false,
                None,
                t,
            )))
    })
}

/// Law: an item of the inbox and a row of the feed stay inside their
/// width whatever a run named them and whatever its line says.
#[test]
fn rows_hold_any_text_inside_their_width() {
    let mut harness = Harness::new();
    hegel::hegel(|tc| {
        let name = any_text(&tc);
        let line = any_text(&tc);
        let time = tc.draw(gs::text().max_size(8));
        let width = WIDTHS[tc.draw(gs::integers::<usize>().max_value(3))];
        harness.check("rows", rows_of(name, line, time, compact(width)), width);
    });
}

/// Pinned: the empty row, and the row that is all one long word.
#[test]
fn rows_hold_nothing_and_one_endless_word() {
    let mut harness = Harness::new();
    for touch in [false, true] {
        harness.check_all(
            "empty row",
            rows_of(String::new(), String::new(), String::new(), touch),
        );
        harness.check_all(
            "endless row",
            rows_of(
                "x".repeat(900),
                "crates/".repeat(300),
                "23:59:59".into(),
                touch,
            ),
        );
        harness.check_all(
            "row that is not Latin",
            rows_of(
                "並行並行並行並行並行並行並行並行並行並行並行並行並行".into(),
                "هذا سطر طويل جدا من النص العربي الذي لا ينتهي ابدا \
                 עברית 🙂🙂🙂"
                    .into(),
                "昨日".into(),
                touch,
            ),
        );
    }
}

// A matched line with any ranges.

fn matched(text: String, ranges: Vec<Range<usize>>) -> Piece {
    piece(move |t, _, _| {
        el(feed_card(false, Hang::Flush, t)
            .child(match_line(7, &text, &ranges, t))
            .child(marked_line(&text, &ranges, t)))
    })
}

/// Law: a matched line draws for any byte ranges: past the end,
/// backwards, overlapping, and cutting a character in two.
#[test]
fn a_matched_line_takes_any_ranges() {
    let mut harness = Harness::new();
    hegel::hegel(|tc| {
        let text = tc.draw(gs::text().alphabet("ab 並é🙂\t{}").max_size(40));
        let reach = text.len() + 8;
        let count = tc.draw(gs::integers::<usize>().max_value(6));
        let ranges: Vec<Range<usize>> = (0..count)
            .map(|_| {
                let start = tc.draw(gs::integers::<usize>().max_value(reach));
                let end = tc.draw(gs::integers::<usize>().max_value(reach));
                start..end
            })
            .collect();
        let width = WIDTHS[tc.draw(gs::integers::<usize>().max_value(3))];
        harness.check("matched line", matched(text, ranges), width);
    });
}

/// Pinned: ranges that cut `並` (3 bytes) and `🙂` (4 bytes), run past
/// the end, overlap, are empty, and run backwards.
#[test]
fn a_matched_line_takes_ranges_off_the_characters() {
    let mut harness = Harness::new();
    let text = "a並b🙂c";
    let ranges = vec![
        2..3,
        1..2,
        6..8,
        0..usize::MAX,
        4..4,
        Range { start: 9, end: 1 },
        usize::MAX..usize::MAX,
        3..7,
        2..9,
    ];
    harness.check_all("cut ranges", matched(text.into(), ranges));
    harness.check_all(
        "no text",
        matched(String::new(), vec![0..5, Range { start: 3, end: 1 }]),
    );
}

// A table with ragged rows.

fn ragged(head: usize, rows: Vec<usize>, aligned: usize) -> Piece {
    piece(move |t, _, _| {
        let cells = |count: usize, what: &'static str| -> Vec<AnyElement> {
            (0..count).map(|n| el(format!("{what} {n}"))).collect()
        };
        let align: Vec<Align> = [Align::Left, Align::Center, Align::Right]
            .into_iter()
            .cycle()
            .take(aligned)
            .collect();
        el(table(
            &align,
            cells(head, "head"),
            rows.iter().map(|count| cells(*count, "cell")).collect(),
            t,
        ))
    })
}

/// Law: a table draws whatever its rows hold: more cells than the
/// head, fewer, none, and with fewer alignments than columns.
#[test]
fn a_table_takes_ragged_rows() {
    let mut harness = Harness::new();
    hegel::hegel(|tc| {
        let head = tc.draw(gs::integers::<usize>().max_value(6));
        let rows: Vec<usize> =
            tc.draw(gs::vecs(gs::integers::<usize>().max_value(8)).max_size(5));
        let aligned = tc.draw(gs::integers::<usize>().max_value(8));
        let width = WIDTHS[tc.draw(gs::integers::<usize>().max_value(3))];
        harness.check("ragged table", ragged(head, rows, aligned), width);
    });
}

/// Pinned: no head, an empty row among full ones, and a row twice as
/// wide as the head.
#[test]
fn a_table_takes_no_head_an_empty_row_and_a_wide_one() {
    let mut harness = Harness::new();
    harness.check_all("no head", ragged(0, vec![2, 0, 3], 0));
    harness.check_all("wide row", ragged(3, vec![6, 1, 0, 3], 2));
    harness.check_all("nothing", ragged(0, Vec::new(), 0));
}

// The harness itself.

/// The laws can fail: a word that may not shrink runs out of a phone's
/// width, and a control with nothing in it has no size.
#[test]
fn the_harness_sees_an_overflow_and_a_zero_size() {
    let mut harness = Harness::new();
    harness.show(
        piece(|t, _, _| {
            el(div().flex().child(btn(
                "x".repeat(400),
                BtnKind::Plain,
                BtnSize::Base,
                t,
            )))
        }),
        320.,
    );
    let problems = harness.problems(320.);
    assert!(
        problems.iter().any(|problem| problem.contains("overflows")),
        "{problems:?}"
    );
    harness.show(
        piece(|_, _, _| {
            el(probe::attach(div().child(div()), "empty", "button", ""))
        }),
        320.,
    );
    let problems = harness.problems(320.);
    assert!(
        problems.iter().any(|problem| problem.contains("zero size")),
        "{problems:?}"
    );
}

/// Five tabs with their counts, as the phone's board has them: more
/// than a phone is wide.
fn five_tabs(t: &Theme) -> AnyElement {
    let tab = |label: &'static str, count: &'static str, on: bool| {
        el(tab_with(
            None,
            label,
            Some(el(badge(count, false, t))),
            on,
            true,
            t,
        ))
    };
    el(phone_tabs(
        "columns",
        vec![
            tab("Ready", "3", false),
            tab("In progress", "3", true),
            tab("In review", "2", false),
            tab("Blocked", "1", false),
            tab("Done", "0", false),
        ],
        t,
    ))
}

/// The phone's tabs are one row that scrolls sideways (`.ptabs`): five
/// of them stand on one line, at their own widths, with the last ones
/// past a phone's side, and the layout laws hold, since the row that
/// scrolls stays inside the width.
#[test]
fn tabs_wider_than_a_phone_scroll_sideways_in_one_row() {
    let mut harness = Harness::new();
    for width in [320., 390.] {
        harness.show(piece(|t, _, _| five_tabs(t)), width);
        let problems = harness.problems(width);
        assert!(problems.is_empty(), "at {width}: {problems:?}");
        let elements = harness.cx.update(|_, cx| probe::snapshot(cx));
        let tabs: Vec<_> =
            elements.iter().filter(|el| el.kind == "tab").collect();
        assert_eq!(tabs.len(), 5, "at {width}");
        // One row: every tab starts at the same height, each after the
        // one before it.
        for pair in tabs.windows(2) {
            assert_eq!(
                pair[0].bounds.top(),
                pair[1].bounds.top(),
                "{:?} and {:?} are not on one row at {width}",
                pair[0].text,
                pair[1].text
            );
            assert!(
                pair[1].bounds.left() >= pair[0].bounds.right(),
                "{:?} overlaps {:?} at {width}",
                pair[1].text,
                pair[0].text
            );
        }
        // The row is wider than the phone, so its end is scrolled to.
        let end: f32 = tabs[4].bounds.right().into();
        assert!(end > width, "the tabs fit in {width}: nothing to scroll");
        // The scroller itself is as wide as the phone, no wider.
        let scroller = elements
            .iter()
            .find(|el| el.kind == probe::SCROLLER)
            .expect("the tabs' row is a scroller");
        let right: f32 = scroller.bounds.right().into();
        assert!(right <= width + 1., "the scroller ends at {right}");
        assert!(!probe::runs_out(scroller, &elements, width));
    }
}

/// A probed element at `x`, `y`, `w` wide and 20 tall.
fn probed_at(
    kind: &'static str,
    x: f32,
    y: f32,
    w: f32,
) -> probe::ProbedElement {
    probe::ProbedElement {
        id: kind.to_owned(),
        kind,
        text: String::new(),
        bounds: gpui::Bounds {
            origin: gpui::point(px(x), px(y)),
            size: size(px(w), px(20.)),
        },
    }
}

/// The law of sideways scrollers: what is between a scroller's top and
/// bottom may be past the screen's side; what is above or under it may
/// not; and the scroller itself may not.
#[test]
fn only_what_is_inside_a_sideways_scroller_may_run_out() {
    let scroller = probed_at(probe::SCROLLER, 0., 100., 390.);
    let inside = probed_at("tab", 380., 100., 80.);
    let scrolled_away = probed_at("tab", -60., 100., 50.);
    let under = probed_at("button", 380., 130., 80.);
    let above = probed_at("button", 380., 70., 80.);
    let all = vec![
        scroller.clone(),
        inside.clone(),
        scrolled_away.clone(),
        under.clone(),
        above.clone(),
    ];
    assert!(!probe::runs_out(&inside, &all, 390.));
    assert!(!probe::runs_out(&scrolled_away, &all, 390.));
    assert!(probe::runs_out(&under, &all, 390.));
    assert!(probe::runs_out(&above, &all, 390.));
    assert!(!probe::runs_out(&scroller, &all, 390.));
    // With no scroller, the same tab runs out.
    assert!(probe::runs_out(
        &inside,
        std::slice::from_ref(&inside),
        390.
    ));
    // A scroller wider than the screen runs out itself, and excuses
    // itself of nothing.
    let wide = probed_at(probe::SCROLLER, 0., 100., 500.);
    assert!(probe::runs_out(&wide, std::slice::from_ref(&wide), 390.));
}

/// The harness still sees an overflow beside a scroller: a word that
/// may not shrink under a row of tabs runs out, and is reported.
#[test]
fn the_harness_sees_an_overflow_under_a_scroller() {
    let mut harness = Harness::new();
    harness.show(
        piece(|t, _, _| {
            el(div().flex().flex_col().child(five_tabs(t)).child(
                div().flex().child(btn(
                    "x".repeat(400),
                    BtnKind::Plain,
                    BtnSize::Base,
                    t,
                )),
            ))
        }),
        320.,
    );
    let problems = harness.problems(320.);
    assert_eq!(
        problems
            .iter()
            .filter(|problem| problem.contains("overflows"))
            .count(),
        1,
        "{problems:?}"
    );
    assert!(problems[0].starts_with("button"), "{problems:?}");
}

/// The icon of a tool's row comes from its name first, then from what
/// the tool does; a tool nothing is known of has the plain spark.
#[test]
fn a_tools_icon_is_its_names_or_its_kinds() {
    use heiko_ui_kit::theme::ToolKind;
    assert_eq!(tool_icon("memory_read", None), Icon::Note);
    assert_eq!(tool_icon("read", None), Icon::File);
    assert_eq!(tool_icon("ls", None), Icon::Folder);
    assert_eq!(tool_icon("grep", None), Icon::Search);
    assert_eq!(tool_icon("edit", None), Icon::Pencil);
    assert_eq!(tool_icon("write", None), Icon::Pencil);
    assert_eq!(tool_icon("exec_command", None), Icon::Terminal);
    assert_eq!(tool_icon("vcs_status", None), Icon::Branch);
    // A script that calls tools is braces, not a command.
    assert_eq!(tool_icon("codemode", None), Icon::Braces);
    // A plugin's tool, by its kind.
    assert_eq!(
        tool_icon("issue_create", Some(ToolKind::Change)),
        Icon::Pencil
    );
    assert_eq!(tool_icon("recall", Some(ToolKind::Search)), Icon::Search);
    assert_eq!(tool_icon("fetch", Some(ToolKind::Reach)), Icon::External);
    assert_eq!(tool_icon("unknown", None), Icon::Spark);
}

/// A table's row whose left cell is a column of words that may shrink
/// to nothing (a plugin's `stack` of `toned` lines), beside a cell of
/// words that may not.
fn shrinking_cell(words: String) -> Piece {
    piece(move |t, _, _| {
        let column = div().flex().flex_col().max_w_full().child(probe::attach(
            div().min_w(gpui::px(0.)).child(words.clone()),
            "cell-words",
            "text",
            "cell-words",
        ));
        el(table_row(
            vec![
                el(div().whitespace_nowrap().child("a name")),
                el(column),
                el("4 files"),
            ],
            &[],
            &[1., 3., 1.],
            t,
        ))
    })
}

/// Law: words in a left cell's column are as wide as their share of the
/// row, whatever they say: they wrap at the cell's edge and never fold
/// into a column of single letters.
#[test]
fn a_left_cell_holds_its_words_at_its_width() {
    let mut harness = Harness::new();
    hegel::hegel(|tc| {
        let words = any_text(&tc);
        let width =
            WIDTHS[tc.draw(gs::integers::<usize>().min_value(2).max_value(3))];
        harness.show(shrinking_cell(words.clone()), width);
        let elements = harness.cx.update(|_, cx| probe::snapshot(cx));
        let cell = elements
            .iter()
            .find(|el| el.id == "cell-words")
            .expect("the words are drawn");
        let w: f32 = cell.bounds.size.width.into();
        // Three fifths of the row, less the cells' padding.
        assert!(w >= width * 0.6 - 64., "{w:.1} of {width} for {words:?}");
    });
}

/// Pinned: the agents' and skills' tables drew a plugin's description
/// one letter a line, its cell folded to nothing.
#[test]
fn a_long_description_in_a_left_cell_does_not_fold() {
    let mut harness = Harness::new();
    harness.show(
        shrinking_cell(
            "Load before writing code that crosses a function boundary."
                .to_owned(),
        ),
        1440.,
    );
    let elements = harness.cx.update(|_, cx| probe::snapshot(cx));
    let cell = elements
        .iter()
        .find(|el| el.id == "cell-words")
        .expect("the words are drawn");
    let w: f32 = cell.bounds.size.width.into();
    assert!(w > 600., "{w:.1}");
}

/// A phone's row of tabs brings a tab into view (`reveal`): for any row
/// and any tab on it, the row ends scrolled within its range; the tab
/// and the room beside it are in view when they fit, and the row shows
/// the tab's start when they do not; a tab already in view moves
/// nothing, any other moves the row only as far as it must; and once
/// in view, it stays.
#[hegel::test(test_cases = 1000)]
fn a_tab_brought_into_view_moves_the_row_as_little_as_it_must(
    tc: hegel::TestCase,
) {
    use heiko_ui_kit::pieces::reveal;
    let int = |tc: &hegel::TestCase, min: u32, max: u32| {
        tc.draw(gs::integers::<u32>().min_value(min).max_value(max)) as f32
    };
    let view = int(&tc, 40, 600);
    let max = int(&tc, 0, 2000);
    let room = int(&tc, 0, 16);
    // The tab and its room are on the row: from 0 to `max + view`.
    let start =
        int(&tc, room as u32, (max + view - room - 1.).max(room) as u32);
    let end = start + int(&tc, 1, (max + view - room - start).max(1.) as u32);
    let offset = int(&tc, 0, max as u32);
    let scrolled = reveal(offset, view, start, end, room, max);
    assert!((0. ..=max).contains(&scrolled), "{scrolled} of {max}");
    let (from, to) = (start - room, end + room);
    if to - from <= view {
        assert!(
            from >= scrolled && to <= scrolled + view,
            "{from}..{to} out of {scrolled}+{view}"
        );
    } else {
        assert_eq!(scrolled, from.min(max));
    }
    let shown = from >= offset && to <= offset + view;
    if shown {
        assert_eq!(scrolled, offset);
    } else if scrolled < offset {
        assert_eq!(scrolled, from);
    } else if scrolled > offset {
        assert!(scrolled == to - view || scrolled == from, "{scrolled}");
    }
    assert_eq!(reveal(scrolled, view, start, end, room, max), scrolled);
}

/// Pinned: the phone board's Done tab, half past the row's right edge
/// at 390 px, scrolls in with the row's 12 px beside it; Ready, back at
/// the start, scrolls the row home.
#[test]
fn the_board_scrolls_a_column_into_view() {
    use heiko_ui_kit::pieces::reveal;
    // Five tabs, 12 px in, 4 px apart: the row is 520 px, 390 shown.
    let done = (436., 508.);
    assert_eq!(reveal(0., 390., done.0, done.1, 12., 130.), 130.);
    assert_eq!(reveal(130., 390., 12., 90., 12., 130.), 0.);
    // Blocked, in view once the row is scrolled, stays put.
    assert_eq!(reveal(130., 390., 340., 432., 12., 130.), 130.);
}
