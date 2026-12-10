//! Headless Rune layout, probe, and Hegel property tests for `heiko-ui-kit-rune`.

use hegel::{Generator, TestCase, generators as gs};
use heiko_terminal::{
    Color as TermColor,
    Cursor,
    CursorShape,
    Line,
    Rgb,
    Screen,
    Scroller,
    Style,
    TextRun,
    Underline,
};
use heiko_ui_data::{
    assets::Icon,
    probe::{ProbeRect, runs_out_rect},
    theme as data_theme,
};
use heiko_ui_kit_rune::{
    assets::{FONTS, State, icon, icon_svg, register_fonts, rune_icon},
    components::{
        BtnKind,
        BtnSize,
        ComposerLook,
        DiffKind,
        Hang,
        OutputLook,
        Phrase,
        QR_QUIET_MODULES,
        SquareLook,
        badge,
        bar,
        brand,
        btn,
        btn_disabled,
        change_counts,
        checkbox,
        code_block,
        composer_shell,
        content_panel,
        diff_line,
        feed,
        feed_card,
        feed_icon,
        feed_row,
        feed_said,
        file_head,
        match_line,
        message_box,
        output_line,
        panel,
        printed_qr_code,
        project_square,
        qr_code,
        qr_matrix,
        refusal_card,
        rule_link,
        side_row,
        side_section,
        sidebar,
        state_pill,
        status_icon,
        switch,
        tool_icon,
        top_bar,
        with_sentence,
        word,
    },
    input::{ComposerInput, FieldInput},
    prose,
    terminal::{terminal_grid, terminal_panel},
    theme::{IconSize, Theme, color, heiko_kit, sp},
};
use rune::{Color, Cx, El, Env, Runtime, TextEdit, col, row, text};

fn probe_rect(presented: [f32; 4]) -> ProbeRect {
    ProbeRect {
        x: presented[0],
        y: presented[1],
        width: presented[2],
        height: presented[3],
    }
}

fn assert_within_width<S: 'static>(
    rt: &Runtime<S>,
    keys: &[&str],
    viewport_width: f32,
) {
    let none: [(&str, ProbeRect); 0] = [];
    for &key in keys {
        let rect = rt
            .presented(key)
            .unwrap_or_else(|| panic!("expected presented element `{key}`"))
            .0;
        let pr = probe_rect(rect);
        assert!(
            pr.width > 0.0 && pr.height > 0.0,
            "element `{key}` had non-positive size: {pr:?}"
        );
        assert!(
            !runs_out_rect("box", pr, none, viewport_width),
            "element `{key}` ran out of viewport {viewport_width}pt: {pr:?}"
        );
    }
}

#[test]
fn all_icons_and_state_marks_produce_valid_svgs_and_viewboxes() {
    assert_eq!(FONTS.len(), 8);
    for bytes in FONTS {
        assert!(!bytes.is_empty());
    }
    for ic in Icon::ALL {
        let svg = icon_svg(ic);
        assert!(svg.starts_with("<svg"), "{ic:?}: {svg}");
        assert!(svg.ends_with("</svg>"), "{ic:?}: {svg}");
        let desc = rune_icon(ic);
        assert!(desc.view_box().is_some(), "invalid viewBox for {ic:?}");
    }
    for st in State::ALL {
        let svg = st.svg();
        assert!(svg.starts_with("<svg"), "{st:?}: {svg}");
        assert!(
            st.rune_icon().view_box().is_some(),
            "invalid viewBox for {st:?}"
        );
    }
}

#[test]
fn heiko_kit_follows_flat_printed_dark_invariants() {
    let t = Theme::heiko();
    let kit = heiko_kit();
    assert!(kit.dark);
    assert_eq!(kit.c.bg_accent, t.accent);
    assert_eq!(kit.c.layer_01, t.bg);
    assert_eq!(kit.c.bg_base, t.card);
    // Hard rule: warning fill must not be amber/orange/yellow; it uses blue_soft.
    assert_eq!(kit.c.warning.bg, t.blue_soft);
    assert_eq!(kit.c.danger.fg, t.red);
    assert_eq!(kit.c.success.fg, t.green);
    assert_eq!(kit.roles.code, Some(t.roles.code));
    assert_eq!(kit.roles.link, Some(t.roles.link));
}

