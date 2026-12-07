//! Flat-printed ADR 0057 / ADR 0075 screen views for Heiko's Rune shell.

use std::borrow::Cow;

use heiko_ui_data::theme::{
    Color as TokenColor,
    Face,
    Palette,
    REM,
    Type,
    control,
    radius,
    size,
    sp_rems,
};
use rune::{
    Color,
    El,
    GrowthSpec,
    ScrollSpec,
    TextStyle,
    col,
    edit_access,
    el,
    hairline,
    row,
    text,
    text_input,
};

use crate::state::{
    RunStatus,
    RuneShellState,
    ShellAction,
    ShellLayout,
    ShellRoute,
    SpineStep,
    SpineStepState,
    TranscriptItem,
};

/// Converts a Heiko sRGB design token color into Rune's linear sRGB [`Color`].
pub(crate) fn color(c: TokenColor) -> Color {
    Color {
        r: rune::color::srgb_decode(f32::from(c.red()) / 255.0),
        g: rune::color::srgb_decode(f32::from(c.green()) / 255.0),
        b: rune::color::srgb_decode(f32::from(c.blue()) / 255.0),
        a: f32::from(c.alpha()) / 255.0,
    }
}

/// Converts a Heiko [`Type`] token into a Rune [`TextStyle`].
pub(crate) fn text_style(t: Type) -> TextStyle {
    let weight = t.weight.map_or(400.0, |w| w.0);
    let mut style = TextStyle::new(t.size, weight);
    if t.face == Face::Mono {
        style = style.mono();
    }
    if let Some(lh) = t.line_height {
        style = style.lh(t.size * lh);
    }
    style
}

/// Spacing in points derived from `heiko_ui_data::theme::sp_rems`.
pub(crate) const fn sp(steps: f32) -> f32 {
    sp_rems(steps) * REM
}

/// Formats token counts compactly (e.g., `184k`, `1M`) with no dollar amounts.
pub(crate) fn format_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        let whole = tokens / 1_000_000;
        let rem = (tokens % 1_000_000) / 100_000;
        if rem == 0 {
            format!("{whole}M")
        } else {
            format!("{whole}.{rem}M")
        }
    } else if tokens >= 1_000 {
        format!("{}k", tokens / 1_000)
    } else {
        tokens.to_string()
    }
}

/// Renders the active route inside the shell's main content panel.
pub fn render_screen(s: &RuneShellState, layout: ShellLayout) -> El {
    match &s.route {
        ShellRoute::Inbox => inbox_screen(s, layout),
        ShellRoute::NewRun => new_run_screen(s, layout),
        ShellRoute::Run(run_id) => run_screen(s, run_id, layout),
        ShellRoute::History => history_screen(s, layout),
        ShellRoute::Models => models_screen(s, layout),
        ShellRoute::Plugins => plugins_screen(s, layout),
        ShellRoute::Repositories => repositories_screen(s, layout),
        ShellRoute::Setup => setup_screen(layout),
        ShellRoute::Pairing => pairing_screen(layout),
    }
}

fn page_shell(layout: ShellLayout, title: &str, body: El) -> El {
    let p = Palette::HEIKO;
    let pad_x = if layout.is_phone() { sp(4.0) } else { sp(6.0) };
    let pad_y = if layout.is_phone() { sp(4.0) } else { sp(5.0) };
    let heading_type = if layout.is_phone() {
        Type::PHONE_TITLE
    } else {
        Type::HEADING
    };

    col()
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                .w_full()
                .min_w(0.0)
                .px(pad_x)
                .py(pad_y)
                .gap(sp(4.0))
                .child(
                    text(title)
                        .font(text_style(heading_type))
                        .color(color(p.bright))
                        .truncate(),
                )
                .child(hairline(color(p.rule)).w_full())
                .child(body),
        )
}

fn status_color(status: RunStatus) -> Color {
    let p = Palette::HEIKO;
    match status {
        RunStatus::Running => color(p.roles.live),
        RunStatus::Waiting => color(p.roles.waiting),
        RunStatus::Done => color(p.muted),
        RunStatus::Failed => color(p.red),
        RunStatus::Stopped => color(p.dim),
    }
}

