//! Flat-printed ADR 0057 / ADR 0075 screen views for Heiko's Rune shell.

use std::borrow::Cow;

use heiko_ui_data::theme::{Palette, control};
use heiko_ui_kit_rune::{
    assets::{Icon, State, icon},
    pieces::{self, BtnKind, BtnSize, ComposerLook, Hang, Phrase},
    theme::{
        IconSize,
        Theme,
        Type,
        Weight,
        color as kit_color,
        radius,
        size,
        sp,
        text_style,
        text_style_weighted,
    },
};
use rune::{
    Cursor,
    El,
    GrowthSpec,
    ScrollSpec,
    col,
    edit_access,
    el,
    hairline,
    row,
    spacer,
    text,
    text_input,
    tok,
};

use crate::state::{
    InboxItem,
    RunStatus,
    RunSummary,
    RuneShellState,
    ShellAction,
    ShellLayout,
    ShellRoute,
    SpineStep,
    SpineStepState,
    TranscriptItem,
};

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

/// Maps a [`RunSummary`] to its ADR 0075 status mark [`State`].
pub(crate) fn run_state(run: &RunSummary) -> State {
    match run.status {
        RunStatus::Running => State::Working,
        RunStatus::Waiting => State::Asks,
        RunStatus::Failed => State::Failing,
        RunStatus::Done if run.needs_attention => State::ReadyToLand,
        RunStatus::Done => State::Met,
        RunStatus::Stopped => State::Idle,
    }
}

/// Maps a [`RunStatus`] to its ADR 0075 status mark [`State`].
pub(crate) fn status_to_state(status: RunStatus) -> State {
    match status {
        RunStatus::Running => State::Working,
        RunStatus::Waiting => State::Asks,
        RunStatus::Failed => State::Failing,
        RunStatus::Done => State::ReadyToLand,
        RunStatus::Stopped => State::Idle,
    }
}

fn status_display_label(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Running => "Working",
        RunStatus::Waiting => "Waiting",
        RunStatus::Done => "Done",
        RunStatus::Failed => "Failed",
        RunStatus::Stopped => "Stopped",
    }
}

fn active_model_name(s: &RuneShellState) -> &str {
    s.active_run()
        .map(|r| r.model.as_str())
        .or_else(|| s.models.iter().find(|m| m.active).map(|m| m.id.as_str()))
        .unwrap_or("gpt-6.2-sol")
}

/// Renders the active route inside the shell's main content panel.
pub fn render_screen(s: &RuneShellState, layout: ShellLayout) -> El {
    let t = Theme::heiko();
    match &s.route {
        ShellRoute::Inbox => inbox_screen(s, layout, &t),
        ShellRoute::NewRun => new_run_screen(s, layout, &t),
        ShellRoute::Run(run_id) => run_screen(s, run_id, layout, &t),
        ShellRoute::History => history_screen(s, layout, &t),
        ShellRoute::Models => models_screen(s, layout, &t),
        ShellRoute::Plugins => plugins_screen(s, layout, &t),
        ShellRoute::Repositories => repositories_screen(s, layout, &t),
        ShellRoute::Setup => setup_screen(layout, &t),
        ShellRoute::Pairing => pairing_screen(layout, &t),
    }
}

fn page_shell(layout: ShellLayout, title: &str, body: El, t: &Theme) -> El {
    let pad_x = if layout.is_phone() { sp(4.0) } else { sp(6.0) };
    let pad_y = if layout.is_phone() { sp(4.0) } else { sp(5.0) };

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
                .child(pieces::page_title(title, layout.is_phone(), t))
                .child(hairline(t.hairline).w_full())
                .child(body),
        )
}

// ── Inbox screen (two-pane on desktop/narrow, single-column on phone) ─────────

