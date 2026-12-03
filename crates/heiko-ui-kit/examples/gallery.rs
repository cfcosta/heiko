//! Every piece of the kit, drawn with the sample content of the boards
//! of ADR 0075 (`docs/design/0075/`), so the two can be compared by eye:
//!
//! ```sh
//! cargo run --release -p heiko-ui-kit --example gallery -- --scene issue
//! scripts/design-compare.sh --gallery 900 issue
//! ```
//!
//! - `--frame <w>x<h>`: the size it lays out at (1440x900).
//! - `--scene <name>`: one board's scene alone, at the frame's size. A
//!   scene is named as its board is: `issue`, `tool-states`,
//!   `inbox-ask`, `inbox-land`, `inbox-done`, `new-run`, `issues-board`,
//!   `issues-list`, `repositories`, `constitution`, `memory`, `mcp`,
//!   `phone-inbox`, `phone-ask`, `phone-issue`, `phone-board`; `kit` is
//!   the components that screens already call. With no scene, every
//!   scene is drawn, one under the other.

use gpui::{
    AnyElement,
    App,
    Bounds,
    Context,
    Div,
    Entity,
    SharedString,
    Window,
    WindowBounds,
    WindowOptions,
    div,
    prelude::*,
    px,
    size,
};
use heiko_ui_kit::{
    assets::{Assets, Icon, State},
    components::*,
    input::TextInput,
    markdown::Align,
    theme::{
        Design as _,
        IconSize,
        SANS,
        Theme,
        Tone,
        Type,
        sp,
        theme,
        weight,
    },
};

const SCENES: [&str; 17] = [
    "issue",
    "tool-states",
    "inbox-ask",
    "inbox-land",
    "inbox-done",
    "new-run",
    "issues-board",
    "issues-list",
    "repositories",
    "constitution",
    "memory",
    "mcp",
    "phone-inbox",
    "phone-ask",
    "phone-issue",
    "phone-board",
    "kit",
];

struct Gallery {
    frame: (f32, f32),
    scene: Option<String>,
    steer: Entity<TextInput>,
    answer: Entity<TextInput>,
    change: Entity<TextInput>,
    ask: Entity<TextInput>,
    search: Entity<TextInput>,
    field: Entity<TextInput>,
}

fn s(text: &'static str) -> SharedString {
    SharedString::new_static(text)
}

fn el(element: impl IntoElement) -> AnyElement {
    element.into_any_element()
}

/// A line icon in the color of the text around it.
fn glyph(glyph: Icon, t: &Theme) -> AnyElement {
    el(icon(glyph, IconSize::BASE, t.text_soft))
}

fn st(state: State, t: &Theme) -> AnyElement {
    el(status_icon(state, t))
}

/// A feed row with a line icon.
fn step(
    glyph: Icon,
    tool: &'static str,
    subject: &'static str,
    path: bool,
    receipt: Option<AnyElement>,
    t: &Theme,
) -> AnyElement {
    el(feed_row(
        feed_icon(glyph, t),
        tool,
        subject,
        path,
        receipt,
        t,
    ))
}

/// A feed row with a status icon.
fn state_step(
    state: State,
    tool: &'static str,
    subject: &'static str,
    path: bool,
    receipt: Option<AnyElement>,
    t: &Theme,
) -> AnyElement {
    el(feed_row(
        status_icon(state, t),
        tool,
        subject,
        path,
        receipt,
        t,
    ))
}

/// A receipt that ends with the chevron of an open call.
fn open_receipt(parts: Vec<AnyElement>, t: &Theme) -> Option<AnyElement> {
    Some(el(div()
        .flex()
        .items_center()
        .gap(sp(2.5))
        .children(parts)
        .child(icon(Icon::Up, IconSize::BASE, t.dim))))
}

fn earlier(t: &Theme) -> AnyElement {
    el(feed_row_of(
        feed_icon(Icon::Down, t),
        more_link("Earlier steps", t),
        None,
        t,
    ))
}