fn inbox_screen(s: &RuneShellState, layout: ShellLayout) -> El {
    let p = Palette::HEIKO;
    let mut list = col().w_full().min_w(0.0).gap(sp(2.0));

    if s.inbox.is_empty() {
        list = list.child(
            text("All caught up.")
                .font(text_style(Type::BODY))
                .color(color(p.muted)),
        );
    } else {
        for item in &s.inbox {
            let run_id = item.run_id.clone();
            let row_key = format!("inbox-item-{}", item.id);
            let card = col()
                .key(row_key)
                .role("button")
                .label(item.title.clone())
                .focusable(true)
                .w_full()
                .min_w(0.0)
                .px(sp(3.5))
                .py(sp(3.0))
                .gap(sp(1.5))
                .radius(radius::CARD)
                .fill(color(p.card))
                .border(size::LINE, color(p.border))
                .on_press(move |state: &mut RuneShellState| {
                    state.apply(ShellAction::Navigate(ShellRoute::Run(
                        run_id.clone(),
                    )));
                })
                .child(
                    row()
                        .w_full()
                        .min_w(0.0)
                        .items_center()
                        .justify_between()
                        .gap(sp(2.0))
                        .child(
                            row()
                                .grow(1.0)
                                .min_w(0.0)
                                .items_center()
                                .gap(sp(2.0))
                                .child(
                                    el().size(size::DOT, size::DOT)
                                        .radius(radius::FULL)
                                        .fill(status_color(item.status)),
                                )
                                .child(
                                    text(&item.title)
                                        .font(text_style(Type::ENTRY))
                                        .color(color(p.text))
                                        .truncate(),
                                ),
                        )
                        .child(
                            text(item.status.label())
                                .font(text_style(Type::COUNT))
                                .color(status_color(item.status)),
                        ),
                )
                .child(
                    text(&item.summary)
                        .font(text_style(Type::CAPTION))
                        .color(color(p.muted))
                        .wrap(),
                );
            list = list.child(card);
        }
    }

    page_shell(layout, "Inbox", list)
}

fn new_run_screen(s: &RuneShellState, layout: ShellLayout) -> El {
    let p = Palette::HEIKO;
    let pad_x = if layout.is_phone() { sp(4.0) } else { sp(6.0) };
    let pad_y = if layout.is_phone() { sp(4.0) } else { sp(6.0) };

    let mut recent = col().w_full().min_w(0.0).gap(sp(1.5));
    for run in s.runs.iter().take(4) {
        let run_id = run.id.clone();
        recent = recent.child(
            row()
                .key(format!("recent-run-{}", run.id))
                .role("button")
                .label(run.title.clone())
                .focusable(true)
                .w_full()
                .min_w(0.0)
                .min_h(control::MEDIUM)
                .px(sp(3.0))
                .py(sp(2.0))
                .items_center()
                .justify_between()
                .gap(sp(2.0))
                .radius(radius::CONTROL)
                .fill(color(p.card))
                .border(size::LINE, color(p.border))
                .on_press(move |state: &mut RuneShellState| {
                    state.apply(ShellAction::Navigate(ShellRoute::Run(
                        run_id.clone(),
                    )));
                })
                .child(
                    text(&run.title)
                        .font(text_style(Type::CONTROL))
                        .color(color(p.text))
                        .truncate(),
                )
                .child(
                    text(run.status.label())
                        .font(text_style(Type::COUNT))
                        .color(status_color(run.status)),
                ),
        );
    }

    col()
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .px(pad_x)
        .py(pad_y)
        .gap(sp(4.0))
        .child(
            text("New run")
                .font(text_style(if layout.is_phone() {
                    Type::PHONE_TITLE
                } else {
                    Type::PAGE_TITLE
                }))
                .color(color(p.bright))
                .truncate(),
        )
        .child(composer_bar(s, layout, "Start run", true))
        .child(
            col()
                .w_full()
                .min_w(0.0)
                .gap(sp(2.0))
                .child(
                    text("Recent runs")
                        .font(text_style(Type::LABEL))
                        .color(color(p.muted)),
                )
                .child(recent),
        )
}