fn inbox_screen(s: &RuneShellState, layout: ShellLayout, t: &Theme) -> El {
    if layout.is_phone() {
        return phone_inbox_screen(s, t);
    }

    let left_w = if layout == ShellLayout::Desktop {
        320.0
    } else {
        256.0
    };
    let count = s.attention_count();

    let left_header = row()
        .w_full()
        .h(size::TOP_BAR)
        .min_w(0.0)
        .px(sp(3.5))
        .center_y()
        .justify_between()
        .gap(sp(2.0))
        .border_sides([0.0, 0.0, size::LINE, 0.0], t.border)
        .child(
            row()
                .center_y()
                .gap(sp(1.5))
                .child(
                    row()
                        .center_y()
                        .gap(sp(1.5))
                        .h(size::TAB)
                        .px(sp(2.0))
                        .radius(radius::CONTROL)
                        .fill(t.card)
                        .child(
                            text("Waiting")
                                .font(text_style(Type::CONTROL))
                                .color(t.text),
                        )
                        .child(pieces::badge(count.to_string(), count > 0, t)),
                )
                .child(
                    row()
                        .center_y()
                        .h(size::TAB)
                        .px(sp(2.0))
                        .radius(radius::CONTROL)
                        .cursor(Cursor::Pointer)
                        .hover_fill(t.card)
                        .child(
                            text("Done")
                                .font(text_style(Type::CONTROL))
                                .color(t.dim),
                        ),
                ),
        )
        .child(
            pieces::btn_with(
                Some(icon(Icon::Plus, IconSize::SMALL, t.text_soft)),
                "New run",
                None,
                BtnKind::Secondary,
                BtnSize::Small,
                false,
                t,
            )
            .key("inbox-new-run")
            .on_press(|state: &mut RuneShellState| {
                state.apply(ShellAction::Navigate(ShellRoute::NewRun));
            }),
        );

    let left_list = col()
        .w_full()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(render_inbox_list(s, false, t));

    let left_pane = col()
        .w(left_w)
        .h_full()
        .shrink_by(0.0)
        .min_h(0.0)
        .border_sides([0.0, size::LINE, 0.0, 0.0], t.hairline)
        .child(left_header)
        .child(left_list);

    let preview_pane = render_inbox_preview(s, layout, t);

    row()
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .child(left_pane)
        .child(preview_pane)
}

fn phone_inbox_screen(s: &RuneShellState, t: &Theme) -> El {
    let count = s.attention_count();
    let tab_strip = row()
        .w_full()
        .min_w(0.0)
        .px(sp(3.5))
        .py(sp(2.5))
        .center_y()
        .gap(sp(2.0))
        .border_sides([0.0, 0.0, size::LINE, 0.0], t.hairline)
        .child(
            row()
                .center_y()
                .gap(sp(1.5))
                .h(size::BUTTON)
                .px(sp(2.5))
                .radius(radius::CONTROL)
                .fill(t.card)
                .child(
                    text("Waiting")
                        .font(text_style(Type::CONTROL))
                        .color(t.text),
                )
                .child(pieces::badge(count.to_string(), count > 0, t)),
        )
        .child(
            row()
                .center_y()
                .h(size::BUTTON)
                .px(sp(2.5))
                .radius(radius::CONTROL)
                .child(
                    text("Done").font(text_style(Type::CONTROL)).color(t.dim),
                ),
        );

    col()
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .child(tab_strip)
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(render_inbox_list(s, true, t)),
        )
}

fn render_inbox_list(s: &RuneShellState, is_phone: bool, t: &Theme) -> El {
    let mut list = col().w_full().min_w(0.0);

    if s.inbox.is_empty() {
        return list.child(
            row().w_full().padding(sp(5.0)).child(
                text("All caught up.")
                    .font(text_style(Type::BODY))
                    .color(t.muted),
            ),
        );
    }

    for (idx, item) in s.inbox.iter().enumerate() {
        let selected = !is_phone && idx == 0;
        list = list.child(inbox_row(item, selected, is_phone, t));
    }

    list
}

fn inbox_row(
    item: &InboxItem,
    selected: bool,
    is_phone: bool,
    t: &Theme,
) -> El {
    let run_id = item.run_id.clone();
    let st = status_to_state(item.status);
    let glyph = pieces::status_icon(st, t);

    let mut r = row()
        .key(format!("inbox-item-{}", item.id))
        .role("button")
        .label(item.title.clone())
        .focusable(true)
        .w_full()
        .min_w(0.0)
        .items_start()
        .gap(sp(2.5))
        .px(sp(3.5))
        .py(if is_phone { sp(3.5) } else { sp(3.0) })
        .cursor(Cursor::Pointer)
        .border_sides([0.0, 0.0, size::LINE, 0.0], t.hairline)
        .motion(tok::motion::SNAPPY)
        .on_press(move |state: &mut RuneShellState| {
            state.apply(ShellAction::Navigate(ShellRoute::Run(run_id.clone())));
        });

    r = if selected {
        r.fill(t.card)
    } else {
        r.hover_fill(t.card)
    };

    r.child(row().pt(sp(0.5)).child(glyph)).child(
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(sp(0.75))
            .child(
                row()
                    .w_full()
                    .min_w(0.0)
                    .center_y()
                    .justify_between()
                    .gap(sp(2.0))
                    .child(
                        text(&item.title)
                            .font(text_style_weighted(
                                Type::ENTRY,
                                Weight::SEMIBOLD,
                            ))
                            .color(t.text)
                            .truncate()
                            .grow(1.0)
                            .min_w(0.0),
                    ),
            )
            .child(
                text(&item.summary)
                    .font(text_style(Type::CAPTION))
                    .color(t.text_soft)
                    .truncate(),
            ),
    )
}