#[test]
fn headless_buttons_disabled_verb_and_press_interaction() {
    #[derive(Default)]
    struct AppState {
        clicks: usize,
    }

    fn view(_: &AppState, _: &mut Cx<AppState>) -> El {
        let t = Theme::heiko();
        row()
            .w(640.0)
            .h(200.0)
            .padding(sp(4.0))
            .gap(sp(2.0))
            .fill(t.bg)
            .child(
                btn("Create project", BtnKind::Primary, BtnSize::Base, &t)
                    .key("btn-primary")
                    .on_press(|s: &mut AppState| s.clicks += 1),
            )
            .child(
                btn("Cancel", BtnKind::Secondary, BtnSize::Small, &t)
                    .key("btn-secondary"),
            )
            .child(
                btn("Details", BtnKind::Ghost, BtnSize::Medium, &t)
                    .key("btn-ghost"),
            )
            .child(
                btn("Delete", BtnKind::Danger, BtnSize::Touch, &t)
                    .key("btn-danger"),
            )
            .child(
                // Disabled button keeps its real action verb.
                btn_disabled(
                    "Create project",
                    BtnKind::Primary,
                    BtnSize::Base,
                    &t,
                )
                .key("btn-disabled")
                .on_press(|s: &mut AppState| s.clicks += 100),
            )
    }

    let mut rt = Runtime::new(
        AppState::default(),
        view,
        (640.0, 200.0),
        Env::new(true, 1.0),
    );
    register_fonts(&mut rt);
    rt.frame(0.0);

    assert_within_width(
        &rt,
        &[
            "btn-primary",
            "btn-secondary",
            "btn-ghost",
            "btn-danger",
            "btn-disabled",
        ],
        640.0,
    );

    let (px, py) = rt.find("btn-primary").expect("primary button hittable");
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.clicks, 1);

    // Disabled button must not fire its handler.
    let disabled_rect = rt.presented("btn-disabled").unwrap().0;
    let dx = disabled_rect[0] + disabled_rect[2] * 0.5;
    let dy = disabled_rect[1] + disabled_rect[3] * 0.5;
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.clicks, 1);
}