fn run_screen(s: &RuneShellState, run_id: &str, layout: ShellLayout) -> El {
    let p = Palette::HEIKO;
    let Some(run) = s.runs.iter().find(|r| r.id == run_id) else {
        return page_shell(
            layout,
            "Run not found",
            text("Select a run from the sidebar or start a new run.")
                .font(text_style(Type::BODY))
                .color(color(p.muted)),
        );
    };

    let pad_x = if layout.is_phone() { sp(3.0) } else { sp(5.0) };
    let target_id = run.id.clone();
    let target_id_for_build = run.id.clone();
    let row_count = run.transcript.len();

    let header = row()
        .w_full()
        .min_w(0.0)
        .px(pad_x)
        .py(sp(3.0))
        .items_center()
        .justify_between()
        .gap(sp(2.0))
        .border_sides([0.0, 0.0, 0.0, size::LINE], color(p.hairline))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(sp(0.5))
                .child(
                    text(&run.title)
                        .font(text_style(Type::SUBTITLE))
                        .color(color(p.bright))
                        .truncate(),
                )
                .child(
                    text(format!(
                        "{} · {} · {} / {} tokens",
                        run.repository,
                        run.branch,
                        format_tokens(run.tokens_used),
                        format_tokens(run.token_budget),
                    ))
                    .font(text_style(Type::CAPTION))
                    .color(color(p.muted))
                    .truncate(),
                ),
        )
        .child(
            row()
                .items_center()
                .gap(sp(2.0))
                .child(
                    text(run.status.label())
                        .font(text_style(Type::COUNT))
                        .color(status_color(run.status)),
                )
                .child(
                    el().key("run-stop-btn")
                        .role("button")
                        .label("Stop")
                        .focusable(true)
                        .disabled(run.status != RunStatus::Running)
                        .h(size::BUTTON_SMALL)
                        .px(sp(2.5))
                        .center()
                        .radius(radius::CONTROL)
                        .fill(color(p.card))
                        .border(size::LINE, color(p.border_strong))
                        .on_press(|state: &mut RuneShellState| {
                            state.apply(ShellAction::StopActiveRun);
                        })
                        .child(
                            text("Stop").font(text_style(Type::LABEL)).color(
                                if run.status == RunStatus::Running {
                                    color(p.red)
                                } else {
                                    color(p.dim)
                                },
                            ),
                        ),
                ),
        );

    let feed = col()
        .key("run-transcript-scroll")
        .w_full()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .px(pad_x)
        .py(sp(3.0))
        .scroll(ScrollSpec { stick_bottom: true })
        .child(
            col()
                .key("run-transcript-rows")
                .w_full()
                .min_w(0.0)
                .gap(sp(2.5))
                .growth(GrowthSpec::default())
                .virtual_rows(
                    row_count,
                    56.0,
                    move |state: &RuneShellState, idx| {
                        state
                            .runs
                            .iter()
                            .find(|r| r.id == target_id)
                            .and_then(|r| r.transcript.get(idx))
                            .map(|item| Cow::Borrowed(item.id()))
                            .unwrap_or_else(|| Cow::Owned(format!("row-{idx}")))
                    },
                    move |state: &RuneShellState, idx| {
                        state
                            .runs
                            .iter()
                            .find(|r| r.id == target_id_for_build)
                            .and_then(|r| r.transcript.get(idx))
                            .map(render_transcript_item)
                            .unwrap_or_else(el)
                    },
                ),
        );

    let composer_wrap = col()
        .w_full()
        .min_w(0.0)
        .px(pad_x)
        .py(sp(3.0))
        .border_sides([0.0, size::LINE, 0.0, 0.0], color(p.hairline))
        .child(composer_bar(s, layout, "Send", false));

    col()
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .child(header)
        .child(feed)
        .child(composer_wrap)
}

fn render_transcript_item(item: &TranscriptItem) -> El {
    let p = Palette::HEIKO;
    match item {
        TranscriptItem::User { author, body, .. } => col()
            .w_full()
            .min_w(0.0)
            .px(sp(3.5))
            .py(sp(3.0))
            .gap(sp(1.0))
            .radius(radius::BUBBLE)
            .fill(color(p.card))
            .border(size::LINE, color(p.border))
            .child(
                text(author)
                    .font(text_style(Type::LABEL))
                    .color(color(p.muted)),
            )
            .child(
                text(body)
                    .font(text_style(Type::MESSAGE))
                    .color(color(p.text))
                    .wrap(),
            ),
        TranscriptItem::Assistant { agent, body, .. } => col()
            .w_full()
            .min_w(0.0)
            .py(sp(1.5))
            .gap(sp(1.0))
            .child(
                text(agent)
                    .font(text_style(Type::LABEL))
                    .color(color(p.roles.agent)),
            )
            .child(
                text(body)
                    .font(text_style(Type::PROSE))
                    .color(color(p.text))
                    .wrap(),
            ),
        TranscriptItem::Step { step, .. } => render_spine_step(step),
    }
}