fn render_inbox_preview(
    s: &RuneShellState,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let Some(item) = s.inbox.first() else {
        return col().grow(1.0).h_full().min_w(0.0).center().child(
            text("Select an item to preview.")
                .font(text_style(Type::BODY))
                .color(t.dim),
        );
    };

    let run = s.runs.iter().find(|r| r.id == item.run_id);
    let open_run_id = item.run_id.clone();
    let header_title =
        run.map(|r| r.title.as_str()).unwrap_or(item.title.as_str());
    let st = run
        .map(run_state)
        .unwrap_or_else(|| status_to_state(item.status));

    let preview_header = row()
        .w_full()
        .h(size::TOP_BAR)
        .min_w(0.0)
        .px(sp(5.0))
        .center_y()
        .justify_between()
        .gap(sp(2.0))
        .border_sides([0.0, 0.0, size::LINE, 0.0], t.border)
        .child(
            row()
                .min_w(0.0)
                .center_y()
                .gap(sp(2.0))
                .child(pieces::status_icon(st, t))
                .child(
                    text(header_title)
                        .font(text_style_weighted(
                            Type::CONTROL,
                            Weight::SEMIBOLD,
                        ))
                        .color(t.text)
                        .truncate(),
                ),
        )
        .child(
            row()
                .key("inbox-open-run")
                .role("button")
                .label("Open the run")
                .focusable(true)
                .center_y()
                .gap(sp(2.0))
                .h(size::BUTTON_SMALL)
                .px(sp(2.0))
                .radius(radius::CONTROL)
                .cursor(Cursor::Pointer)
                .hover_fill(t.card)
                .on_press(move |state: &mut RuneShellState| {
                    state.apply(ShellAction::Navigate(ShellRoute::Run(
                        open_run_id.clone(),
                    )));
                })
                .child(
                    text("Open the run")
                        .font(text_style(Type::CONTROL))
                        .color(t.text_soft),
                )
                .child(pieces::kbd("↵", t)),
        );

    let mut feed_items: Vec<El> = Vec::new();
    if let Some(run) = run {
        for entry in &run.transcript {
            feed_items.push(render_transcript_item(
                entry,
                layout.is_phone(),
                t,
            ));
        }
    } else {
        feed_items.push(pieces::you_message("C", &item.summary, t));
    }

    let preview_body = col()
        .w_full()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .items_center()
        .px(sp(6.0))
        .py(sp(5.0))
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                .w_full()
                .max_w(size::THREAD)
                .min_w(0.0)
                .children(feed_items),
        );

    let composer_wrap = col()
        .w_full()
        .min_w(0.0)
        .items_center()
        .px(sp(6.0))
        .pb(sp(4.0))
        .child(col().w_full().max_w(size::THREAD).min_w(0.0).child(
            composer_bar(
                s,
                layout,
                "Send",
                "Or answer in your own words",
                ComposerLook::Run,
                t,
            ),
        ));

    col()
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .child(preview_header)
        .child(preview_body)
        .child(composer_wrap)
}

// ── New run screen ────────────────────────────────────────────────────────────

fn new_run_screen(s: &RuneShellState, layout: ShellLayout, t: &Theme) -> El {
    let pad_x = if layout.is_phone() { sp(4.0) } else { sp(6.0) };
    let pad_y = if layout.is_phone() { sp(5.0) } else { sp(10.0) };

    let mut ready_rows = col()
        .w_full()
        .min_w(0.0)
        .radius(radius::BOX)
        .fill(t.card)
        .border(size::LINE, t.border);

    let count = s.runs.iter().take(3).count();
    for (idx, run) in s.runs.iter().take(3).enumerate() {
        let run_id = run.id.clone();
        let is_last = idx + 1 == count;
        let mut r = row()
            .key(format!("recent-run-{}", run.id))
            .role("button")
            .label(run.title.clone())
            .focusable(true)
            .w_full()
            .min_w(0.0)
            .min_h(size::TABLE_ROW)
            .px(sp(3.5))
            .py(sp(2.0))
            .center_y()
            .gap(sp(3.0))
            .cursor(Cursor::Pointer)
            .hover_fill(t.raised)
            .on_press(move |state: &mut RuneShellState| {
                state.apply(ShellAction::Navigate(ShellRoute::Run(
                    run_id.clone(),
                )));
            })
            .child(text(&run.id).font(text_style(Type::NAME)).color(t.dim))
            .child(
                text(&run.title)
                    .font(text_style(Type::CONTROL))
                    .color(t.text)
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(pieces::mono_pill(run.status.label(), t));

        if !is_last {
            r = r.border_sides([0.0, 0.0, size::LINE, 0.0], t.hairline);
        }
        ready_rows = ready_rows.child(r);
    }

    col()
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .items_center()
        .px(pad_x)
        .py(pad_y)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                .w_full()
                .max_w(size::THREAD)
                .min_w(0.0)
                .gap(sp(5.0))
                .child(pieces::page_title(
                    "What should this run do?",
                    layout.is_phone(),
                    t,
                ))
                .child(composer_bar(
                    s,
                    layout,
                    "Start",
                    "Add jitter on top of the Retry-After hint",
                    ComposerLook::New,
                    t,
                ))
                .child(
                    col()
                        .w_full()
                        .min_w(0.0)
                        .gap(sp(2.0))
                        .child(
                            text("Ready to pick up")
                                .font(text_style(Type::CAPTION))
                                .color(t.dim),
                        )
                        .child(ready_rows),
                ),
        )
}