#[test]
fn headless_feed_sidebar_composer_and_cards_fit_without_overflow() {
    fn view(_: &(), _: &mut Cx<()>) -> El {
        let t = Theme::heiko();
        let side = sidebar(&t)
            .key("sidebar")
            .child(brand(&t))
            .child(side_section("Runs", &t))
            .child(
                side_row(
                    Some(status_icon(State::Working, &t)),
                    "Build Rune UI kit",
                    Some(badge("3", true, &t)),
                    true,
                    &t,
                )
                .key("side-row"),
            )
            .child(project_square("HK", SquareLook::Current, &t));

        let card_el = feed_card(false, Hang::Feed, &t)
            .key("feed-card")
            .child(file_head(
                "crates/heiko-ui-kit-rune/src/theme.rs",
                Some("+42".into()),
                true,
                &t,
            ))
            .child(match_line(
                12,
                "pub fn heiko_kit() -> rune_kit::Kit {",
                std::slice::from_ref(&(7..16)),
                &t,
            ))
            .child(diff_line(DiffKind::Added, "    kit.dark = true;", &t))
            .child(output_line(
                "test result: ok. 12 passed",
                OutputLook::Plain,
                &t,
            ));

        let refusal = refusal_card(
            "rm -rf /",
            rule_link("no-destructive-shell", &t),
            "Blocked destructive root command.",
            Some(bar(0.85, 6.0, t.red, t.bar_idle)),
            Hang::Feed,
            false,
            &t,
        )
        .key("refusal-card");

        let feed_el = feed(
            vec![
                message_box("Implement the Rune UI kit.", &t).key("msg-box"),
                feed_row(
                    feed_icon(tool_icon("grep", None), &t),
                    "grep",
                    "heiko_kit",
                    true,
                    Some(state_pill(
                        status_icon(State::Met, &t),
                        "12 hits",
                        &t,
                    )),
                    &t,
                )
                .key("feed-row"),
                card_el,
                refusal,
                feed_said(
                    prose::rich_prose(
                        "Updated `theme.rs` with **flat-printed** tokens.",
                        t.text,
                        &t,
                    ),
                    false,
                    &t,
                )
                .key("feed-said"),
            ],
            &t,
        );

        let sentence = with_sentence(
            [
                Phrase::Said("in".into()),
                Phrase::Word(word("heiko", &t)),
                Phrase::Said("with".into()),
                Phrase::Word(word("main", &t)),
            ],
            &t,
        );
        let composer = composer_shell(
            text("Ask heiko...").color(t.dim),
            sentence,
            vec![icon(Icon::Paperclip, IconSize::BASE, t.dim)],
            vec![btn("Send", BtnKind::Primary, BtnSize::Small, &t)],
            ComposerLook::Run,
            &t,
        )
        .key("composer");

        let main = content_panel(&t)
            .key("content-panel")
            .child(
                top_bar(&t)
                    .child(change_counts(18, 4, &t))
                    .child(switch(true, &t))
                    .child(checkbox(true, false, &t)),
            )
            .child(
                col()
                    .w_full()
                    .min_w(0.0)
                    .padding(sp(4.0))
                    .gap(sp(3.0))
                    .child(feed_el)
                    .child(panel(3.0, &t).key("panel").child(composer)),
            );

        row()
            .size(1200.0, 900.0)
            .fill(t.panel)
            .child(side)
            .child(main)
    }

    let mut rt = Runtime::new((), view, (1200.0, 900.0), Env::new(true, 1.0));
    register_fonts(&mut rt);
    rt.frame(0.0);

    assert_within_width(
        &rt,
        &[
            "sidebar",
            "side-row",
            "content-panel",
            "msg-box",
            "feed-row",
            "feed-card",
            "refusal-card",
            "feed-said",
            "panel",
            "composer",
        ],
        1200.0,
    );
}