/// Renders one ADR 0060 / ADR 0074 spine row: numbered square, verb, subject, receipt.
fn render_spine_step(step: &SpineStep) -> El {
    let p = Palette::HEIKO;
    let verb_color = color(p.roles.kind(step.kind));
    let (bg, border, state_badge) = match step.state {
        SpineStepState::Refused => (
            color(p.danger_surface),
            color(p.danger_edge),
            Some(("refused", color(p.red))),
        ),
        SpineStepState::Failed => (
            color(p.danger_surface),
            color(p.red_border),
            Some(("failed", color(p.red))),
        ),
        SpineStepState::WaitsOnYou => (
            color(p.card),
            color(p.accent_border),
            Some(("waiting", color(p.roles.waiting))),
        ),
        SpineStepState::Running => (
            color(p.well),
            color(p.border),
            Some(("running", color(p.roles.live))),
        ),
        SpineStepState::Stopped => (
            color(p.well),
            color(p.border),
            Some(("stopped", color(p.dim))),
        ),
        SpineStepState::Done => (color(p.well), color(p.border), None),
    };

    let mut right = row().items_center().gap(sp(2.0));
    if !step.receipt.is_empty() {
        right = right.child(
            text(&step.receipt)
                .font(text_style(Type::NUM))
                .color(color(p.muted))
                .truncate(),
        );
    }
    if let Some((badge_text, badge_color)) = state_badge {
        right = right.child(
            text(badge_text)
                .font(text_style(Type::COUNT))
                .color(badge_color),
        );
    }

    row()
        .w_full()
        .min_w(0.0)
        .min_h(size::FEED_ROW)
        .px(sp(2.5))
        .py(sp(1.5))
        .items_center()
        .justify_between()
        .gap(sp(2.0))
        .radius(radius::BOX)
        .fill(bg)
        .border(size::LINE, border)
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .items_center()
                .gap(sp(2.0))
                .child(
                    el().size(size::STEP, size::STEP)
                        .center()
                        .radius(radius::SMALL)
                        .fill(color(p.raised))
                        .border(size::LINE, color(p.border_strong))
                        .child(
                            text(step.index.to_string())
                                .font(text_style(Type::COUNT))
                                .color(color(p.text_soft)),
                        ),
                )
                .child(
                    text(&step.verb)
                        .font(text_style(Type::TOOL))
                        .color(verb_color),
                )
                .child(
                    text(&step.subject)
                        .font(text_style(Type::PATH))
                        .color(color(p.text_soft))
                        .truncate(),
                ),
        )
        .child(right)
}