// ── Run screen with continuous hairline transcript spine ──────────────────────

fn run_screen(
    s: &RuneShellState,
    run_id: &str,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let Some(run) = s.runs.iter().find(|r| r.id == run_id) else {
        return page_shell(
            layout,
            "Run not found",
            text("Select a run from the sidebar or start a new run.")
                .font(text_style(Type::BODY))
                .color(t.muted),
            t,
        );
    };

    let pad_x = if layout.is_phone() { sp(3.5) } else { sp(6.0) };
    let is_phone = layout.is_phone();
    let target_id = run.id.clone();
    let target_id_for_build = run.id.clone();
    let row_count = run.transcript.len();

    let run_head = col()
        .w_full()
        .min_w(0.0)
        .items_start()
        .gap(sp(2.5))
        .pb(sp(3.5))
        .child(pieces::name_tag(&run.branch, t))
        .child(pieces::page_title(&run.title, is_phone, t));

    let feed = col()
        .key("run-transcript-scroll")
        .w_full()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .items_center()
        .px(pad_x)
        .pt(sp(5.0))
        .pb(sp(2.0))
        .scroll(ScrollSpec { stick_bottom: true })
        .child(
            col()
                .w_full()
                .max_w(size::THREAD)
                .min_w(0.0)
                .child(run_head)
                .child(
                    col()
                        .key("run-transcript-rows")
                        .w_full()
                        .min_w(0.0)
                        .growth(GrowthSpec::default())
                        .virtual_rows(
                            row_count,
                            44.0,
                            move |state: &RuneShellState, idx| {
                                state
                                    .runs
                                    .iter()
                                    .find(|r| r.id == target_id)
                                    .and_then(|r| r.transcript.get(idx))
                                    .map(|item| Cow::Borrowed(item.id()))
                                    .unwrap_or_else(|| {
                                        Cow::Owned(format!("row-{idx}"))
                                    })
                            },
                            move |state: &RuneShellState, idx| {
                                let theme = Theme::heiko();
                                state
                                    .runs
                                    .iter()
                                    .find(|r| r.id == target_id_for_build)
                                    .and_then(|r| r.transcript.get(idx))
                                    .map(|item| {
                                        render_transcript_item(
                                            item, is_phone, &theme,
                                        )
                                    })
                                    .unwrap_or_else(el)
                            },
                        ),
                ),
        );

    let composer_wrap = col()
        .w_full()
        .min_w(0.0)
        .items_center()
        .px(pad_x)
        .pb(sp(4.0))
        .child(col().w_full().max_w(size::THREAD).min_w(0.0).child(
            composer_bar(
                s,
                layout,
                "Send",
                "Steer the run",
                if is_phone {
                    ComposerLook::Phone
                } else {
                    ComposerLook::Run
                },
                t,
            ),
        ));

    col()
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .child(feed)
        .child(composer_wrap)
}

fn render_transcript_item(
    item: &TranscriptItem,
    is_phone: bool,
    t: &Theme,
) -> El {
    match item {
        TranscriptItem::User { body, .. } => col()
            .w_full()
            .min_w(0.0)
            .pb(sp(3.5))
            .child(pieces::you_message("C", body, t)),
        TranscriptItem::Assistant { body, .. } => col()
            .w_full()
            .min_w(0.0)
            .pt(sp(2.0))
            .pb(sp(3.0))
            .child(pieces::feed_line(true, t))
            .child(pieces::feed_said(
                text(body)
                    .font(text_style(Type::PROSE))
                    .color(t.text)
                    .wrap(),
                is_phone,
                t,
            )),
        TranscriptItem::Step { step, .. } => {
            render_spine_step(step, is_phone, t)
        }
    }
}