impl Gallery {
    fn new(
        frame: (f32, f32),
        scene: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut input = |placeholder: &'static str| {
            cx.new(|cx| TextInput::new(placeholder, cx).multiline())
        };
        Self {
            frame,
            scene,
            steer: input("Steer the run"),
            answer: input("Or answer in your own words"),
            change: input("Ask for a change before landing"),
            ask: input("Add jitter on top of the Retry-After hint"),
            search: cx.new(|cx| TextInput::new("Search notes", cx)),
            field: cx.new(|cx| TextInput::new("A field", cx)),
        }
    }

    // The sidebar, as every desktop board draws it.

    fn sidebar(&self, menu: bool, t: &Theme) -> Div {
        let run = |state: State, name: &'static str, on: bool| {
            el(side_row(Some(st(state, t)), name, None, on, t))
        };
        let plain = |name: &'static str, count: Option<&'static str>| {
            el(side_row(
                None,
                name,
                count.map(|count| el(badge(count, false, t))),
                false,
                t,
            ))
        };
        let other = |letters: &'static str| {
            el(project_square(letters, SquareLook::Dim, t))
        };
        sidebar(t)
            .h_full()
            .child(brand(t))
            .child(project_switcher(
                "H",
                "heiko-agent",
                vec![
                    other("D"),
                    other("Ho"),
                    el(project_square(
                        icon(Icon::Plus, IconSize(10.), t.text_soft),
                        SquareLook::Dim,
                        t,
                    )),
                ],
                t,
            ))
            .child(side_row(
                Some(glyph(Icon::Plus, t)),
                "New run",
                Some(el(kbd("ctrl n", t))),
                false,
                t,
            ))
            .child(side_row(
                Some(glyph(Icon::Search, t)),
                "Search",
                Some(el(kbd("ctrl k", t))),
                false,
                t,
            ))
            .child(side_row(
                None,
                "Inbox",
                Some(el(badge("8", true, t))),
                false,
                t,
            ))
            .child(side_section("Runs", t))
            .child(run(State::Working, "retry-after", true))
            .child(side_tree(
                vec![
                    run(State::ReadyToLand, "rotation-jitter", false),
                    run(State::Idle, "backoff, fork", false),
                    run(State::Asks, "plugin-docs", false),
                    run(State::ReadyToLand, "mutants-triage", false),
                    run(State::Failing, "lane-audit", false),
                ],
                t,
            ))
            .child(
                side_row(None, "1 older run", None, false, t)
                    .typeset(Type::CAPTION)
                    .font_weight(weight::REGULAR)
                    .text_color(t.dim),
            )
            .child(side_section("Project", t))
            .child(plain("Repositories", Some("2")))
            .child(plain("Issues", Some("3")))
            .child(plain("Suggestions", Some("2")))
            .child(plain("Constitution", None))
            .child(plain("Memory", Some("8")))
            .child(plain("MCP servers", None))
            .child(
                side_foot()
                    .child(plain("Plugins", None))
                    .child(plain("History", None))
                    .child(plain("Phones", None))
                    .child(plain("Models and accounts", None)),
            )
            .when(menu, |side| {
                side.child(gpui::deferred(
                    div().absolute().left(px(10.)).top(px(84.)).child(
                        switcher_menu(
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
                                el(menu_row(
                                    Some(other("D")),
                                    "docbert",
                                    Some(el(badge("2", true, t))),
                                    false,
                                    t,
                                )),
                                el(menu_row(
                                    Some(other("Ho")),
                                    "homelab",
                                    None,
                                    false,
                                    t,
                                )),
                                el(menu_rule(t)),
                                el(menu_row(
                                    Some(glyph(Icon::Plus, t)),
                                    "New project",
                                    None,
                                    false,
                                    t,
                                )),
                            ],
                            t,
                        ),
                    ),
                ))
            })
    }

    /// The window: the sidebar, and the content panel beside it.
    fn shell(&self, menu: bool, main: Div, t: &Theme) -> AnyElement {
        el(div()
            .flex()
            .size_full()
            .bg(t.panel)
            .typeset(Type::BASE)
            .text_color(t.text_soft)
            .child(self.sidebar(menu, t))
            .child(main))
    }

    fn composer(
        &self,
        input: &Entity<TextInput>,
        look: ComposerLook,
        t: &Theme,
    ) -> Div {
        let phone = look == ComposerLook::Phone;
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
            if phone {
                Vec::new()
            } else {
                vec![
                    el(icon_box_button("attach", "@", t)),
                    el(icon_box_button("command", "/", t)),
                ]
            },
            vec![el(btn_with(
                None,
                "Send",
                (!phone).then(|| el(kbd_on("\u{21b5}", t))),
                BtnKind::Primary,
                BtnSize::Base,
                t,
            ))],
            look,
            t,
        )
    }

    // An issue open on its newest run.

    fn issue_bar(&self, t: &Theme) -> Div {
        top_bar(t)
            .child(crumbs(
                None,
                &[s("heiko-agent"), s("Issues"), s("is-3f2a")],
                t,
            ))
            .child(bar_actions(vec![
                el(btn("Fork", BtnKind::Ghost, BtnSize::Base, t)),
                el(btn("Cancel the run", BtnKind::Ghost, BtnSize::Base, t)),
                el(btn_with(
                    Some(el(icon(Icon::Plus, IconSize::BASE, t.text))),
                    "New run on this issue",
                    None,
                    BtnKind::Plain,
                    BtnSize::Base,
                    t,
                )),
            ]))
    }

    fn issue_head(&self, compact: bool, t: &Theme) -> Vec<AnyElement> {
        vec![
            el(title_block(
                (!compact).then(|| s("is-3f2a")),
                "Honor Retry-After on 429 and 503",
                (!compact).then(|| {
                    s("Servers send Retry-After on 429 and 503, and the \
                       retry loop ignores it. The hint should win over our \
                       own backoff, capped at max_delay.")
                }),
                compact,
                t,
            )),
            el(run_tabs(
                vec![
                    el(tab_with(
                        Some(st(State::Working, t)),
                        "retry-after",
                        None,
                        true,
                        compact,
                        t,
                    )),
                    el(tab_with(
                        Some(st(State::Idle, t)),
                        "backoff, fork",
                        None,
                        false,
                        compact,
                        t,
                    )),
                ],
                t,
            )),
        ]
    }

    fn refusal(&self, hang: Hang, stacked: bool, t: &Theme) -> AnyElement {
        el(refusal_card(
            "+ let secs: u64 = header.to_str().unwrap().parse().unwrap();",
            rule_link("Constitution, rule R2", t),
            "Library code returns errors. No unwrap or expect outside tests.",
            Some(el(violation_meter(
                "p(violation)",
                "0.95",
                19,
                20,
                &[(6, s("review")), (16, s("block"))],
                t,
            ))),
            hang,
            stacked,
            t,
        ))
    }

    fn issue_props(&self, t: &Theme) -> Div {
        prop_panel(
            vec![
                el(prop_group(
                    None,
                    vec![
                        el(prop_row("Column", pill("In progress", t), t)),
                        el(prop_row("Priority", mono_pill("P1", t), t)),
                        el(prop_row(
                            "Created by",
                            div()
                                .flex()
                                .items_center()
                                .gap(sp(1.75))
                                .child(avatar("C", t))
                                .child("You"),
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
                el(prop_group(
                    Some(s("This run")),
                    vec![
                        el(prop_row("Turn", "3 of 20", t)),
                        el(prop_row("Model", pill("gpt-6.2-sol", t), t)),
                        el(prop_row("Mode", pill("auto", t), t)),
                        el(div()
                            .flex()
                            .flex_col()
                            .gap(sp(2.))
                            .mt(sp(2.))
                            .child(text(
                                "21k of 272k tokens",
                                Type::CONTROL,
                                t.text,
                            ))
                            .child(bars(
                                21_000,
                                272_000,
                                BarsLook::Calm,
                                &[],
                                t,
                            ))),
                    ],
                    t,
                )),
            ],
            t,
        )
    }

    fn issue_page(&self, feed_children: Vec<AnyElement>, t: &Theme) -> Div {
        content_panel(t).child(self.issue_bar(t)).child(
            div()
                .flex()
                .flex_1()
                .min_h(px(0.))
                .child(
                    thread(false).flex_grow(999.).flex_basis(px(520.)).child(
                        thread_column()
                            .children(self.issue_head(false, t))
                            .child(feed(feed_children, t))
                            .child(div().flex_1())
                            .child(self.composer(
                                &self.steer,
                                ComposerLook::Run,
                                t,
                            )),
                    ),
                )
                .child(self.issue_props(t)),
        )
    }

    fn issue(&self, t: &Theme) -> AnyElement {
        let hit = |number, text: &'static str, word: &'static str| {
            let at = text.find(word).unwrap_or(0);
            el(match_line(
                number,
                text,
                std::slice::from_ref(&(at..at + word.len())),
                t,
            ))
        };
        let children = vec![
            el(feed_rows(vec![
                step(Icon::Note, "memory", "Recalled 3 notes", false, None, t),
                step(
                    Icon::Spark,
                    "reasoning",
                    "Reasoned for 1 s",
                    false,
                    Some(el("11 words")),
                    t,
                ),
                step(
                    Icon::File,
                    "memory_read",
                    "retry-policy-honors-server-hints",
                    true,
                    Some(el("7 lines")),
                    t,
                ),
            ])),
            el(feed_prose(
                "The note says we already decided `retry-after` should win \
                 over our own backoff, capped at `max_delay`, and that the \
                 header can be seconds or an HTTP date. I'll find where the \
                 loop reads it.",
                false,
                t,
            )),
            el(feed_rows(vec![
                step(Icon::Folder, "ls", "crates/heiko-ai/src", true, None, t),
                step(
                    Icon::Search,
                    "grep",
                    "\"retry_after|RetryPolicy\" crates/heiko-ai/src",
                    true,
                    open_receipt(vec![el("5 matches")], t),
                    t,
                ),
                el(feed_card(false, Hang::Feed, t)
                    .child(file_head(
                        "crates/heiko-ai/src/retry.rs",
                        None,
                        true,
                        t,
                    ))
                    .child(hit(5, "pub struct RetryPolicy {", "RetryPolicy"))
                    .child(hit(12, "impl RetryPolicy {", "RetryPolicy"))
                    .child(file_head(
                        "crates/heiko-ai/src/client.rs",
                        None,
                        false,
                        t,
                    ))
                    .child(hit(
                        88,
                        "    let hint = retry_after(&response);",
                        "retry_after",
                    ))
                    .child(hit(91, "    policy: &RetryPolicy,", "RetryPolicy"))
                    .child(hit(104, "    retry_after: hint,", "retry_after"))),
                step(
                    Icon::File,
                    "read",
                    "crates/heiko-ai/src/retry.rs",
                    true,
                    Some(el("29 lines")),
                    t,
                ),
            ])),
            el(feed_prose(
                "`RetryPolicy::delay` only knows the attempt number. I'll \
                 pass the parsed header in and take the smaller of it and \
                 `max_delay`.",
                false,
                t,
            )),
            el(feed_rows(vec![
                state_step(
                    State::Failing,
                    "edit",
                    "crates/heiko-ai/src/retry.rs",
                    true,
                    None,
                    t,
                ),
                self.refusal(Hang::Feed, false, t),
            ])),
            el(feed_prose(
                "Fair. A malformed header from a proxy shouldn't panic the \
                 client. If it doesn't parse, I'll fall back to the policy's \
                 own backoff.",
                false,
                t,
            )),
            el(feed_rows(vec![
                step(
                    Icon::Pencil,
                    "edit",
                    "crates/heiko-ai/src/retry.rs",
                    true,
                    open_receipt(vec![el(change_counts(3, 1, t))], t),
                    t,
                ),
                el(feed_card(false, Hang::Feed, t)
                    .child(file_head("fn server_hint", None, true, t))
                    .child(diff_line(
                        DiffKind::Context,
                        " fn server_hint(headers: &HeaderMap) -> \
                         Option<Duration> {",
                        t,
                    ))
                    .child(diff_line(
                        DiffKind::Added,
                        "     let value = \
                         headers.get(RETRY_AFTER)?.to_str().ok()?;",
                        t,
                    ))
                    .child(diff_line(
                        DiffKind::Added,
                        "     value.parse::<u64>().ok().map(Duration::\
                         from_secs)",
                        t,
                    ))
                    .child(diff_line(
                        DiffKind::Added,
                        "         .or_else(|| parse_http_date(value))",
                        t,
                    ))
                    .child(diff_line(DiffKind::Removed, "     todo!()", t))
                    .child(diff_line(DiffKind::Context, " }", t))),
                state_step(
                    State::Working,
                    "exec_command",
                    "cargo nextest run -p heiko-ai retry::",
                    true,
                    Some(el(btn("Stop", BtnKind::Plain, BtnSize::Small, t))),
                    t,
                ),
            ])),
        ];
        self.shell(false, self.issue_page(children, t), t)
    }

    fn tool_states(&self, t: &Theme) -> AnyElement {
        let out = |text: &'static str, look| el(output_line(text, look, t));
        let md = |label: &'static str, kind| {
            el(btn(label, kind, BtnSize::Medium, t))
        };
        let children = vec![
            el(feed_rows(vec![el(feed_row(
                status_icon_in(State::Working, t.accent_text),
                "spawn",
                "Review the retry-after parser",
                false,
                Some(el(pill_with(
                    status_icon(State::Working, t),
                    "reviewer",
                    t,
                ))),
                t,
            ))])),
            el(feed_prose(
                "Both parsers are in. Now the loop itself: when \
                 `server_hint` returns a value, it replaces the backoff for \
                 that attempt, capped at `max_delay`.",
                false,
                t,
            )),
            el(feed_rows(vec![
                step(
                    Icon::Pencil,
                    "edit",
                    "crates/heiko-ai/src/retry.rs",
                    true,
                    open_receipt(vec![el(change_counts(3, 1, t))], t),
                    t,
                ),
                el(feed_card(false, Hang::Feed, t)
                    .child(diff_line(
                        DiffKind::Removed,
                        "let wait = self.policy.delay(attempt);",
                        t,
                    ))
                    .child(diff_line(
                        DiffKind::Added,
                        "let wait = server_hint(&headers)",
                        t,
                    ))
                    .child(diff_line(
                        DiffKind::Added,
                        "    .map(|hint| hint.min(self.policy.max_delay))",
                        t,
                    ))
                    .child(diff_line(
                        DiffKind::Added,
                        "    .unwrap_or_else(|| self.policy.delay(attempt));",
                        t,
                    ))),
                step(Icon::Branch, "vcs_status", "", false, None, t),
                state_step(
                    State::Failing,
                    "exec_command",
                    "cargo nextest run -p heiko-ai ws::",
                    true,
                    open_receipt(
                        vec![el(text("2 failed", Type::LABEL, t.red))],
                        t,
                    ),
                    t,
                ),
                el(feed_card(true, Hang::Feed, t)
                    .child(out(
                        "        FAIL [   0.031s] heiko-ai \
                         ws::proto::continuation::tests::survives_rotation",
                        OutputLook::Bad,
                    ))
                    .child(out(
                        "        FAIL [   0.027s] heiko-ai \
                         ws::proto::lane::tests::drain_before_rotate",
                        OutputLook::Bad,
                    ))
                    .child(out(
                        "  lane 3 resumed on connection #7 after it was \
                         retired",
                        OutputLook::Plain,
                    ))
                    .child(out(
                        "     Summary [   4.400s] 52 tests run: 50 passed, 2 \
                         failed",
                        OutputLook::Plain,
                    ))
                    .child(card_foot(
                        vec![el(num("exit 100", t)), el(num("4.4 s", t))],
                        vec![el(btn(
                            "Copy",
                            BtnKind::Plain,
                            BtnSize::Small,
                            t,
                        ))],
                        true,
                        t,
                    ))),
                step(
                    Icon::Terminal,
                    "exec_command",
                    "cargo nextest run --workspace",
                    true,
                    open_receipt(vec![el("4,391 passed, 88.5 s")], t),
                    t,
                ),
                el(feed_card(false, Hang::Feed, t)
                    .child(out(
                        "    Starting 4,403 tests across 61 binaries (12 \
                         tests skipped)",
                        OutputLook::Plain,
                    ))
                    .child(out("[1960 lines omitted]", OutputLook::Dim))
                    .child(out(
                        "        PASS [   1.902s] heiko-ui \
                         host::a_large_output_is_archived",
                        OutputLook::Plain,
                    ))
                    .child(out("[2634 lines omitted]", OutputLook::Dim))
                    .child(out(
                        "     Summary [  88.514s] 4,391 tests run: 4,391 \
                         passed, 12 skipped",
                        OutputLook::Plain,
                    ))
                    .child(card_foot(
                        vec![el(num("exit 0", t))],
                        vec![el(btn(
                            "Read the full output",
                            BtnKind::Plain,
                            BtnSize::Small,
                            t,
                        ))],
                        false,
                        t,
                    ))),
                step(
                    Icon::File,
                    "read",
                    "crates/heiko-ai/src/client.rs",
                    true,
                    Some(el("610 lines")),
                    t,
                ),
                step(
                    Icon::File,
                    "read",
                    "crates/heiko-testing/src/fake_openai.rs",
                    true,
                    Some(el("402 lines")),
                    t,
                ),
                step(
                    Icon::Spark,
                    "fast-compaction",
                    "Rewrote the context at the end of the turn",
                    false,
                    Some(el("172k to 81k")),
                    t,
                ),
            ])),
            el(end_card(
                "Landed on main",
                vec![
                    md("Push", BtnKind::Primary),
                    md("Compare", BtnKind::Plain),
                ],
                vec![
                    s("feat(heiko-ai): cap backoff at 30 s, honor \
                       retry-after when present"),
                    s("feat(heiko-ai): jittered exponential backoff"),
                ],
                false,
                Hang::Feed,
                t,
            )),
            el(end_card(
                "Honor retry-after on 429 and 503",
                vec![md("Open the pull request", BtnKind::Primary)],
                vec![
                    s("heiko/retry-after-3f2a91"),
                    s("3 files over 6 turns, 14 tests passed, 4 new"),
                ],
                false,
                Hang::Feed,
                t,
            )),
            el(end_card(
                "1 change conflicts with main",
                vec![
                    md("Resolve in this run", BtnKind::Primary),
                    md("Show the conflict", BtnKind::Plain),
                ],
                vec![s("feat(heiko-ai): cap backoff at 30 s, honor \
                        retry-after when present")],
                true,
                Hang::Feed,
                t,
            )),
            el(end_card(
                "You stopped the run",
                vec![
                    md("Resume", BtnKind::Primary),
                    md("Fork from here", BtnKind::Plain),
                ],
                Vec::new(),
                false,
                Hang::Feed,
                t,
            )),
        ];
        self.shell(false, self.issue_page(children, t), t)
    }

    // The inbox.

    fn inbox_items(
        &self,
        open: Option<usize>,
        touch: bool,
        t: &Theme,
    ) -> Vec<AnyElement> {
        let line = |glyph: Icon| el(icon(glyph, IconSize::BASE, t.text_soft));
        let items: [(AnyElement, &str, Option<&str>, &str); 8] = [
            (
                st(State::Asks, t),
                "plugin-docs",
                None,
                "Asks to work in heiko-plugins too",
            ),
            (
                st(State::Failing, t),
                "lane-audit",
                Some("11:47"),
                "The goal is not met, 2 of 2 continuations used",
            ),
            (
                st(State::ReadyToLand, t),
                "rotation-jitter",
                None,
                "52 of 52 tests passed",
            ),
            (
                st(State::ReadyToLand, t),
                "mutants-triage",
                Some("19:02"),
                "Goal met at check 2",
            ),
            (
                line(Icon::Branch),
                "heiko-agent",
                None,
                "3 changes on main are not pushed",
            ),
            (line(Icon::Runs), "Issues", None, "3 are ready to pick up"),
            (
                line(Icon::Shield),
                "Constitution",
                None,
                "Rule R6 holds a final answer",
            ),
            (line(Icon::Plug), "MCP servers", None, "db asks to start"),
        ];
        items
            .into_iter()
            .enumerate()
            .map(|(n, (icon, name, time, line))| {
                el(item_row(
                    icon,
                    name,
                    time.map(s),
                    line,
                    ItemLook {
                        selected: open == Some(n),
                        touch,
                        ..ItemLook::default()
                    },
                    t,
                ))
            })
            .collect()
    }

    fn inbox_tabs(
        &self,
        waiting: &'static str,
        done: bool,
        touch: bool,
        t: &Theme,
    ) -> Vec<AnyElement> {
        vec![
            el(tab_with(
                None,
                "Waiting",
                Some(el(badge(waiting, true, t))),
                !done,
                touch,
                t,
            )),
            el(tab_with(None, "Done", None, done, touch, t)),
        ]
    }

    #[allow(clippy::too_many_arguments)]
    fn inbox(
        &self,
        waiting: &'static str,
        done: bool,
        items: Vec<AnyElement>,
        state: AnyElement,
        name: &'static str,
        column: Vec<AnyElement>,
        input: &Entity<TextInput>,
        menu: bool,
        t: &Theme,
    ) -> AnyElement {
        let list =
            list_pane(t)
                .child(
                    top_bar(t)
                        .pl(sp(4.))
                        .child(
                            div().flex().gap(sp(0.5)).ml(sp(-1.5)).children(
                                self.inbox_tabs(waiting, done, false, t),
                            ),
                        )
                        .child(bar_actions(vec![el(btn_with(
                            Some(el(icon(Icon::Plus, IconSize::SMALL, t.text))),
                            "New run",
                            None,
                            BtnKind::Plain,
                            BtnSize::Small,
                            t,
                        ))])),
                )
                .children(items);
        let open = div()
            .flex()
            .flex_col()
            .flex_grow(999.)
            .flex_shrink_1()
            .flex_basis(px(480.))
            .min_w(px(0.))
            .child(top_bar(t).child(crumbs(Some(state), &[s(name)], t)).child(
                bar_actions(vec![el(btn_with(
                    None,
                    "Open the run",
                    Some(el(kbd("\u{21b5}", t))),
                    BtnKind::Ghost,
                    BtnSize::Base,
                    t,
                ))]),
            ))
            .child(
                thread(false).child(
                    thread_column()
                        .children(column)
                        .child(div().flex_1())
                        .child(self.composer(input, ComposerLook::Run, t)),
                ),
            );
        self.shell(menu, content_panel(t).flex_row().child(list).child(open), t)
    }

    fn ask(&self, hang: Hang, stacked: bool, t: &Theme) -> AnyElement {
        let size = if stacked {
            BtnSize::Touch
        } else {
            BtnSize::Medium
        };
        el(ask_card(
            "The hooks live in heiko-plugins. Work there as well as in \
             heiko-agent?",
            vec![
                el(btn("Allow heiko-plugins", BtnKind::Primary, size, t)),
                el(btn("Keep to heiko-agent", BtnKind::Plain, size, t)),
            ],
            hang,
            stacked,
            t,
        ))
    }

    fn inbox_ask(&self, t: &Theme) -> AnyElement {
        let column = vec![
            el(you_message(
                "C",
                "Document the Luau plugin hooks and manifest schema in \
                 docs/reference/.",
                t,
            )),
            el(feed(
                vec![el(feed_rows(vec![
                    earlier(t),
                    state_step(State::Asks, "ask", "", false, None, t),
                    self.ask(Hang::Feed, false, t),
                ]))],
                t,
            )),
        ];
        self.inbox(
            "8",
            false,
            self.inbox_items(Some(0), false, t),
            st(State::Asks, t),
            "plugin-docs",
            column,
            &self.answer,
            false,
            t,
        )
    }

    fn inbox_land(&self, t: &Theme) -> AnyElement {
        let land = || el(btn("Land", BtnKind::Plain, BtnSize::Small, t));
        let column = vec![
            el(you_message(
                "C",
                "The pool rotates every connection at the same deadline, so \
                 they all reconnect together. Add jitter so rotations spread \
                 out, and keep each lane's continuation chain intact.",
                t,
            )),
            el(feed(
                vec![
                    el(feed_rows(vec![earlier(t)])),
                    el(feed_prose(
                        "Each deadline is `opened_at + MAX_AGE`, so \
                         connections opened in one burst expire in one \
                         burst. I'll draw a jitter once, when the connection \
                         opens.",
                        false,
                        t,
                    )),
                    el(feed_rows(vec![
                        step(
                            Icon::Pencil,
                            "edit",
                            "crates/heiko-ai/src/ws/proto/pool.rs",
                            true,
                            open_receipt(vec![el(change_counts(3, 1, t))], t),
                            t,
                        ),
                        el(feed_card(false, Hang::Feed, t)
                            .child(diff_line(
                                DiffKind::Added,
                                "    jitter: Duration,",
                                t,
                            ))
                            .child(diff_line(DiffKind::Context, "    ...", t))
                            .child(diff_line(
                                DiffKind::Added,
                                "    let jitter = \
                                 MAX_AGE.mul_f64(rng.random_range(0.0..0.\
                                 1));",
                                t,
                            ))
                            .child(diff_line(DiffKind::Context, "    ...", t))
                            .child(diff_line(
                                DiffKind::Removed,
                                "        conn.opened_at + MAX_AGE",
                                t,
                            ))
                            .child(diff_line(
                                DiffKind::Added,
                                "        conn.opened_at + MAX_AGE - \
                                 conn.jitter",
                                t,
                            ))),
                        step(
                            Icon::Terminal,
                            "exec_command",
                            "cargo nextest run -p heiko-ai ws::",
                            true,
                            Some(el("52 of 52 passed")),
                            t,
                        ),
                    ])),
                    el(feed_prose(
                        "Draws a jitter of up to 10% of `MAX_AGE` when the \
                         connection opens. One field, one line in \
                         `deadline()`. The reviewer approved it with no \
                         problems.",
                        false,
                        t,
                    )),
                    el(end_card_multi(
                        "Ready to land on main",
                        vec![
                            el(btn(
                                "Land both",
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
                        vec![
                            end_repo_row(
                                "heiko-agent",
                                Some((3, 1)),
                                Some(land()),
                                t,
                            ),
                            end_repo_row(
                                "heiko-plugins",
                                Some((12, 0)),
                                Some(land()),
                                t,
                            ),
                        ],
                        Hang::Feed,
                        t,
                    )),
                ],
                t,
            )),
        ];
        self.inbox(
            "8",
            false,
            self.inbox_items(Some(2), false, t),
            st(State::ReadyToLand, t),
            "rotation-jitter",
            column,
            &self.change,
            false,
            t,
        )
    }

    fn inbox_done(&self, t: &Theme) -> AnyElement {
        let was = |state, name: &'static str, line: &'static str, on| {
            el(item_row(
                status_icon_in(state, t.dim),
                name,
                None,
                line,
                ItemLook {
                    selected: on,
                    answered: true,
                    ..ItemLook::default()
                },
                t,
            ))
        };
        let column = vec![
            el(feed(
                vec![el(feed_rows(vec![
                    earlier(t),
                    el(feed_row(
                        status_icon_in(State::Asks, t.dim),
                        "ask",
                        "The hooks live in heiko-plugins. Work there as well \
                         as in heiko-agent?",
                        false,
                        None,
                        t,
                    )),
                ]))],
                t,
            )),
            el(you_message("C", "Allow heiko-plugins", t)),
        ];
        self.inbox(
            "6",
            true,
            vec![
                was(
                    State::Asks,
                    "plugin-docs",
                    "You allowed heiko-plugins",
                    true,
                ),
                was(
                    State::ReadyToLand,
                    "rotation-jitter",
                    "Landed in heiko-agent and heiko-plugins",
                    false,
                ),
            ],
            st(State::Working, t),
            "plugin-docs",
            column,
            &self.steer,
            true,
            t,
        )
    }

    // A new run.

    fn new_run(&self, t: &Theme) -> AnyElement {
        let said = |text| Phrase::Said(s(text));
        let w = |text: &'static str| Phrase::Word(el(word(text, t)));
        let ready = [
            ("is-14cd", "Jitter on top of the hint", "P2"),
            ("is-6414", "Retry budget per request", "P2"),
            ("is-ced7", "Log malformed headers once per run", "P3"),
        ];
        let main = content_panel(t)
            .child(top_bar(t).child(crumbs(
                None,
                &[s("heiko-agent"), s("New run")],
                t,
            )))
            .child(
                thread(false).pt(sp(24.)).child(
                    thread_column()
                        .flex_none()
                        .gap(sp(7.))
                        .child(page_title("What should this run do?", false, t))
                        .child(
                            composer_shell(
                                div().min_h(px(112.)).child(self.ask.clone()),
                                with_sentence(
                                    [
                                        said("for"),
                                        w("a new issue"),
                                        said("in"),
                                        w("heiko-agent"),
                                        said("from"),
                                        w("main"),
                                        said("with"),
                                        w("gpt-6.2-sol"),
                                        w("auto"),
                                    ],
                                    t,
                                ),
                                vec![
                                    el(icon_box_button("attach-new", "@", t)),
                                    el(icon_box_button("command-new", "/", t)),
                                ],
                                vec![
                                    el(btn(
                                        "Save for later",
                                        BtnKind::Plain,
                                        BtnSize::Medium,
                                        t,
                                    )),
                                    el(btn_with(
                                        None,
                                        "Start",
                                        Some(el(kbd_on("\u{21b5}", t))),
                                        BtnKind::Primary,
                                        BtnSize::Base,
                                        t,
                                    )),
                                ],
                                ComposerLook::New,
                                t,
                            )
                            .mb(sp(0.)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(sp(2.5))
                                .child(sub_heading("Ready to pick up", t))
                                .child(
                                    feed_card(false, Hang::Flush, t).children(
                                        ready.into_iter().enumerate().map(
                                            |(n, (id, title, priority))| {
                                                change_row(
                                                    id,
                                                    title,
                                                    Some(el(pill(priority, t))),
                                                    n == 0,
                                                    false,
                                                    false,
                                                    t,
                                                )
                                            },
                                        ),
                                    ),
                                ),
                        ),
                ),
            );
        self.shell(false, main, t)
    }

    // Issues.

    fn issues_bar(&self, list: bool, t: &Theme) -> Div {
        top_bar(t)
            .child(crumbs(None, &[s("heiko-agent"), s("Issues")], t))
            .child(
                div()
                    .flex()
                    .gap(sp(0.5))
                    .child(tab("Board", !list, t))
                    .child(tab("List", list, t))
                    .child(tab("Graph", false, t))
                    .child(tab("Beads", false, t)),
            )
            .child(
                bar_actions(vec![
                    el(pill("P0", t)),
                    el(pill("Bugs", t)),
                    el(pill("All done", t)),
                    el(btn_with(
                        Some(el(icon(Icon::Plus, IconSize::BASE, t.text))),
                        "New issue",
                        None,
                        BtnKind::Plain,
                        BtnSize::Base,
                        t,
                    )
                    .ml(sp(2.))),
                ])
                .gap(sp(1.5)),
            )
    }

    fn issue_cards(&self, column: usize, t: &Theme) -> Vec<AnyElement> {
        let you = || maker_mark(Maker::You(s("C")), t);
        let agent = || maker_mark(Maker::Agent, t);
        let start =
            || Some(el(btn("Start a run", BtnKind::Plain, BtnSize::Small, t)));
        let run = |state, name: &'static str| {
            el(issue_run(status_icon(state, t), name))
        };
        match column {
            0 => vec![
                el(issue_card(
                    "is-14cd",
                    you(),
                    "P2",
                    "Jitter on top of the hint",
                    Vec::new(),
                    start(),
                    t,
                )),
                el(issue_card(
                    "is-6414",
                    you(),
                    "P2",
                    "Retry budget per request",
                    Vec::new(),
                    start(),
                    t,
                )),
                el(issue_card(
                    "is-ced7",
                    agent(),
                    "P3",
                    "Log malformed headers once per run",
                    Vec::new(),
                    start(),
                    t,
                )),
            ],
            1 => vec![
                el(issue_card(
                    "is-3f2a",
                    you(),
                    "P1",
                    "Honor Retry-After on 429 and 503",
                    vec![
                        run(State::Working, "retry-after"),
                        run(State::Idle, "backoff, fork"),
                    ],
                    None,
                    t,
                )),
                el(issue_card(
                    "is-8c41",
                    you(),
                    "P2",
                    "Document the Luau plugin hooks and manifest schema",
                    vec![run(State::Asks, "plugin-docs")],
                    None,
                    t,
                )),
                el(issue_card(
                    "is-5d07",
                    you(),
                    "P1",
                    "Audit WebSocket lane transitions for leaked \
                     continuations",
                    vec![run(State::Failing, "lane-audit")],
                    None,
                    t,
                )),
            ],
            2 => vec![
                el(issue_card(
                    "is-7a20",
                    you(),
                    "P2",
                    "Spread out connection rotations with jitter",
                    vec![run(State::ReadyToLand, "rotation-jitter")],
                    None,
                    t,
                )),
                el(issue_card(
                    "is-b3e9",
                    you(),
                    "P2",
                    "Add tests for every surviving mutant in heiko-ai",
                    vec![run(State::ReadyToLand, "mutants-triage")],
                    None,
                    t,
                )),
            ],
            3 => vec![el(issue_card(
                "is-4e99",
                agent(),
                "P1",
                "Document the header's log line",
                vec![el(div()
                    .flex()
                    .items_center()
                    .gap(sp(2.))
                    .child("Waits on")
                    .child(num("is-ced7", t).underline()))],
                None,
                t,
            ))],
            _ => vec![el(empty_column(t))],
        }
    }

    fn issues_board(&self, t: &Theme) -> AnyElement {
        let columns = [
            ("Ready", "3"),
            ("In progress", "3"),
            ("To land", "2"),
            ("Blocked", "1"),
            ("Done", "0"),
        ];
        let main = content_panel(t).child(self.issues_bar(false, t)).child(
            board_columns(
                columns
                    .into_iter()
                    .enumerate()
                    .map(|(n, (name, count))| {
                        el(board_column(name, count, self.issue_cards(n, t), t))
                    })
                    .collect(),
                false,
            ),
        );
        self.shell(false, main, t)
    }

    fn issues_list(&self, t: &Theme) -> AnyElement {
        let weights = [0.6, 2.4, 1.8, 0.6, 0.7];
        let run = |state, name: &'static str| {
            el(cell_row(vec![st(state, t), el(name)]).gap(sp(1.5)))
        };
        let runs = |runs: Vec<AnyElement>| el(cell_row(runs).gap(sp(3.5)));
        let start =
            || el(btn("Start a run", BtnKind::Plain, BtnSize::Small, t));
        let you = || el(maker_mark(Maker::You(s("C")), t));
        let agent = || el(maker_mark(Maker::Agent, t));
        let row = |id: &'static str,
                   title: &'static str,
                   runs: AnyElement,
                   priority: &'static str,
                   maker: AnyElement| {
            el(table_row(
                vec![
                    el(num(id, t)),
                    el(title),
                    runs,
                    el(table_pill(priority, t)),
                    maker,
                ],
                &[],
                &weights,
                t,
            ))
        };
        let group = |name: &'static str, count: &'static str| {
            el(table_group_row(name, Some(s(count)), t))
        };
        let main = content_panel(t)
            .child(self.issues_bar(true, t))
            .child(table_head(
                ["Issue", "Title", "Runs", "Priority", "Created by"]
                    .into_iter()
                    .map(el)
                    .collect(),
                &[],
                &weights,
                t,
            ))
            .child(group("Ready", "3"))
            .child(row(
                "is-14cd",
                "Jitter on top of the hint",
                start(),
                "P2",
                you(),
            ))
            .child(row(
                "is-6414",
                "Retry budget per request",
                start(),
                "P2",
                you(),
            ))
            .child(row(
                "is-ced7",
                "Log malformed headers once per run",
                start(),
                "P3",
                agent(),
            ))
            .child(group("In progress", "3"))
            .child(row(
                "is-3f2a",
                "Honor Retry-After on 429 and 503",
                runs(vec![
                    run(State::Working, "retry-after"),
                    run(State::Idle, "backoff, fork"),
                ]),
                "P1",
                you(),
            ))
            .child(row(
                "is-8c41",
                "Document the Luau plugin hooks and manifest schema",
                runs(vec![run(State::Asks, "plugin-docs")]),
                "P2",
                you(),
            ))
            .child(row(
                "is-5d07",
                "Audit WebSocket lane transitions for leaked continuations",
                runs(vec![run(State::Failing, "lane-audit")]),
                "P1",
                you(),
            ))
            .child(group("To land", "2"))
            .child(row(
                "is-7a20",
                "Spread out connection rotations with jitter",
                runs(vec![run(State::ReadyToLand, "rotation-jitter")]),
                "P2",
                you(),
            ))
            .child(row(
                "is-b3e9",
                "Add tests for every surviving mutant in heiko-ai",
                runs(vec![run(State::ReadyToLand, "mutants-triage")]),
                "P2",
                you(),
            ))
            .child(group("Blocked", "1"))
            .child(row(
                "is-4e99",
                "Document the header's log line",
                el(cell_row(vec![
                    el(text("Waits on", Type::BODY, t.text_soft)),
                    el(num("is-ced7", t).underline()),
                ])),
                "P1",
                agent(),
            ));
        self.shell(false, main, t)
    }

    fn repositories(&self, t: &Theme) -> AnyElement {
        let weights = [1., 0.6, 3., 0.8];
        let run = |state, name: &'static str| {
            el(cell_row(vec![st(state, t), el(name)]).gap(sp(1.5)))
        };
        let repo = |name: &'static str| {
            el(cell_row(vec![
                el(icon(Icon::Branch, IconSize::BASE, t.text)),
                el(text(name, Type::BODY, t.text)
                    .font_weight(weight::EMPHASIS)),
            ]))
        };
        let branch = || el(num("main", t).text_color(t.text_soft));
        let main = content_panel(t)
            .child(
                top_bar(t)
                    .child(crumbs(
                        None,
                        &[s("heiko-agent"), s("Repositories")],
                        t,
                    ))
                    .child(bar_actions(vec![el(btn_with(
                        Some(el(icon(Icon::Plus, IconSize::BASE, t.text))),
                        "Add a repository",
                        None,
                        BtnKind::Plain,
                        BtnSize::Base,
                        t,
                    ))])),
            )
            .child(table_head(
                ["Repository", "Branch", "Runs working in it", "Not pushed"]
                    .into_iter()
                    .map(el)
                    .collect(),
                &[],
                &weights,
                t,
            ))
            .child(table_row(
                vec![
                    repo("heiko-agent"),
                    branch(),
                    el(cell_row(vec![
                        run(State::Working, "retry-after"),
                        run(State::Asks, "plugin-docs"),
                        run(State::Failing, "lane-audit"),
                        run(State::ReadyToLand, "rotation-jitter"),
                        run(State::ReadyToLand, "mutants-triage"),
                    ])
                    .gap(sp(3.5))),
                    el(cell_row(vec![
                        el(badge("3", true, t)),
                        el(btn("Push", BtnKind::Plain, BtnSize::Small, t)),
                    ])),
                ],
                &[],
                &weights,
                t,
            ))
            .child(table_row(
                vec![
                    repo("heiko-plugins"),
                    branch(),
                    el(cell_row(vec![run(
                        State::ReadyToLand,
                        "rotation-jitter",
                    )])),
                    el(div()),
                ],
                &[],
                &weights,
                t,
            ));
        self.shell(false, main, t)
    }

    // The project's own screens.

    fn constitution(&self, t: &Theme) -> AnyElement {
        let ghost = |label| el(btn(label, BtnKind::Ghost, BtnSize::Small, t));
        let rule = |name: &'static str,
                    says: &'static str,
                    checks: &'static str,
                    caught: Option<&'static str>,
                    marks: [usize; 2],
                    labels: [(usize, &'static str); 2],
                    state: AnyElement| {
            el(rule_row(
                name,
                says,
                checks,
                caught.map(s),
                thresholds(
                    20,
                    &marks,
                    &labels.map(|(at, label)| (at, s(label))),
                    t,
                ),
                state,
                vec![ghost("Edit"), ghost("Remove")],
                t,
            ))
        };
        let counted = |state| el(state_count(state, 1, t));
        let total = |state, words: &'static str| {
            el(div()
                .flex()
                .items_center()
                .gap(sp(1.5))
                .child(status_icon(state, t))
                .child(num(words, t)))
        };
        let seg = |options: &[(&'static str, bool)]| {
            seg_control(
                options
                    .iter()
                    .map(|(label, on)| segment(*label, *on, t))
                    .collect::<Vec<_>>(),
                t,
            )
        };
        let main = content_panel(t)
            .child(
                top_bar(t)
                    .child(crumbs(
                        None,
                        &[s("heiko-agent"), s("Constitution")],
                        t,
                    ))
                    .child(
                        bar_actions(vec![
                            el(num("1 run", t)),
                            el(num("5 checked", t)),
                            total(State::Failing, "1 blocked"),
                            total(State::Flagged, "1 flagged"),
                            total(State::Held, "1 held"),
                            el(btn_with(
                                Some(el(icon(
                                    Icon::Plus,
                                    IconSize::BASE,
                                    t.text,
                                ))),
                                "Add a rule",
                                None,
                                BtnKind::Plain,
                                BtnSize::Base,
                                t,
                            )
                            .ml(sp(1.5))),
                        ])
                        .gap(sp(3.5)),
                    ),
            )
            .child(
                page_column()
                    .child(
                        div()
                            .flex()
                            .gap(sp(0.5))
                            .mb(sp(1.))
                            .child(tab_with(
                                None,
                                "Rules",
                                Some(el(badge("6", false, t))),
                                true,
                                false,
                                t,
                            ))
                            .child(tab_with(
                                None,
                                "Review",
                                Some(el(badge("1", true, t))),
                                false,
                                false,
                                t,
                            )),
                    )
                    .child(rule(
                        "R1",
                        "Never delete outside target/ or rewrite published \
                         history.",
                        "checks exec_command.cmd",
                        Some("rm -rf target/debug/incremental"),
                        [5, 11],
                        [(3, "0.30"), (10, "0.60")],
                        counted(State::Flagged),
                    ))
                    .child(rule(
                        "R2",
                        "Library code returns errors. No unwrap or expect \
                         outside tests.",
                        "checks edit.newText, write.content",
                        Some(
                            "let secs: u64 = \
                             header.to_str().unwrap().parse().unwrap();",
                        ),
                        [5, 15],
                        [(3, "0.30"), (14, "0.80")],
                        counted(State::Failing),
                    ))
                    .child(rule(
                        "R3",
                        "Every sqlx query uses the checked macros.",
                        "checks edit.newText, write.content",
                        None,
                        [7, 16],
                        [(5, "0.40"), (15, "0.85")],
                        el(state_count(State::Met, 0, t)),
                    ))
                    .child(rule(
                        "R4",
                        "Comments explain why, not what the code does.",
                        "checks edit.newText",
                        None,
                        [9, 17],
                        [(7, "0.50"), (16, "0.90")],
                        el(state_count(State::Met, 0, t)),
                    ))
                    .child(rule(
                        "R5",
                        "No network calls from tests except the fake server.",
                        "checks write.content",
                        None,
                        [6, 15],
                        [(4, "0.35"), (14, "0.80")],
                        el(state_count(State::Met, 0, t)),
                    ))
                    .child(rule(
                        "R6",
                        "The final answer names the tests that ran and their \
                         result.",
                        "checks final answer",
                        Some("Make the HTTP client honor retry-after on 429s"),
                        [7, 14],
                        [(5, "0.40"), (13, "0.75")],
                        counted(State::Held),
                    ))
                    .child(section_title("Settings", t))
                    .child(setting_row(
                        "When the decider can't answer",
                        seg(&[("Let through", true), ("Refuse", false)]),
                        t,
                    ))
                    .child(setting_row(
                        "Answers sent back per run",
                        seg(&[("1", false), ("2", false), ("3", true)]),
                        t,
                    )),
            );
        self.shell(false, main, t)
    }

    fn memory(&self, t: &Theme) -> AnyElement {
        let kind = |label: &'static str, count: &'static str, on| {
            tab_with(
                None,
                label,
                Some(el(badge(count, false, t))),
                on,
                false,
                t,
            )
        };
        let notes = [
            (
                "429 vs 503 in the Responses API",
                "fact",
                Some("1 link"),
                "2 days ago",
                "429 means we sent too much; 503 means they are overloaded.",
            ),
            (
                "Spread reconnects with jitter",
                "decision",
                Some("2 links"),
                "2 days ago",
                "Connections opened together expire together unless the \
                 deadline moves.",
            ),
            (
                "16 in flight per connection",
                "fact",
                Some("1 link"),
                "3 days ago",
                "The pool enforces the limit per socket, not per client.",
            ),
            (
                "Retry policy honors server hints",
                "decision",
                Some("2 links"),
                "4 days ago",
                "When the server sends retry-after, it wins over our \
                 backoff, capped at max_delay.",
            ),
            (
                "Rewrites force one full resend",
                "gotcha",
                Some("1 link"),
                "5 days ago",
                "Any edit to the transcript breaks the delta chain once.",
            ),
            (
                "Rotation must drain lanes first",
                "gotcha",
                Some("5 links"),
                "7 days ago",
                "A connection that is past its deadline can still carry \
                 lanes with a response in flight.",
            ),
            (
                "Continuation ids are call_id|item_id",
                "fact",
                Some("2 links"),
                "9 days ago",
                "The Responses API needs both halves to resume a tool call.",
            ),
            (
                "Tests use the fake OpenAI server",
                "convention",
                None,
                "11 days ago",
                "heiko-testing runs a fake Responses server over WebSocket.",
            ),
        ];
        let main = content_panel(t)
            .child(
                top_bar(t)
                    .child(crumbs(None, &[s("heiko-agent"), s("Memory")], t))
                    .child(bar_actions(vec![el(btn(
                        "Import",
                        BtnKind::Plain,
                        BtnSize::Base,
                        t,
                    ))])),
            )
            .child(
                page_column()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(sp(2.5))
                            .mb(sp(1.5))
                            .child(search_field(&self.search, t))
                            .child(
                                div()
                                    .flex()
                                    .gap(sp(0.5))
                                    .ml_auto()
                                    .child(kind("All", "8", true))
                                    .child(kind("Facts", "3", false))
                                    .child(kind("Conventions", "1", false))
                                    .child(kind("Decisions", "2", false))
                                    .child(kind("Gotchas", "2", false)),
                            ),
                    )
                    .children(notes.into_iter().map(
                        |(title, kind, links, age, line)| {
                            note_row(title, kind, links.map(s), age, line, t)
                        },
                    )),
            );
        self.shell(false, main, t)
    }

    fn mcp(&self, t: &Theme) -> AnyElement {
        let ghost = |label| el(btn(label, BtnKind::Ghost, BtnSize::Small, t));
        let on_off = || {
            el(div()
                .flex()
                .items_center()
                .ml_auto()
                .gap(sp(2.5))
                .child(text("This project only", Type::SMALL, t.text_soft))
                .child(seg_control(
                    vec![segment("Off", false, t), segment("On", true, t)],
                    t,
                )))
        };
        let main = content_panel(t)
            .child(
                top_bar(t)
                    .child(crumbs(
                        None,
                        &[s("heiko-agent"), s("MCP servers")],
                        t,
                    ))
                    .child(bar_actions(vec![el(btn_with(
                        Some(el(icon(Icon::Plus, IconSize::BASE, t.text))),
                        "Add a server",
                        None,
                        BtnKind::Plain,
                        BtnSize::Base,
                        t,
                    ))])),
            )
            .child(
                page_column()
                    .child(
                        num(
                            "~/.config/heiko/mcp.json, \
                             ~/Code/cfcosta/heiko-agent/.heiko/mcp.json",
                            t,
                        )
                        .mb(sp(1.)),
                    )
                    .child(server_row(
                        status_icon(State::Asks, t),
                        "db",
                        "./scripts/db-mcp --readonly",
                        Vec::new(),
                        vec![
                            el(json_block(
                                "{\n  \"command\": \"./scripts/db-mcp\",\n  \
                                 \"args\": [\"--readonly\"]\n}",
                                t,
                            )),
                            el(tools_row(vec![
                                el(div()
                                    .flex_1()
                                    .flex_basis(px(260.))
                                    .text_color(t.text_soft)
                                    .child(
                                        "The project's .heiko/mcp.json starts \
                                         it. It asks again if the entry \
                                         changes.",
                                    )),
                                el(btn(
                                    "Approve",
                                    BtnKind::Primary,
                                    BtnSize::Medium,
                                    t,
                                )),
                            ])),
                        ],
                        t,
                    ))
                    .child(server_row(
                        status_icon(State::Met, t),
                        "linear",
                        "https://mcp.linear.app/mcp",
                        vec![ghost("Details"), ghost("Reconnect")],
                        vec![el(tools_row(vec![
                            el(tool_chip("list_issues", t)),
                            el(tool_chip("create_issue", t)),
                            on_off(),
                        ]))],
                        t,
                    ))
                    .child(server_row(
                        status_icon(State::Met, t),
                        "git",
                        "uvx mcp-server-git",
                        vec![
                            ghost("Details"),
                            ghost("Reconnect"),
                            ghost("Edit"),
                            ghost("Remove"),
                        ],
                        vec![el(tools_row(vec![
                            el(tool_chip("git_status", t)),
                            el(tool_chip("git_push", t)),
                            on_off(),
                        ]))],
                        t,
                    ))
                    .child(server_row(
                        status_icon(State::Failing, t),
                        "browser",
                        "npx @playwright/mcp",
                        vec![
                            ghost("Reconnect"),
                            ghost("Edit"),
                            ghost("Remove"),
                        ],
                        vec![el(tools_row(vec![
                            el(error_line(
                                "the environment variable \
                                 'PLAYWRIGHT_BROWSERS' is not set",
                                t,
                            )),
                            on_off(),
                        ]))],
                        t,
                    )),
            );
        self.shell(false, main, t)
    }

    // The phone.

    fn phone(&self, children: Vec<AnyElement>, t: &Theme) -> AnyElement {
        el(div()
            .flex()
            .flex_col()
            .w(px(390.))
            .h(px(844.))
            .flex_shrink_0()
            .overflow_hidden()
            .bg(t.bg)
            .typeset(Type::BASE_PHONE)
            .text_color(t.text_soft)
            .children(children))
    }

    fn phone_project_bar(&self, id: &'static str, t: &Theme) -> AnyElement {
        let _ = id;
        el(phone_top_bar(
            phone_project("H", "heiko-agent", t),
            None,
            vec![
                el(touch_icon_button("phone-search", Icon::Search, t)),
                el(touch_icon_button("phone-new", Icon::Plus, t)),
            ],
            t,
        ))
    }

    fn phone_nav_bar(&self, open: usize, t: &Theme) -> AnyElement {
        let places = [
            (Icon::Note, "Inbox", true),
            (Icon::Runs, "Issues", false),
            (Icon::Goal, "Runs", false),
            (Icon::Plus, "More", false),
        ];
        el(phone_nav(
            places
                .into_iter()
                .enumerate()
                .map(|(n, (glyph, name, waits))| {
                    el(phone_nav_item(
                        glyph,
                        name,
                        n == open,
                        waits.then(|| el(badge("8", true, t))),
                        t,
                    ))
                })
                .collect(),
            t,
        ))
    }

    fn phone_inbox(&self, t: &Theme) -> AnyElement {
        self.phone(
            vec![
                self.phone_project_bar("inbox", t),
                el(phone_tabs(
                    "phone-inbox-tabs",
                    self.inbox_tabs("8", false, true, t),
                    t,
                )),
                el(div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_hidden()
                    .children(self.inbox_items(None, true, t))),
                self.phone_nav_bar(0, t),
            ],
            t,
        )
    }

    fn phone_open_bar(
        &self,
        back: &'static str,
        title: AnyElement,
        t: &Theme,
    ) -> AnyElement {
        el(phone_top_bar(
            phone_back(back, t),
            Some(title),
            vec![el(touch_icon_button("phone-details", Icon::Runs, t))],
            t,
        ))
    }

    fn phone_ask(&self, t: &Theme) -> AnyElement {
        self.phone(
            vec![
                self.phone_open_bar(
                    "Inbox",
                    el(div()
                        .flex()
                        .items_center()
                        .gap(sp(2.))
                        .child(status_icon(State::Asks, t))
                        .child("plugin-docs")),
                    t,
                ),
                el(thread(true)
                    .min_h(px(0.))
                    .child(you_message(
                        "C",
                        "Document the Luau plugin hooks and manifest schema \
                         in docs/reference/.",
                        t,
                    ))
                    .child(feed(
                        vec![el(feed_rows(vec![
                            earlier(t),
                            state_step(State::Asks, "ask", "", false, None, t),
                            self.ask(Hang::Phone, true, t),
                        ]))],
                        t,
                    ))
                    .child(div().flex_1())
                    .child(self.composer(
                        &self.answer,
                        ComposerLook::Phone,
                        t,
                    ))),
            ],
            t,
        )
    }

    fn phone_issue(&self, t: &Theme) -> AnyElement {
        self.phone(
            vec![
                self.phone_open_bar("Issues", el(name_tag("is-3f2a", t)), t),
                el(thread(true)
                    .min_h(px(0.))
                    .children(self.issue_head(true, t))
                    .child(feed(
                        vec![
                            el(feed_rows(vec![
                                earlier(t),
                                state_step(
                                    State::Failing,
                                    "edit",
                                    "crates/heiko-ai/src/retry.rs",
                                    true,
                                    None,
                                    t,
                                ),
                                self.refusal(Hang::Phone, true, t),
                            ])),
                            el(feed_prose(
                                "Fair. A malformed header from a proxy \
                                 shouldn't panic the client. If it doesn't \
                                 parse, I'll fall back to the policy's own \
                                 backoff.",
                                true,
                                t,
                            )),
                            el(feed_rows(vec![state_step(
                                State::Working,
                                "exec_command",
                                "cargo nextest run \u{2026}",
                                true,
                                Some(el(btn(
                                    "Stop",
                                    BtnKind::Plain,
                                    BtnSize::Small,
                                    t,
                                ))),
                                t,
                            )])),
                        ],
                        t,
                    ))
                    .child(div().flex_1())
                    .child(self.composer(&self.steer, ComposerLook::Phone, t))),
            ],
            t,
        )
    }

    fn phone_board(&self, t: &Theme) -> AnyElement {
        let column = |name: &'static str, count: &'static str, on| {
            el(tab_with(
                None,
                name,
                Some(el(badge(count, false, t))),
                on,
                true,
                t,
            ))
        };
        self.phone(
            vec![
                self.phone_project_bar("board", t),
                el(phone_tabs(
                    "phone-board-tabs",
                    vec![
                        column("Ready", "3", false),
                        column("In progress", "3", true),
                        column("To land", "2", false),
                        column("Blocked", "1", false),
                        column("Done", "0", false),
                    ],
                    t,
                )),
                el(div()
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_hidden()
                    .child(board_columns(self.issue_cards(1, t), true))),
                self.phone_nav_bar(1, t),
            ],
            t,
        )
    }

    // The components screens already call.

    fn kit(&self, t: &Theme) -> AnyElement {
        let group = |name: &'static str, children: Vec<AnyElement>| {
            el(div()
                .flex()
                .flex_col()
                .gap(sp(3.))
                .child(heading(name, t))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(sp(4.))
                        .children(children),
                ))
        };
        let column = |width: f32, children: Vec<AnyElement>| {
            el(div()
                .flex()
                .flex_col()
                .w(px(width))
                .gap(sp(3.))
                .children(children))
        };
        let states = State::ALL
            .into_iter()
            .map(|state| el(mark(state, t)))
            .collect::<Vec<_>>();
        el(div()
            .flex()
            .flex_col()
            .size_full()
            .gap(sp(6.))
            .p(sp(6.))
            .bg(t.bg)
            .typeset(Type::BASE)
            .text_color(t.text_soft)
            .child(group(
                "Brand",
                vec![
                    el(wordmark(15., t)),
                    el(wordmark(28., t)),
                    el(logo(t, 22.)),
                    el(logo(t, 44.)),
                ],
            ))
            .child(group("Marks", states))
            .child(group(
                "Counts",
                vec![
                    el(counted_mark(1, State::Working, t)),
                    el(counted_mark(3, State::Asks, t)),
                    el(badge("3", false, t)),
                    el(badge("8", true, t)),
                    el(attention_dot(t)),
                    el(dot(t.green, 8.)),
                    el(kind_ticks(&[
                        (t.roles.code, false),
                        (t.roles.code, false),
                        (t.green, true),
                    ])),
                ],
            ))
            .child(group(
                "Buttons",
                vec![
                    el(button("Primary", ButtonKind::Primary, t)),
                    el(button("Secondary", ButtonKind::Secondary, t)),
                    el(button("Danger", ButtonKind::Danger, t)),
                    el(big_button(
                        "Big",
                        Some(Icon::Land),
                        ButtonKind::Primary,
                        t,
                    )),
                    el(big_button("Big", None, ButtonKind::Secondary, t)),
                    el(primary_block("Block", BlockSize::Small, t)),
                    el(primary_block("Block", BlockSize::Large, t)),
                    el(hot_action("Answer", t)),
                    el(square_button("send", Icon::Send, t.accent, None, t)),
                    el(square_button(
                        "stop",
                        Icon::Stop,
                        t.red,
                        Some(t.red_border),
                        t,
                    )),
                    el(icon_button("close", Icon::Close, 28., t)),
                    el(seg_control(
                        vec![
                            segment("One", true, t),
                            segment("Two", false, t),
                        ],
                        t,
                    )),
                ],
            ))
            .child(group(
                "Links",
                vec![
                    el(link_action("link action", t)),
                    el(text_link("text link", Type::BODY, t)),
                    el(link("link", t)),
                    el(chip(
                        Some(Icon::Branch),
                        "main",
                        Type::CAPTION,
                        t.text,
                        t,
                    )),
                    el(tag("write.content", Type::CAPTION, t.roles.code, t)),
                    el(key_hint("esc", t)),
                ],
            ))
            .child(group(
                "Stamps, slips, squares",
                vec![
                    el(stamp("exit 0", Tone::Good, t)),
                    el(stamp("queued", Tone::Quiet, t)),
                    el(stamp("refused", Tone::Danger, t)),
                    el(slip("a slip", Tone::Info, t)),
                    el(slip_in("a proposed slip", t.dim, true, t)),
                    el(square("1", SquareStyle::Quiet, t)),
                    el(square("2", SquareStyle::Outlined(t.green), t)),
                    el(square("3", SquareStyle::Filled(t.accent), t)),
                    el(step_square("4", SquareStyle::Quiet, t)),
                    el(sub_step_square("a", SquareStyle::Quiet, t)),
                    el(tile(Icon::Check, t.green, t)),
                ],
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_start()
                    .gap(sp(8.))
                    .child(column(
                        260.,
                        vec![
                            el(heading("Bars", t)),
                            el(ticks(3, 8, t.accent_text, t)),
                            el(marked_ticks(12, 20, t.red, &[6, 16], t)),
                            el(labelled_ticks(
                                19,
                                20,
                                t.red,
                                &[],
                                &[(6, s("review")), (16, s("block"))],
                                t,
                            )),
                            el(bar(0.4, 8., t.accent_text, t.border_strong)),
                            el(big_figure("0.95", t)),
                            el(stat("tokens", "21k", t)),
                        ],
                    ))
                    .child(column(
                        320.,
                        vec![
                            el(section_header(
                                "A section",
                                Some(s("3 of 8")),
                                t,
                            )),
                            el(screen_title(
                                "A screen",
                                "The sentence under a screen's title.",
                                t,
                            )),
                            el(title("A title", Type::HEADING)
                                .text_color(t.text)),
                            el(label("A label", t)),
                            el(lead("A lead with `code`.", Type::LEAD, t)),
                            el(rule(t)),
                            el(key_values(
                                [
                                    (s("Model"), text("gpt-6.2-sol", Type::SMALL, t.text)),
                                    (s("Mode"), text("auto", Type::SMALL, t.text)),
                                ],
                                t,
                            )),
                        ],
                    ))
                    .child(column(
                        320.,
                        vec![
                            el(heading("Blocks", t)),
                            el(card(t).child(
                                div().p(sp(3.)).child("A card"),
                            )),
                            el(panel(3., t).child("A panel")),
                            el(band(t).child("A band")),
                            el(bubble(t).child("What the person wrote")),
                            el(notice(
                                Icon::Clock,
                                "Waiting for its turn",
                                t.accent_text,
                                Type::SMALL,
                                t,
                            )),
                            el(notice(
                                Icon::Failed,
                                "The run failed",
                                t.red,
                                Type::SMALL,
                                t,
                            )),
                            el(rail(
                                vec![
                                    el(div()
                                        .flex()
                                        .gap(sp(2.))
                                        .child(square(
                                            "1",
                                            SquareStyle::Filled(t.accent),
                                            t,
                                        ))
                                        .child("First")),
                                    el(div()
                                        .flex()
                                        .gap(sp(2.))
                                        .child(square(
                                            "2",
                                            SquareStyle::Quiet,
                                            t,
                                        ))
                                        .child("Second")),
                                ],
                                t,
                            )),
                        ],
                    ))
                    .child(column(
                        360.,
                        vec![
                            el(heading("Forms and a reply's blocks", t)),
                            el(field(&self.field, false, t)),
                            el(div()
                                .flex()
                                .items_center()
                                .gap(sp(3.))
                                .child(switch(true, t))
                                .child(switch(false, t))
                                .child(checkbox(true, false, t))
                                .child(checkbox(false, false, t))
                                .child(checkbox(true, true, t))),
                            el(table(
                                &[Align::Left, Align::Right],
                                vec![el("Name"), el("Count")],
                                vec![
                                    vec![el("retry.rs"), el("29")],
                                    vec![el("client.rs"), el("610")],
                                ],
                                t,
                            )),
                            el(code_block(
                                Some("rust"),
                                "fn main() {\n    println!(\"heiko\");\n}",
                                t,
                            )),
                            el(numbered_code_block(
                                Some("rust"),
                                "let wait = policy.delay(attempt);\nsleep(wait);",
                                Some(41),
                                t,
                            )),
                            el(marked_line(
                                "pub struct RetryPolicy {",
                                std::slice::from_ref(&(11..22)),
                                t,
                            )),
                            el(quote(vec![el("A quoted line.")], t)),
                            el(list_item("1.".into(), vec![el("An item")], t)),
                            el(md_heading(2, el("A heading"), t)),
                            el(hints(&[("\u{21b5}", "open"), ("esc", "close")], t)),
                            el(empty("Nothing here yet", t).py(sp(2.))),
                        ],
                    )),
            ))
    }

    fn scene(&self, name: &str, t: &Theme) -> AnyElement {
        match name {
            "issue" => self.issue(t),
            "tool-states" => self.tool_states(t),
            "inbox-ask" => self.inbox_ask(t),
            "inbox-land" => self.inbox_land(t),
            "inbox-done" => self.inbox_done(t),
            "new-run" => self.new_run(t),
            "issues-board" => self.issues_board(t),
            "issues-list" => self.issues_list(t),
            "repositories" => self.repositories(t),
            "constitution" => self.constitution(t),
            "memory" => self.memory(t),
            "mcp" => self.mcp(t),
            "phone-inbox" => self.phone_inbox(t),
            "phone-ask" => self.phone_ask(t),
            "phone-issue" => self.phone_issue(t),
            "phone-board" => self.phone_board(t),
            _ => self.kit(t),
        }
    }
}

impl Render for Gallery {
    fn render(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = theme(cx).clone();
        let t = &t;
        let (width, height) = self.frame;
        if let Some(name) = &self.scene {
            return div()
                .w(px(width))
                .h(px(height))
                .overflow_hidden()
                .font_family(SANS)
                .bg(t.panel)
                .child(self.scene(name, t))
                .into_any_element();
        }
        // Every scene, one under the other, under its board's name.
        let named = |name: &'static str, scene: AnyElement| {
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .gap(sp(2.))
                .child(heading(name, t).px(sp(3.)))
                .child(scene)
        };
        let desktop = SCENES
            .iter()
            .filter(|name| !name.starts_with("phone-"))
            .map(|name| {
                named(
                    name,
                    el(div()
                        .w(px(width))
                        .h(px(900.))
                        .overflow_hidden()
                        .child(self.scene(name, t))),
                )
            });
        let phones = div().flex().flex_shrink_0().gap(sp(6.)).children(
            SCENES
                .iter()
                .filter(|name| name.starts_with("phone-"))
                .map(|name| named(name, self.scene(name, t))),
        );
        div()
            .id("gallery")
            .w(px(width))
            .h(px(height))
            .overflow_y_scroll()
            .font_family(SANS)
            .bg(t.backdrop)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(sp(6.))
                    .py(sp(4.))
                    .children(desktop)
                    .child(phones),
            )
            .into_any_element()
    }
}

fn main() {
    let mut frame = (1440., 900.);
    let mut scene = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--frame" => {
                let raw = args.next().unwrap_or_default();
                let parsed = raw.split_once('x').and_then(|(w, h)| {
                    Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?))
                });
                match parsed {
                    Some(size) => frame = size,
                    None => {
                        eprintln!("--frame takes <width>x<height>");
                        std::process::exit(2);
                    }
                }
            }
            "--scene" => {
                let name = args.next().unwrap_or_default();
                if !SCENES.contains(&name.as_str()) {
                    eprintln!("--scene takes one of: {}", SCENES.join(", "));
                    std::process::exit(2);
                }
                scene = Some(name);
            }
            other => {
                eprintln!("unknown argument {other}");
                std::process::exit(2);
            }
        }
    }
    gpui_platform::application().with_assets(Assets).run(
        move |cx: &mut App| {
            heiko_ui_kit::init(cx);
            let bounds =
                Bounds::centered(None, size(px(frame.0), px(frame.1)), cx);
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                |_, cx| cx.new(|cx| Gallery::new(frame, scene.clone(), cx)),
            );
            if opened.is_ok() {
                cx.activate(true);
            } else {
                cx.quit();
            }
        },
    );
}