/// Composer input with `/` slash command popover and real-verb submit button.
fn composer_bar(
    s: &RuneShellState,
    layout: ShellLayout,
    submit_verb: &'static str,
    large: bool,
) -> El {
    let p = Palette::HEIKO;
    let can_submit = !s.composer.text.trim().is_empty();
    let suggestions = s.slash_suggestions();

    let mut container = col().w_full().min_w(0.0).gap(sp(2.0));

    if !suggestions.is_empty() {
        let mut popover = col()
            .key("slash-popover")
            .w_full()
            .min_w(0.0)
            .p_all(sp(2.0))
            .gap(sp(1.0))
            .radius(radius::BOX)
            .fill(color(p.raised))
            .border(size::LINE, color(p.border_strong));

        for cmd in suggestions {
            let cmd_name = cmd.name.to_owned();
            popover = popover.child(
                row()
                    .key(format!("slash-{}", cmd.name.trim_start_matches('/')))
                    .role("button")
                    .label(cmd.name)
                    .focusable(true)
                    .w_full()
                    .min_w(0.0)
                    .min_h(size::ROW)
                    .px(sp(2.5))
                    .py(sp(1.5))
                    .items_center()
                    .justify_between()
                    .gap(sp(2.0))
                    .radius(radius::CONTROL)
                    .fill(color(p.card))
                    .on_press(move |state: &mut RuneShellState| {
                        state.apply(ShellAction::ApplySlashCommand(
                            cmd_name.clone(),
                        ));
                    })
                    .child(
                        text(cmd.hint)
                            .font(text_style(Type::TOOL))
                            .color(color(p.accent_text))
                            .truncate(),
                    )
                    .child(
                        text(cmd.summary)
                            .font(text_style(Type::CAPTION))
                            .color(color(p.muted))
                            .truncate(),
                    ),
            );
        }
        container = container.child(popover);
    }

    let field_style = text_style(if large {
        Type::COMPOSER_LARGE
    } else {
        Type::COMPOSER
    });
    let field = text_input(&s.composer, field_style)
        .key("composer-input")
        .label("Prompt")
        .w_full()
        .min_w(0.0)
        .min_h(if large {
            size::COMPOSER_NEW
        } else {
            control::MEDIUM
        })
        .color(color(p.text))
        .placeholder(
            "Ask heiko to work on a task, or type / for commands",
            color(p.dim),
        )
        .on_edit(edit_access(|state: &mut RuneShellState| {
            &mut state.composer
        }))
        .on_submit(|state: &mut RuneShellState, _tx| {
            state.apply(ShellAction::SubmitPrompt);
        });

    let btn_h = if layout.is_phone() {
        size::BUTTON_TOUCH
    } else {
        size::BUTTON_MEDIUM
    };
    let submit_btn = el()
        .key("composer-submit")
        .role("button")
        .label(submit_verb)
        .focusable(true)
        .disabled(!can_submit)
        .h(btn_h)
        .px(sp(3.5))
        .center()
        .radius(radius::CONTROL)
        .fill(if can_submit {
            color(p.roles.primary)
        } else {
            color(p.raised)
        })
        .on_press(|state: &mut RuneShellState| {
            state.apply(ShellAction::SubmitPrompt);
        })
        .child(text(submit_verb).font(text_style(Type::CONTROL)).color(
            if can_submit {
                color(p.roles.on_primary)
            } else {
                color(p.dim)
            },
        ));

    let box_el = col()
        .w_full()
        .min_w(0.0)
        .p_all(sp(3.0))
        .gap(sp(2.5))
        .radius(radius::BUBBLE)
        .fill(color(p.card))
        .border(size::LINE, color(p.border_strong))
        .child(field)
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .items_center()
                .justify_between()
                .gap(sp(2.0))
                .child(
                    text("/ commands · Ctrl+K search")
                        .font(text_style(Type::CAPTION))
                        .color(color(p.dim))
                        .truncate(),
                )
                .child(submit_btn),
        );

    container.child(box_el)
}

fn history_screen(s: &RuneShellState, layout: ShellLayout) -> El {
    let p = Palette::HEIKO;
    let mut rows = col().w_full().min_w(0.0).gap(sp(2.0));

    for run in &s.runs {
        let run_id = run.id.clone();
        rows = rows.child(
            row()
                .key(format!("history-run-{}", run.id))
                .role("button")
                .label(run.title.clone())
                .focusable(true)
                .w_full()
                .min_w(0.0)
                .min_h(size::TABLE_ROW)
                .px(sp(3.5))
                .py(sp(2.5))
                .items_center()
                .justify_between()
                .gap(sp(2.0))
                .radius(radius::CARD)
                .fill(color(p.card))
                .border(size::LINE, color(p.border))
                .on_press(move |state: &mut RuneShellState| {
                    state.apply(ShellAction::Navigate(ShellRoute::Run(
                        run_id.clone(),
                    )));
                })
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(sp(0.5))
                        .child(
                            text(&run.title)
                                .font(text_style(Type::ENTRY))
                                .color(color(p.text))
                                .truncate(),
                        )
                        .child(
                            text(format!(
                                "{} · {} · {}",
                                run.repository, run.branch, run.model
                            ))
                            .font(text_style(Type::CAPTION))
                            .color(color(p.muted))
                            .truncate(),
                        ),
                )
                .child(
                    text(format!(
                        "{} · {}",
                        format_tokens(run.tokens_used),
                        run.status.label()
                    ))
                    .font(text_style(Type::NUM))
                    .color(status_color(run.status)),
                ),
        );
    }

    page_shell(layout, "History", rows)
}