/// Renders one ADR 0060 / ADR 0075 spine step directly on the continuous 1px vertical spine.
fn render_spine_step(step: &SpineStep, is_phone: bool, t: &Theme) -> El {
    let hang = if is_phone { Hang::Phone } else { Hang::Feed };
    let receipt_el = (!step.receipt.is_empty()).then(|| {
        text(&step.receipt)
            .font(text_style(Type::CAPTION))
            .color(t.dim)
    });

    if step.state == SpineStepState::WaitsOnYou {
        let ask_row = pieces::feed_row_saying(
            pieces::status_icon(State::Asks, t),
            &step.verb,
            el().w(0.0).h(0.0),
            None,
            t,
        );
        let card = pieces::ask_card(
            &step.subject,
            vec![
                pieces::btn("Confirm", BtnKind::Primary, BtnSize::Medium, t),
                pieces::btn("Decline", BtnKind::Secondary, BtnSize::Medium, t),
            ],
            hang,
            is_phone,
            t,
        )
        .child(
            row()
                .flex_wrap()
                .center_y()
                .gap(sp(3.5))
                .pt(sp(1.0))
                .child(
                    text("Add a note")
                        .font(text_style(Type::CAPTION))
                        .color(t.text_soft),
                )
                .child(
                    text("Cancel the run")
                        .font(text_style(Type::CAPTION))
                        .color(t.text_soft),
                ),
        );

        return col()
            .w_full()
            .min_w(0.0)
            .pb(sp(2.5))
            .child(pieces::feed_line(true, t))
            .child(ask_row)
            .child(card);
    }

    let glyph = match step.state {
        SpineStepState::Running => pieces::status_icon(State::Working, t),
        SpineStepState::Failed | SpineStepState::Refused => {
            pieces::status_icon(State::Failing, t)
        }
        SpineStepState::Done
        | SpineStepState::Stopped
        | SpineStepState::WaitsOnYou => {
            pieces::feed_icon(pieces::tool_icon(&step.verb, Some(step.kind)), t)
        }
    };

    let is_path = step.subject.contains('/') || step.subject.contains('.');
    let row_el = pieces::feed_row(
        glyph,
        &step.verb,
        &step.subject,
        is_path,
        receipt_el,
        t,
    );

    col()
        .w_full()
        .min_w(0.0)
        .child(pieces::feed_line(true, t))
        .child(row_el)
}

// ── Composer ──────────────────────────────────────────────────────────────────

fn composer_bar(
    s: &RuneShellState,
    layout: ShellLayout,
    submit_verb: &'static str,
    placeholder: &'static str,
    look: ComposerLook,
    t: &Theme,
) -> El {
    let suggestions = s.slash_suggestions();
    let is_new = look == ComposerLook::New;
    let model = active_model_name(s).to_owned();

    let mut container = col().w_full().min_w(0.0).gap(sp(2.0));

    if !suggestions.is_empty() {
        let mut popover = col()
            .key("slash-popover")
            .w_full()
            .min_w(0.0)
            .padding(sp(1.5))
            .gap(sp(0.5))
            .radius(radius::BOX)
            .fill(t.raised)
            .border(size::LINE, t.border_strong)
            .motion(tok::motion::SNAPPY);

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
                    .center_y()
                    .justify_between()
                    .gap(sp(2.0))
                    .radius(radius::CONTROL)
                    .hover_fill(t.card)
                    .cursor(Cursor::Pointer)
                    .on_press(move |state: &mut RuneShellState| {
                        state.apply(ShellAction::ApplySlashCommand(
                            cmd_name.clone(),
                        ));
                    })
                    .child(
                        text(cmd.hint)
                            .font(text_style(Type::TOOL))
                            .color(t.accent_text)
                            .truncate(),
                    )
                    .child(
                        text(cmd.summary)
                            .font(text_style(Type::CAPTION))
                            .color(t.muted)
                            .truncate(),
                    ),
            );
        }
        container = container.child(popover);
    }

    let field_style = text_style(if is_new {
        Type::COMPOSER_LARGE
    } else {
        Type::COMPOSER
    });
    let field = text_input(&s.composer, field_style)
        .key("composer-input")
        .label("Prompt")
        .w_full()
        .min_w(0.0)
        .min_h(if is_new {
            size::COMPOSER_NEW
        } else {
            control::MEDIUM
        })
        .color(t.text)
        .placeholder(placeholder, t.dim)
        .on_edit(edit_access(|state: &mut RuneShellState| {
            &mut state.composer
        }))
        .on_submit(|state: &mut RuneShellState, _tx| {
            state.apply(ShellAction::SubmitPrompt);
        });

    let sentence = if is_new {
        pieces::with_sentence(
            [
                Phrase::Said("for".to_owned()),
                Phrase::Word(pieces::word("no issue", t)),
                Phrase::Said("with".to_owned()),
                Phrase::Word(pieces::word(model, t)),
                Phrase::Word(pieces::word("auto", t)),
            ],
            t,
        )
    } else {
        pieces::with_sentence(
            [
                Phrase::Said("with".to_owned()),
                Phrase::Word(pieces::word(model, t)),
                Phrase::Word(pieces::word("auto", t)),
            ],
            t,
        )
    };

    let hints = vec![
        pieces::kbd("@", t).cursor(Cursor::Pointer),
        pieces::kbd("/", t).cursor(Cursor::Pointer).on_press(
            |state: &mut RuneShellState| {
                state.set_composer_text("/");
            },
        ),
    ];

    let btn_sz = if layout.is_phone() {
        BtnSize::Touch
    } else {
        BtnSize::Base
    };
    let submit_btn = pieces::btn_with(
        None,
        submit_verb,
        Some(pieces::kbd_on("↵", t)),
        BtnKind::Primary,
        btn_sz,
        false,
        t,
    )
    .key("composer-submit")
    .focusable(true)
    .motion(tok::motion::SNAPPY)
    .on_press(|state: &mut RuneShellState| {
        state.apply(ShellAction::SubmitPrompt);
    });

    let mut actions = Vec::new();
    if is_new && !layout.is_phone() {
        actions.push(pieces::btn(
            "Save for later",
            BtnKind::Secondary,
            BtnSize::Base,
            t,
        ));
    }
    actions.push(submit_btn);

    let shell =
        pieces::composer_shell(field, sentence, hints, actions, look, t)
            .mt(0.0)
            .mb(0.0);

    container.child(shell)
}