#[test]
fn headless_markdown_syntax_prose_and_qr_code_render_within_bounds() {
    fn view(_: &(), _: &mut Cx<()>) -> El {
        let t = Theme::heiko();
        let md = "\
# Flat Printed UI

A paragraph with **bold**, *italic*, `inline_code`, and [a link](https://example.com).

> Quoted note with `code` inside.

- First item
- Second item

| Column | Value |
| :--- | ---: |
| Theme | Heiko |
| Tokens | 42 |

```rust
pub fn answer() -> u32 {
    42
}
```
";
        col()
            .w(390.0)
            .h(844.0)
            .padding(sp(3.0))
            .gap(sp(3.0))
            .fill(t.bg)
            .child(prose::markdown(md, t.text, &t).key("prose-md"))
            .child(
                code_block(Some("rust"), "let x = 1 + 2;", &t)
                    .key("code-block"),
            )
            .child(
                printed_qr_code("https://heiko.local/pair?t=abc123", 3.0, &t)
                    .expect("valid QR")
                    .key("qr"),
            )
    }

    let mut rt = Runtime::new((), view, (390.0, 844.0), Env::new(true, 1.0));
    register_fonts(&mut rt);
    rt.frame(0.0);

    assert_within_width(&rt, &["prose-md", "code-block", "qr"], 390.0);
}

#[test]
fn headless_terminal_snapshot_and_inputs_render_cleanly() {
    #[derive(Default)]
    struct InputState {
        name: TextEdit,
        secret: TextEdit,
        draft: TextEdit,
        submitted: bool,
    }

    fn sample_screen() -> Screen {
        let t = Theme::heiko();
        Screen {
            cols: 40,
            rows: 3,
            lines: vec![
                Line {
                    runs: vec![TextRun {
                        col: 0,
                        cells: 12,
                        text: "$ cargo test".into(),
                        style: Style {
                            fg: Some(TermColor::Palette(2)),
                            bold: true,
                            ..Style::default()
                        },
                    }],
                    wrapped: false,
                },
                Line {
                    runs: vec![
                        TextRun {
                            col: 0,
                            cells: 2,
                            text: "漢".into(),
                            style: Style {
                                fg: Some(TermColor::Rgb(Rgb {
                                    r: 0x86,
                                    g: 0xd5,
                                    b: 0xe6,
                                })),
                                ..Style::default()
                            },
                        },
                        TextRun {
                            col: 3,
                            cells: 2,
                            text: "ok".into(),
                            style: Style {
                                inverse: true,
                                underline: Underline::Single,
                                ..Style::default()
                            },
                        },
                    ],
                    wrapped: false,
                },
                Line::default(),
            ],
            cursor: Some(Cursor {
                col: 5,
                row: 1,
                shape: CursorShape::Block,
                visible: true,
                at_wide_tail: false,
            }),
            foreground: t.term.palette.foreground,
            background: t.term.palette.background,
        }
    }

    fn view(s: &InputState, _: &mut Cx<InputState>) -> El {
        let t = Theme::heiko();
        let screen = sample_screen();
        let scroller = Scroller::new(3);
        col()
            .w(600.0)
            .h(500.0)
            .padding(sp(4.0))
            .gap(sp(3.0))
            .fill(t.bg)
            .child(
                terminal_panel(&screen, Some(&scroller), &t.term, &t)
                    .key("term-panel"),
            )
            .child(
                FieldInput::new(&s.name)
                    .placeholder("Project name")
                    .on_edit(|s: &mut InputState| &mut s.name)
                    .on_submit(|s: &mut InputState, _| s.submitted = true)
                    .build(&t)
                    .key("field-name"),
            )
            .child(
                FieldInput::new(&s.secret)
                    .placeholder("API key")
                    .secret()
                    .mono()
                    .on_edit(|s: &mut InputState| &mut s.secret)
                    .build(&t)
                    .key("field-secret"),
            )
            .child(
                ComposerInput::new(&s.draft)
                    .placeholder("Write a message...")
                    .on_edit(|s: &mut InputState| &mut s.draft)
                    .on_submit(|s: &mut InputState, _| s.submitted = true)
                    .build(&t)
                    .key("composer-input"),
            )
    }

    let mut rt = Runtime::new(
        InputState::default(),
        view,
        (600.0, 500.0),
        Env::new(true, 1.0),
    );
    register_fonts(&mut rt);
    rt.frame(0.0);

    assert_within_width(
        &rt,
        &["term-panel", "field-name", "field-secret", "composer-input"],
        600.0,
    );
}

// ── Hegel property tests ──────────────────────────────────────────────────────

#[hegel::test(test_cases = 200)]
fn theme_color_conversion_roundtrips_srgb_bytes(tc: TestCase) {
    let raw: u32 = tc.draw(gs::integers::<u32>());
    let data_c = data_theme::Color::rgba(raw);
    let rune_c = color(data_c);

    assert!(rune_c.r.is_finite() && (0.0..=1.0).contains(&rune_c.r));
    assert!(rune_c.g.is_finite() && (0.0..=1.0).contains(&rune_c.g));
    assert!(rune_c.b.is_finite() && (0.0..=1.0).contains(&rune_c.b));
    assert!(rune_c.a.is_finite() && (0.0..=1.0).contains(&rune_c.a));

    let enc = |v: f32| (rune::color::srgb_encode(v) * 255.0).round() as u8;
    assert_eq!(enc(rune_c.r), data_c.red());
    assert_eq!(enc(rune_c.g), data_c.green());
    assert_eq!(enc(rune_c.b), data_c.blue());
    assert_eq!((rune_c.a * 255.0).round() as u8, data_c.alpha());
}

#[hegel::test(test_cases = 200)]
fn sp_is_strictly_monotonic_and_linear(tc: TestCase) {
    let a: i16 =
        tc.draw(gs::integers::<i16>().min_value(-1000).max_value(1000));
    let delta: u16 =
        tc.draw(gs::integers::<u16>().min_value(1).max_value(1000));
    let fa = f32::from(a) * 0.25;
    let fb = fa + f32::from(delta) * 0.25;

    assert!(
        sp(fa) < sp(fb),
        "sp({fa}) = {} not < sp({fb}) = {}",
        sp(fa),
        sp(fb)
    );
    assert!((sp(fa) - fa * 4.0).abs() < 1e-4);
    assert!((sp(fa + fb) - (sp(fa) + sp(fb))).abs() < 1e-3);
}

#[hegel::test(test_cases = 100)]
fn qr_matrix_geometry_is_square_and_matches_rendered_element(tc: TestCase) {
    let payload: String =
        tc.draw(gs::text().codec("ascii").min_size(1).max_size(64));
    let module_px: f32 =
        f32::from(tc.draw(gs::integers::<u8>().min_value(1).max_value(8)));

    let (width, dark) = qr_matrix(&payload).expect("short ASCII fits QR");
    assert!(width >= 21, "QR version 1 is at least 21×21, got {width}");
    assert_eq!(dark.len(), width * width);
    assert!(dark.iter().any(|&d| d), "QR must contain dark modules");
    assert!(dark.iter().any(|&d| !d), "QR must contain light modules");

    let expected_side = (width + QR_QUIET_MODULES * 2) as f32 * module_px;
    let payload_owned = payload.clone();
    let mut rt = Runtime::new(
        (payload_owned, module_px),
        |s: &(String, f32), _| {
            row().items_start().child(
                qr_code(&s.0, s.1, Color::BLACK, Color::WHITE)
                    .unwrap()
                    .key("qr"),
            )
        },
        (expected_side + 16.0, expected_side + 16.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let rect = rt.presented("qr").expect("qr presented").0;
    assert!((rect[2] - expected_side).abs() < 0.5);
    assert!((rect[3] - expected_side).abs() < 0.5);
}

#[hegel::test(test_cases = 80)]
fn arbitrary_terminal_screen_renders_without_panic(tc: TestCase) {
    let cols: u16 = tc.draw(gs::integers::<u16>().min_value(1).max_value(40));
    let rows: u16 = tc.draw(gs::integers::<u16>().min_value(1).max_value(12));

    let mut lines = Vec::with_capacity(usize::from(rows));
    for _ in 0..rows {
        let run_count: usize =
            tc.draw(gs::integers::<usize>().min_value(0).max_value(4));
        let mut runs = Vec::with_capacity(run_count);
        let mut next_col: u16 = 0;
        for _ in 0..run_count {
            if next_col >= cols {
                break;
            }
            let gap: u16 =
                tc.draw(gs::integers::<u16>().min_value(0).max_value(3));
            let col = next_col.saturating_add(gap);
            if col >= cols {
                break;
            }
            let max_cells = (cols - col).min(8);
            let cells: u16 = tc
                .draw(gs::integers::<u16>().min_value(1).max_value(max_cells));
            let ch = tc.draw(gs::sampled_from(vec!['a', 'Z', '0', '-', ' ']));
            let text: String =
                std::iter::repeat_n(ch, usize::from(cells)).collect();
            let fg_idx: Option<u8> =
                tc.draw(gs::optional(gs::integers::<u8>()));
            let bg_idx: Option<u8> =
                tc.draw(gs::optional(gs::integers::<u8>()));
            let bold: bool = tc.draw(gs::booleans());
            let italic: bool = tc.draw(gs::booleans());
            let inverse: bool = tc.draw(gs::booleans());
            let faint: bool = tc.draw(gs::booleans());
            let invisible: bool = tc.draw(gs::booleans());
            let strikethrough: bool = tc.draw(gs::booleans());
            let underline = if tc.draw(gs::booleans()) {
                Underline::Single
            } else {
                Underline::None
            };
            runs.push(TextRun {
                col,
                cells,
                text,
                style: Style {
                    fg: fg_idx.map(TermColor::Palette),
                    bg: bg_idx.map(TermColor::Palette),
                    bold,
                    faint,
                    italic,
                    underline,
                    strikethrough,
                    overline: false,
                    inverse,
                    invisible,
                    blink: false,
                },
            });
            next_col = col.saturating_add(cells);
        }
        let wrapped = tc.draw(gs::booleans());
        lines.push(Line { runs, wrapped });
    }

    let show_cursor = tc.draw(gs::booleans());
    let cursor = show_cursor.then(|| {
        let shape = tc.draw(
            gs::sampled_from(vec![
                CursorShape::Block,
                CursorShape::BlockHollow,
                CursorShape::Bar,
                CursorShape::Underline,
            ])
            .print_as_debug(),
        );
        Cursor {
            col: tc
                .draw(gs::integers::<u16>().min_value(0).max_value(cols - 1)),
            row: tc
                .draw(gs::integers::<u16>().min_value(0).max_value(rows - 1)),
            shape,
            visible: true,
            at_wide_tail: false,
        }
    });

    let t = Theme::heiko();
    let screen = Screen {
        cols,
        rows,
        lines,
        cursor,
        foreground: t.term.palette.foreground,
        background: t.term.palette.background,
    };

    let mut rt = Runtime::new(
        screen,
        |s: &Screen, _| {
            let t = Theme::heiko();
            col()
                .w(480.0)
                .h(320.0)
                .child(terminal_grid(s, &t.term).key("grid"))
                .child(terminal_panel(s, None, &t.term, &t).key("panel"))
        },
        (480.0, 320.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let g = rt.presented("grid").expect("grid presented").0;
    assert!(g[2] > 0.0 && g[3] > 0.0);
    let p = rt.presented("panel").expect("panel presented").0;
    assert!(p[2] > 0.0 && p[3] > 0.0);
    assert!(
        !runs_out_rect("box", probe_rect(p), [], 480.0),
        "terminal panel overflowed 480pt: {p:?}"
    );
}

#[test]
fn working_status_icon_animates_smoothly_and_keeps_base_footprint() {
    let svg = State::Working.svg();
    assert!(
        svg.contains("<circle") && svg.contains("<path"),
        "State::Working SVG should be the orbital comet spinner: {svg}"
    );
    assert!(
        !svg.contains("<rect"),
        "State::Working SVG should no longer be the static half-filled square: {svg}"
    );

    fn view(_: &(), _: &mut Cx<()>) -> El {
        let t = Theme::heiko();
        row()
            .center_y()
            .gap(8.0)
            .child(status_icon(State::Working, &t).key("working"))
            .child(status_icon(State::Met, &t).key("met"))
    }

    let mut rt = Runtime::new((), view, (200.0, 60.0), Env::new(true, 1.0));
    register_fonts(&mut rt);
    let wants_next = rt.frame(0.0);
    assert!(
        wants_next,
        "State::Working spinner must continuously request animation frames"
    );

    let working_rect = rt.presented("working").expect("working presented").0;
    let met_rect = rt.presented("met").expect("met presented").0;
    assert_eq!(
        (working_rect[2], working_rect[3]),
        (IconSize::BASE.0, IconSize::BASE.0),
        "working spinner must match IconSize::BASE footprint"
    );
    assert_eq!(
        (working_rect[2], working_rect[3]),
        (met_rect[2], met_rect[3]),
        "working spinner must match sibling status icon dimensions"
    );

    // Stepping frames and calling settle_all must never hang or lose layout.
    assert!(rt.frame(1.0 / 60.0));
    rt.settle_all();
    let _ = rt.frame(0.0);
    let settled_rect = rt.presented("working").expect("working after settle").0;
    assert_eq!(
        (settled_rect[2], settled_rect[3]),
        (IconSize::BASE.0, IconSize::BASE.0)
    );

    // Under reduced motion, the spinner holds its calm pose without continuous frames.
    let mut reduced =
        Runtime::new((), view, (200.0, 60.0), Env::new(true, 1.0));
    register_fonts(&mut reduced);
    reduced.set_system_reduced_motion(true);
    let _ = reduced.frame(0.0);
    let reduced_wants_next = reduced.frame(1.0 / 60.0);
    assert!(
        !reduced_wants_next,
        "working spinner must hold still under reduced motion"
    );
    let reduced_rect = reduced
        .presented("working")
        .expect("working under reduced motion")
        .0;
    assert_eq!(
        (reduced_rect[2], reduced_rect[3]),
        (IconSize::BASE.0, IconSize::BASE.0)
    );
}

#[test]
fn multi_file_diff_left_rule_strip_and_status_dot_render_without_overflow() {
    use heiko_ui_kit_rune::{
        components::{attention_dot, left_rule_strip, status_dot},
        diff::{
            DiffFileView,
            file_diff_card,
            multi_file_diff,
            parse_files,
            unified_diff,
        },
        theme::size,
    };

    const PATCH: &str = "\
diff --git a/crates/heiko-ai/src/retry.rs b/crates/heiko-ai/src/retry.rs
--- a/crates/heiko-ai/src/retry.rs
+++ b/crates/heiko-ai/src/retry.rs
@@ -27,4 +27,5 @@ impl RetryPolicy {
 pub fn delay(&self, attempt: u32, hint: Option<Duration>) -> Duration {
-    self.base * attempt
+    hint.unwrap_or_else(|| self.base * 2u32.pow(attempt.min(6))).min(self.max_delay)
 }
diff --git a/crates/heiko-ai/tests/retry_after.rs b/crates/heiko-ai/tests/retry_after.rs
new file mode 100644
--- /dev/null
+++ b/crates/heiko-ai/tests/retry_after.rs
@@ -0,0 +1,3 @@
+#[test]
+fn honors_seconds() {
+}
";

    for (width, height) in [(1200.0_f32, 900.0_f32), (390.0_f32, 844.0_f32)] {
        let mut rt = Runtime::new(
            width,
            |&w: &f32, _| {
                let t = Theme::heiko();
                let parsed = parse_files(PATCH);
                let entries = [
                    DiffFileView::with_attribution(&parsed[0], "retry-after"),
                    DiffFileView::new(&parsed[1]),
                ];
                col()
                    .w(w)
                    .padding(sp(3.0))
                    .gap(sp(3.0))
                    .fill(t.bg)
                    .child(
                        row()
                            .gap(sp(2.0))
                            .child(status_dot(t.red, &t).key("conflict-dot"))
                            .child(attention_dot(&t).key("attention-dot")),
                    )
                    .child(
                        left_rule_strip(
                            t.red,
                            text("Conflict in crates/heiko-ai/src/retry.rs (auth-fix × ui-cards)")
                                .color(t.text)
                                .wrap(),
                            &t,
                        )
                        .key("conflict-strip"),
                    )
                    .child(multi_file_diff(&entries, &t).key("multi-diff"))
                    .child(
                        file_diff_card(entries[0], &t).key("single-file-card"),
                    )
                    .child(
                        unified_diff(
                            "@@ -1,2 +1,2 @@\n-let old = 1;\n+let new = 2;\n",
                            Some("src/lib.rs"),
                            &t,
                        )
                        .key("single-unified"),
                    )
            },
            (width, height),
            Env::new(true, 1.0),
        );
        register_fonts(&mut rt);
        rt.frame(0.0);

        assert_within_width(
            &rt,
            &[
                "conflict-dot",
                "attention-dot",
                "conflict-strip",
                "multi-diff",
                "single-file-card",
                "single-unified",
            ],
            width,
        );

        let dot_a = rt.presented("conflict-dot").unwrap().0;
        let dot_b = rt.presented("attention-dot").unwrap().0;
        assert_eq!((dot_a[2], dot_a[3]), (size::DOT, size::DOT));
        assert_eq!((dot_a[2], dot_a[3]), (dot_b[2], dot_b[3]));

        let texts: Vec<String> =
            rt.elements().into_iter().filter_map(|e| e.text).collect();
        assert!(
            texts.iter().any(|s| s.contains("@@ -27,4 +27,5 @@")),
            "hunk header should render: {texts:?}"
        );
        assert!(
            texts.iter().any(|s| s == "retry-after"),
            "run attribution should render: {texts:?}"
        );
    }
}

#[hegel::test(test_cases = 60)]
fn arbitrary_unified_diffs_render_within_phone_and_desktop_bounds(
    tc: TestCase,
) {
    use heiko_ui_kit_rune::diff::unified_diff;

    let file_count = tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
    let width = tc.draw(gs::sampled_from(vec![390.0_f32, 1200.0_f32]));
    let mut patch = String::new();
    for idx in 0..file_count {
        let lines_n =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(8));
        let mut body = String::new();
        let (mut old_n, mut new_n) = (0usize, 0usize);
        for _ in 0..lines_n {
            let content =
                tc.draw(gs::text().codec("ascii").min_size(0).max_size(96));
            let clean = content.replace(['\n', '\r'], " ");
            match tc.draw(gs::integers::<u8>().max_value(2)) {
                0 => {
                    body.push_str(&format!(" {clean}\n"));
                    old_n += 1;
                    new_n += 1;
                }
                1 => {
                    body.push_str(&format!("+{clean}\n"));
                    new_n += 1;
                }
                _ => {
                    body.push_str(&format!("-{clean}\n"));
                    old_n += 1;
                }
            }
        }
        patch.push_str(&format!(
            "diff --git a/src/mod_{idx}.rs b/src/mod_{idx}.rs\n--- a/src/mod_{idx}.rs\n+++ b/src/mod_{idx}.rs\n@@ -1,{old_n} +1,{new_n} @@\n{body}"
        ));
    }

    let mut rt = Runtime::new(
        (patch, width),
        |(p, w): &(String, f32), _| {
            let t = Theme::heiko();
            col()
                .w(*w)
                .padding(sp(2.0))
                .child(unified_diff(p, Some("src/lib.rs"), &t).key("diff"))
        },
        (width, 900.0),
        Env::new(true, 1.0),
    );
    register_fonts(&mut rt);
    rt.frame(0.0);
    assert_within_width(&rt, &["diff"], width);
}

#[test]
fn metadata_only_diff_cards_render_summaries_on_desktop_and_phone() {
    use heiko_ui_kit_rune::diff::{file_diffs, parse_files};

    const PATCH: &str = "\
diff --git a/scripts/run.sh b/scripts/run.sh
old mode 100644
new mode 100755
diff --git a/empty.txt b/empty.txt
new file mode 100644
diff --git a/link b/link
old mode 100644
new mode 120000
";
    let parsed = parse_files(PATCH);
    assert_eq!(parsed.len(), 3);

    for (width, height) in [(1200.0_f32, 900.0_f32), (390.0_f32, 844.0_f32)] {
        let mut rt = Runtime::new(
            (parsed.clone(), width),
            |(files, w): &(Vec<heiko_ui_kit_rune::diff::FileDiff>, f32), _| {
                let t = Theme::heiko();
                col()
                    .w(*w)
                    .padding(sp(2.0))
                    .child(file_diffs(files, &t).key("meta-diffs"))
            },
            (width, height),
            Env::new(true, 1.0),
        );
        register_fonts(&mut rt);
        rt.frame(0.0);
        assert_within_width(&rt, &["meta-diffs"], width);

        let texts: Vec<String> =
            rt.elements().into_iter().filter_map(|e| e.text).collect();
        assert!(
            texts
                .iter()
                .any(|s| s == "mode 100644 → 100755 (executable)"),
            "expected chmod summary at {width}pt: {texts:?}"
        );
        assert!(
            texts.iter().any(|s| s == "Empty file added"),
            "expected empty added file summary at {width}pt: {texts:?}"
        );
        assert!(
            texts.iter().any(|s| s == "mode 100644 → 120000 (symlink)"),
            "expected symlink summary at {width}pt: {texts:?}"
        );
        assert!(
            !texts.iter().any(|s| s == "No line changes."),
            "metadata-only changes must not show 'No line changes.' at {width}pt: {texts:?}"
        );
    }
}