fn models_screen(s: &RuneShellState, layout: ShellLayout) -> El {
    let p = Palette::HEIKO;
    let mut rows = col().w_full().min_w(0.0).gap(sp(2.0));

    for model in &s.models {
        let id = model.id.clone();
        rows = rows.child(
            row()
                .key(format!("model-{}", model.id))
                .role("button")
                .label(model.name.clone())
                .focusable(true)
                .w_full()
                .min_w(0.0)
                .min_h(size::SETTING_ROW)
                .px(sp(3.5))
                .py(sp(2.5))
                .items_center()
                .justify_between()
                .gap(sp(2.0))
                .radius(radius::CARD)
                .fill(if model.active {
                    color(p.raised)
                } else {
                    color(p.card)
                })
                .border(
                    size::LINE,
                    if model.active {
                        color(p.accent_border)
                    } else {
                        color(p.border)
                    },
                )
                .on_press(move |state: &mut RuneShellState| {
                    state.apply(ShellAction::ActivateModel(id.clone()));
                })
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(sp(0.5))
                        .child(
                            text(&model.name)
                                .font(text_style(Type::ENTRY))
                                .color(color(p.text))
                                .truncate(),
                        )
                        .child(
                            text(format!(
                                "{} · {} context",
                                model.provider,
                                format_tokens(model.context_tokens)
                            ))
                            .font(text_style(Type::CAPTION))
                            .color(color(p.muted))
                            .truncate(),
                        ),
                )
                .child(
                    text(if model.active { "active" } else { "select" })
                        .font(text_style(Type::LABEL))
                        .color(if model.active {
                            color(p.accent_text)
                        } else {
                            color(p.muted)
                        }),
                ),
        );
    }

    page_shell(layout, "Models", rows)
}

fn plugins_screen(s: &RuneShellState, layout: ShellLayout) -> El {
    let p = Palette::HEIKO;
    let mut rows = col().w_full().min_w(0.0).gap(sp(2.0));

    for plugin in &s.plugins {
        let name = plugin.name.clone();
        let accent = p
            .roles
            .plugin_with(&plugin.name, plugin.accent)
            .unwrap_or(p.accent_text);
        rows = rows.child(
            row()
                .key(format!("plugin-{}", plugin.name))
                .role("button")
                .label(plugin.name.clone())
                .focusable(true)
                .w_full()
                .min_w(0.0)
                .min_h(size::SETTING_ROW)
                .px(sp(3.5))
                .py(sp(2.5))
                .items_center()
                .justify_between()
                .gap(sp(2.0))
                .radius(radius::CARD)
                .fill(color(p.card))
                .border(size::LINE, color(p.border))
                .on_press(move |state: &mut RuneShellState| {
                    state.apply(ShellAction::TogglePlugin(name.clone()));
                })
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(sp(0.5))
                        .child(
                            text(&plugin.name)
                                .font(text_style(Type::NAME))
                                .color(color(accent))
                                .truncate(),
                        )
                        .child(
                            text(&plugin.summary)
                                .font(text_style(Type::CAPTION))
                                .color(color(p.muted))
                                .wrap(),
                        ),
                )
                .child(
                    text(if plugin.enabled { "on" } else { "off" })
                        .font(text_style(Type::COUNT))
                        .color(if plugin.enabled {
                            color(p.roles.live)
                        } else {
                            color(p.dim)
                        }),
                ),
        );
    }

    page_shell(layout, "Plugins", rows)
}

fn repositories_screen(s: &RuneShellState, layout: ShellLayout) -> El {
    let p = Palette::HEIKO;
    let mut rows = col().w_full().min_w(0.0).gap(sp(2.0));

    for repo in &s.repositories {
        let mark = color(p.mark(&repo.name));
        let letter = repo
            .name
            .chars()
            .next()
            .map(|c| c.to_ascii_uppercase().to_string())
            .unwrap_or_else(|| "R".to_owned());
        rows = rows.child(
            row()
                .key(format!("repo-{}", repo.name))
                .w_full()
                .min_w(0.0)
                .min_h(size::SETTING_ROW)
                .px(sp(3.5))
                .py(sp(2.5))
                .items_center()
                .justify_between()
                .gap(sp(2.0))
                .radius(radius::CARD)
                .fill(color(p.card))
                .border(size::LINE, color(p.border))
                .child(
                    row()
                        .grow(1.0)
                        .min_w(0.0)
                        .items_center()
                        .gap(sp(2.5))
                        .child(
                            el().size(size::SQUARE, size::SQUARE)
                                .center()
                                .radius(radius::SMALL)
                                .fill(mark)
                                .child(
                                    text(letter)
                                        .font(text_style(Type::SQUARE))
                                        .color(color(p.roles.on_primary)),
                                ),
                        )
                        .child(
                            col()
                                .grow(1.0)
                                .min_w(0.0)
                                .gap(sp(0.5))
                                .child(
                                    text(&repo.name)
                                        .font(text_style(Type::ENTRY))
                                        .color(color(p.text))
                                        .truncate(),
                                )
                                .child(
                                    text(&repo.branch)
                                        .font(text_style(Type::PATH))
                                        .color(color(p.roles.branch))
                                        .truncate(),
                                ),
                        ),
                )
                .child(
                    text(if repo.changed_files == 0 {
                        "clean".to_owned()
                    } else {
                        format!("{} changed", repo.changed_files)
                    })
                    .font(text_style(Type::NUM))
                    .color(color(p.muted)),
                ),
        );
    }

    page_shell(layout, "Repositories", rows)
}