// ── Secondary screens (History, Models, Plugins, Repositories, Setup, Pairing)

fn history_screen(s: &RuneShellState, layout: ShellLayout, t: &Theme) -> El {
    let mut rows = col().w_full().min_w(0.0);

    for run in &s.runs {
        let run_id = run.id.clone();
        let st = run_state(run);
        rows = rows.child(
            row()
                .key(format!("history-run-{}", run.id))
                .role("button")
                .label(run.title.clone())
                .focusable(true)
                .w_full()
                .min_w(0.0)
                .min_h(size::TABLE_ROW)
                .px(sp(3.0))
                .py(sp(2.5))
                .center_y()
                .justify_between()
                .gap(sp(2.5))
                .cursor(Cursor::Pointer)
                .hover_fill(t.card)
                .border_sides([0.0, 0.0, size::LINE, 0.0], t.hairline)
                .on_press(move |state: &mut RuneShellState| {
                    state.apply(ShellAction::Navigate(ShellRoute::Run(
                        run_id.clone(),
                    )));
                })
                .child(
                    row()
                        .grow(1.0)
                        .min_w(0.0)
                        .center_y()
                        .gap(sp(2.5))
                        .child(pieces::status_icon(st, t))
                        .child(
                            col()
                                .grow(1.0)
                                .min_w(0.0)
                                .gap(sp(0.5))
                                .child(
                                    text(&run.title)
                                        .font(text_style(Type::ENTRY))
                                        .color(t.text)
                                        .truncate(),
                                )
                                .child(
                                    text(format!(
                                        "{} · {} · {}",
                                        run.repository, run.branch, run.model
                                    ))
                                    .font(text_style(Type::CAPTION))
                                    .color(t.dim)
                                    .truncate(),
                                ),
                        ),
                )
                .child(
                    text(format!(
                        "{} · {}",
                        format_tokens(run.tokens_used),
                        status_display_label(run.status)
                    ))
                    .font(text_style(Type::NUM))
                    .color(pieces::status_color(st, t)),
                ),
        );
    }

    page_shell(layout, "History", rows, t)
}

fn models_screen(s: &RuneShellState, layout: ShellLayout, t: &Theme) -> El {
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
                .center_y()
                .justify_between()
                .gap(sp(2.0))
                .radius(radius::CARD)
                .fill(if model.active { t.raised } else { t.card })
                .border(
                    size::LINE,
                    if model.active {
                        t.accent_border
                    } else {
                        t.border
                    },
                )
                .cursor(Cursor::Pointer)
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
                                .color(t.text)
                                .truncate(),
                        )
                        .child(
                            text(format!(
                                "{} · {} context",
                                model.provider,
                                format_tokens(model.context_tokens)
                            ))
                            .font(text_style(Type::CAPTION))
                            .color(t.muted)
                            .truncate(),
                        ),
                )
                .child(
                    text(if model.active { "active" } else { "select" })
                        .font(text_style(Type::LABEL))
                        .color(if model.active {
                            t.accent_text
                        } else {
                            t.muted
                        }),
                ),
        );
    }

    page_shell(layout, "Models and accounts", rows, t)
}