fn setup_screen(layout: ShellLayout) -> El {
    let p = Palette::HEIKO;
    let body = col()
        .w_full()
        .min_w(0.0)
        .gap(sp(3.0))
        .child(
            col()
                .w_full()
                .min_w(0.0)
                .p_all(sp(4.0))
                .gap(sp(2.0))
                .radius(radius::CARD)
                .fill(color(p.card))
                .border(size::LINE, color(p.border))
                .child(
                    text("Workspace checks")
                        .font(text_style(Type::SECTION))
                        .color(color(p.bright)),
                )
                .child(
                    text("Connect a model account and add a repository to start running tasks.")
                        .font(text_style(Type::BODY))
                        .color(color(p.text_soft))
                        .wrap(),
                ),
        );
    page_shell(layout, "Setup", body)
}

fn pairing_screen(layout: ShellLayout) -> El {
    let p = Palette::HEIKO;
    let body = col()
        .w_full()
        .min_w(0.0)
        .gap(sp(3.0))
        .child(
            col()
                .w_full()
                .min_w(0.0)
                .p_all(sp(4.0))
                .gap(sp(2.0))
                .radius(radius::CARD)
                .fill(color(p.card))
                .border(size::LINE, color(p.border))
                .child(
                    text("Pair a phone")
                        .font(text_style(Type::SECTION))
                        .color(color(p.bright)),
                )
                .child(
                    text("Scan the pairing code from the mobile app to follow runs and answer prompts.")
                        .font(text_style(Type::BODY))
                        .color(color(p.text_soft))
                        .wrap(),
                ),
        );
    page_shell(layout, "Pairing", body)
}

/// Renders the right-hand inspector panel (Desktop only).
pub fn inspector_panel(s: &RuneShellState) -> El {
    let p = Palette::HEIKO;
    let mut body = col()
        .key("shell-inspector")
        .w(size::PROPS)
        .h_full()
        .shrink_by(0.0)
        .p_all(sp(4.0))
        .gap(sp(3.0))
        .fill(color(p.panel))
        .border_sides([size::LINE, 0.0, 0.0, 0.0], color(p.hairline))
        .child(
            text("Inspector")
                .font(text_style(Type::SECTION))
                .color(color(p.bright)),
        );

    if let Some(run) = s.active_run() {
        body = body
            .child(inspector_row("Run", &run.title))
            .child(inspector_row("Status", run.status.label()))
            .child(inspector_row("Model", &run.model))
            .child(inspector_row("Repository", &run.repository))
            .child(inspector_row("Branch", &run.branch))
            .child(inspector_row(
                "Tokens",
                &format!(
                    "{} / {}",
                    format_tokens(run.tokens_used),
                    format_tokens(run.token_budget)
                ),
            ));
    } else {
        body = body.child(
            text("No active run")
                .font(text_style(Type::CAPTION))
                .color(color(p.muted)),
        );
    }

    body
}

fn inspector_row(name: &str, value: &str) -> El {
    let p = Palette::HEIKO;
    row()
        .w_full()
        .min_w(0.0)
        .min_h(size::PROP_ROW)
        .items_center()
        .justify_between()
        .gap(sp(2.0))
        .border_sides([0.0, 0.0, 0.0, size::LINE], color(p.hairline))
        .child(
            text(name)
                .font(text_style(Type::LABEL))
                .color(color(p.muted)),
        )
        .child(
            text(value)
                .font(text_style(Type::CAPTION))
                .color(color(p.text_soft))
                .truncate(),
        )
}

/// Extension helper to keep uniform padding calls concise.
trait ElPaddingExt {
    fn p_all(self, p: f32) -> Self;
}

impl ElPaddingExt for El {
    fn p_all(self, p: f32) -> Self {
        self.padding(p)
    }
}