fn plugins_screen(s: &RuneShellState, layout: ShellLayout, t: &Theme) -> El {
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
                .center_y()
                .justify_between()
                .gap(sp(2.0))
                .radius(radius::CARD)
                .fill(t.card)
                .border(size::LINE, t.border)
                .cursor(Cursor::Pointer)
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
                                .color(kit_color(accent))
                                .truncate(),
                        )
                        .child(
                            text(&plugin.summary)
                                .font(text_style(Type::CAPTION))
                                .color(t.muted)
                                .wrap(),
                        ),
                )
                .child(
                    text(if plugin.enabled { "on" } else { "off" })
                        .font(text_style(Type::COUNT))
                        .color(if plugin.enabled { t.green } else { t.dim }),
                ),
        );
    }

    page_shell(layout, "Plugins", rows, t)
}

fn repositories_screen(
    s: &RuneShellState,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let mut rows = col().w_full().min_w(0.0).gap(sp(2.0));

    for repo in &s.repositories {
        rows = rows.child(
            row()
                .key(format!("repo-{}", repo.name))
                .w_full()
                .min_w(0.0)
                .min_h(size::SETTING_ROW)
                .px(sp(3.5))
                .py(sp(2.5))
                .center_y()
                .justify_between()
                .gap(sp(2.0))
                .radius(radius::CARD)
                .fill(t.card)
                .border(size::LINE, t.border)
                .child(
                    row()
                        .grow(1.0)
                        .min_w(0.0)
                        .center_y()
                        .gap(sp(2.5))
                        .child(icon(Icon::Branch, IconSize::LARGE, t.text_soft))
                        .child(
                            col()
                                .grow(1.0)
                                .min_w(0.0)
                                .gap(sp(0.5))
                                .child(
                                    text(&repo.name)
                                        .font(text_style(Type::ENTRY))
                                        .color(t.text)
                                        .truncate(),
                                )
                                .child(
                                    text(&repo.branch)
                                        .font(text_style(Type::PATH))
                                        .color(t.roles.branch)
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
                    .color(t.muted),
                ),
        );
    }

    page_shell(layout, "Repositories", rows, t)
}

fn setup_screen(layout: ShellLayout, t: &Theme) -> El {
    let body = col()
        .w_full()
        .min_w(0.0)
        .gap(sp(3.0))
        .child(
            col()
                .w_full()
                .min_w(0.0)
                .padding(sp(4.0))
                .gap(sp(2.0))
                .radius(radius::CARD)
                .fill(t.card)
                .border(size::LINE, t.border)
                .child(
                    text("Workspace checks")
                        .font(text_style(Type::SECTION))
                        .color(t.bright),
                )
                .child(
                    text("Connect a model account and add a repository to start running tasks.")
                        .font(text_style(Type::BODY))
                        .color(t.text_soft)
                        .wrap(),
                ),
        );
    page_shell(layout, "Setup", body, t)
}

fn pairing_screen(layout: ShellLayout, t: &Theme) -> El {
    let body = col()
        .w_full()
        .min_w(0.0)
        .gap(sp(3.0))
        .child(
            col()
                .w_full()
                .min_w(0.0)
                .padding(sp(4.0))
                .gap(sp(2.0))
                .radius(radius::CARD)
                .fill(t.card)
                .border(size::LINE, t.border)
                .child(
                    text("Pair a phone")
                        .font(text_style(Type::SECTION))
                        .color(t.bright),
                )
                .child(
                    text("Scan the pairing code from the mobile app to follow runs and answer prompts.")
                        .font(text_style(Type::BODY))
                        .color(t.text_soft)
                        .wrap(),
                ),
        );
    page_shell(layout, "Phones", body, t)
}

// ── Embedded right-hand inspector inside the rounded content panel ────────────

/// Renders the embedded right-hand inspector panel (Desktop only, inside the rounded content panel).
pub fn inspector_panel(s: &RuneShellState) -> El {
    let t = Theme::heiko();
    let mut upper = col().w_full().min_w(0.0).padding(sp(4.5)).gap(sp(1.0));

    if let Some(run) = s.active_run() {
        let st = run_state(run);
        let turns = run
            .transcript
            .iter()
            .filter(|i| matches!(i, TranscriptItem::Assistant { .. }))
            .count();

        upper = upper
            .child(pieces::prop_row(
                "Status",
                row()
                    .center_y()
                    .gap(sp(1.75))
                    .child(pieces::status_icon(st, &t))
                    .child(
                        text(status_display_label(run.status))
                            .font(text_style_weighted(
                                Type::CONTROL,
                                Weight::SEMIBOLD,
                            ))
                            .color(t.text),
                    ),
                &t,
            ))
            .child(pieces::prop_row(
                "Turn",
                text(turns.to_string())
                    .font(text_style(Type::CONTROL))
                    .color(t.text),
                &t,
            ))
            .child(pieces::prop_row("Model", pieces::pill(&run.model, &t), &t))
            .child(pieces::prop_row("Mode", pieces::pill("auto", &t), &t))
            .child(pieces::prop_row(
                "Agent",
                text("coder")
                    .font(text_style_weighted(Type::CONTROL, Weight::SEMIBOLD))
                    .color(t.text),
                &t,
            ))
            .child(pieces::prop_row(
                "Started",
                text("today 11:58")
                    .font(text_style(Type::CONTROL))
                    .color(t.text),
                &t,
            ));

        // Repositories section
        let mut repos_col =
            col().w_full().min_w(0.0).mt(sp(4.5)).gap(sp(2.0)).child(
                text("Repositories")
                    .font(text_style(Type::BASE))
                    .color(t.dim),
            );
        if s.repositories.is_empty() {
            repos_col = repos_col.child(
                row()
                    .center_y()
                    .gap(sp(2.0))
                    .child(icon(Icon::Branch, IconSize::BASE, t.text_soft))
                    .child(
                        text(&run.repository)
                            .font(text_style_weighted(
                                Type::CONTROL,
                                Weight::SEMIBOLD,
                            ))
                            .color(t.text)
                            .truncate(),
                    ),
            );
        } else {
            for repo in &s.repositories {
                repos_col = repos_col.child(
                    row()
                        .center_y()
                        .gap(sp(2.0))
                        .child(icon(Icon::Branch, IconSize::BASE, t.text_soft))
                        .child(
                            text(&repo.name)
                                .font(text_style_weighted(
                                    Type::CONTROL,
                                    Weight::SEMIBOLD,
                                ))
                                .color(t.text)
                                .truncate(),
                        ),
                );
            }
        }
        upper = upper.child(repos_col);

        // Context section
        upper = upper.child(
            col()
                .w_full()
                .min_w(0.0)
                .mt(sp(4.5))
                .gap(sp(1.5))
                .child(
                    text("Context").font(text_style(Type::BASE)).color(t.dim),
                )
                .child(
                    text(format!("{} tokens", format_tokens(run.tokens_used)))
                        .font(text_style_weighted(
                            Type::CONTROL,
                            Weight::SEMIBOLD,
                        ))
                        .color(t.text),
                ),
        );
    } else {
        upper = upper.child(
            text("No active run")
                .font(text_style(Type::CAPTION))
                .color(t.muted),
        );
    }

    let footer = col()
        .w_full()
        .min_w(0.0)
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .h(size::TOP_BAR)
                .px(sp(4.5))
                .center_y()
                .justify_between()
                .cursor(Cursor::Pointer)
                .hover_fill(t.card)
                .border_sides([size::LINE, 0.0, 0.0, 0.0], t.hairline)
                .child(
                    text("Details")
                        .font(text_style(Type::CONTROL))
                        .color(t.text_soft),
                )
                .child(icon(Icon::Chevron, IconSize::SMALL, t.dim)),
        )
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .h(size::TOP_BAR)
                .px(sp(4.5))
                .center_y()
                .justify_between()
                .cursor(Cursor::Pointer)
                .hover_fill(t.card)
                .border_sides([size::LINE, 0.0, 0.0, 0.0], t.hairline)
                .child(
                    text("Events")
                        .font(text_style(Type::CONTROL))
                        .color(t.text_soft),
                )
                .child(
                    row()
                        .center_y()
                        .gap(sp(2.0))
                        .child(
                            text("0")
                                .font(text_style(Type::CAPTION))
                                .color(t.dim),
                        )
                        .child(icon(Icon::Up, IconSize::SMALL, t.dim)),
                ),
        );

    col()
        .key("shell-inspector")
        .w(size::PROPS)
        .h_full()
        .shrink_by(0.0)
        .min_h(0.0)
        .fill(t.bg)
        .border_sides([0.0, 0.0, 0.0, size::LINE], t.hairline)
        .child(upper)
        .child(spacer())
        .child(footer)
}
