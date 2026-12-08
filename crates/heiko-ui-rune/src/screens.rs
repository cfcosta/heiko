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
use heiko_ui_plugin::{
    points::{self, AtApp, AtCard, AtMessage, AtProject, AtRun},
    step::{Receipt, Step},
};
use heiko_ui_state::{
    pairing::PairStep,
    plugins::{Origin, registry},
    route::{IssuesView, Route},
    view::{Item, RunView, ToolCard, ToolState},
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

use crate::{
    plugins::{
        contributions_by,
        drawn_point,
        plugin_setup_meta,
        plugin_tree,
        with_plugin,
    },
    setup_screen::render_setup_shell,
    state::{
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
    },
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
    if let ShellRoute::Run(id) = &s.route
        && let Some(run) = s.runs.iter().find(|r| &r.id == id)
        && !run.model.is_empty()
    {
        return run.model.as_str();
    }
    s.models
        .iter()
        .find(|m| m.active)
        .or_else(|| s.models.first())
        .map(|m| m.id.as_str())
        .unwrap_or("gpt-6.2-sol")
}

/// Renders the active route inside the shell's main content panel.
pub fn render_screen(s: &RuneShellState, layout: ShellLayout) -> El {
    let t = Theme::heiko();
    if s.workspace_backed {
        let route = s.with_workspace(|ws| ws.route().clone());
        return match route {
            Route::Inbox { .. } => inbox_screen(s, layout, &t),
            Route::NewRun => new_run_screen(s, layout, &t),
            Route::Run(run_id) => workspace_run_screen(s, &run_id, layout, &t),
            Route::Runs => runs_phone_screen(s, layout, &t),
            Route::More => more_phone_screen(s, layout, &t),
            Route::History => history_screen(s, layout, &t),
            Route::Models => models_screen(s, layout, &t),
            Route::Plugins => plugins_screen(s, layout, &t),
            Route::Repositories => repositories_screen(s, layout, &t),
            Route::Setup(step) => {
                render_setup_shell(s, step, layout.is_phone(), &t)
            }
            Route::Pair(step) => pairing_screen(s, step, layout, &t),
            Route::Compare { main, fork } => {
                compare_screen(s, &main, &fork, layout, &t)
            }
            Route::Plan(run_id) => plan_screen(s, &run_id, layout, &t),
            Route::PullRequest(run_id) => {
                pull_request_screen(s, &run_id, layout, &t)
            }
            Route::Issues { view, .. } => issues_screen(s, view, layout, &t),
            Route::Issue { issue } => issue_screen(s, &issue, layout, &t),
            Route::Plugin {
                plugin,
                page,
                params,
            } => plugin_page_screen(s, &plugin, &page, &params, layout, &t),
        };
    }
    match &s.route {
        ShellRoute::Inbox => inbox_screen(s, layout, &t),
        ShellRoute::NewRun => new_run_screen(s, layout, &t),
        ShellRoute::Run(run_id) => run_screen(s, run_id, layout, &t),
        ShellRoute::History => history_screen(s, layout, &t),
        ShellRoute::Models => models_screen(s, layout, &t),
        ShellRoute::Plugins => plugins_screen(s, layout, &t),
        ShellRoute::Repositories => repositories_screen(s, layout, &t),
        ShellRoute::Setup => render_setup_shell(
            s,
            heiko_ui_state::setup::SetupStep::Welcome,
            layout.is_phone(),
            &t,
        ),
        ShellRoute::Pairing => pairing_screen(s, PairStep::Welcome, layout, &t),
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

    let is_done_tab = s.workspace_backed
        && s.with_workspace(|ws| {
            matches!(ws.route(), Route::Inbox { done: true, .. })
        });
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
                        .key("inbox-tab-waiting")
                        .role("button")
                        .label("Waiting")
                        .focusable(true)
                        .center_y()
                        .gap(sp(1.5))
                        .h(size::TAB)
                        .px(sp(2.0))
                        .radius(radius::CONTROL)
                        .cursor(Cursor::Pointer)
                        .fill(if !is_done_tab {
                            t.card
                        } else {
                            rune::Color::TRANSPARENT
                        })
                        .hover_fill(t.card)
                        .on_press(|state: &mut RuneShellState| {
                            if state.workspace_backed {
                                state.navigate_workspace(Route::Inbox {
                                    done: false,
                                    item: None,
                                });
                            }
                        })
                        .child(
                            text("Waiting")
                                .font(text_style(Type::CONTROL))
                                .color(if !is_done_tab {
                                    t.text
                                } else {
                                    t.dim
                                }),
                        )
                        .child(pieces::badge(count.to_string(), count > 0, t)),
                )
                .child(
                    row()
                        .key("inbox-tab-done")
                        .role("button")
                        .label("Done")
                        .focusable(true)
                        .center_y()
                        .h(size::TAB)
                        .px(sp(2.0))
                        .radius(radius::CONTROL)
                        .cursor(Cursor::Pointer)
                        .fill(if is_done_tab {
                            t.card
                        } else {
                            rune::Color::TRANSPARENT
                        })
                        .hover_fill(t.card)
                        .on_press(|state: &mut RuneShellState| {
                            if state.workspace_backed {
                                state.navigate_workspace(Route::Inbox {
                                    done: true,
                                    item: None,
                                });
                            }
                        })
                        .child(
                            text("Done").font(text_style(Type::CONTROL)).color(
                                if is_done_tab { t.text } else { t.dim },
                            ),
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
        .px(sp(4.0))
        .center_y()
        .justify_between()
        .gap(sp(2.0))
        .border_sides([0.0, 0.0, size::LINE, 0.0], t.border)
        .child(
            row()
                .grow(1.0)
                .shrink()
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
                        .truncate()
                        .grow(1.0)
                        .min_w(0.0),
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

    if s.model_picker_open && !s.models.is_empty() {
        let mut picker = col()
            .key("model-picker-popover")
            .w_full()
            .min_w(0.0)
            .max_h(260.0)
            .padding(sp(1.5))
            .gap(sp(0.5))
            .radius(radius::BOX)
            .fill(t.raised)
            .border(size::LINE, t.border_strong)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .motion(tok::motion::SNAPPY);

        for m in &s.models {
            let id = m.id.clone();
            let active = m.active;
            picker = picker.child(
                row()
                    .key(format!("pick-model-{}", m.id))
                    .role("button")
                    .label(m.id.clone())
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
                    .fill(if active {
                        t.card
                    } else {
                        rune::Color::TRANSPARENT
                    })
                    .hover_fill(t.card)
                    .cursor(Cursor::Pointer)
                    .on_press(move |state: &mut RuneShellState| {
                        state.apply(ShellAction::ActivateModel(id.clone()));
                    })
                    .child(
                        text(&m.id)
                            .font(text_style(Type::CONTROL))
                            .color(if active { t.accent_text } else { t.text })
                            .truncate()
                            .grow(1.0)
                            .min_w(0.0),
                    )
                    .child(
                        text(&m.provider)
                            .font(text_style(Type::CAPTION))
                            .color(t.muted)
                            .shrink_by(0.0),
                    ),
            );
        }
        container = container.child(picker);
    }

    if s.effort_picker_open {
        let mut picker = col()
            .key("effort-picker-popover")
            .w_full()
            .min_w(0.0)
            .padding(sp(1.5))
            .gap(sp(0.5))
            .radius(radius::BOX)
            .fill(t.raised)
            .border(size::LINE, t.border_strong)
            .motion(tok::motion::SNAPPY);
        let efforts = [
            heiko_ui_state::models::Effort::Auto,
            heiko_ui_state::models::Effort::Low,
            heiko_ui_state::models::Effort::Medium,
            heiko_ui_state::models::Effort::High,
            heiko_ui_state::models::Effort::Max,
        ];
        for effort in efforts {
            let active = s.selected_effort == effort;
            let label = effort.label();
            picker = picker.child(
                row()
                    .key(format!("pick-effort-{label}"))
                    .role("button")
                    .label(label)
                    .focusable(true)
                    .w_full()
                    .min_w(0.0)
                    .min_h(size::ROW)
                    .px(sp(2.5))
                    .py(sp(1.5))
                    .center_y()
                    .justify_between()
                    .radius(radius::CONTROL)
                    .fill(if active {
                        t.card
                    } else {
                        rune::Color::TRANSPARENT
                    })
                    .hover_fill(t.card)
                    .cursor(Cursor::Pointer)
                    .on_press(move |state: &mut RuneShellState| {
                        state.apply(ShellAction::SetEffort(effort));
                    })
                    .child(
                        text(label)
                            .font(text_style(Type::CONTROL))
                            .color(if active { t.accent_text } else { t.text }),
                    ),
            );
        }
        container = container.child(picker);
    }

    if s.issue_picker_open && is_new {
        let mut picker = col()
            .key("issue-picker-popover")
            .w_full()
            .min_w(0.0)
            .max_h(240.0)
            .padding(sp(1.5))
            .gap(sp(0.5))
            .radius(radius::BOX)
            .fill(t.raised)
            .border(size::LINE, t.border_strong)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .motion(tok::motion::SNAPPY);
        let none_active = s.selected_issue.is_none();
        picker = picker.child(
            row()
                .key("pick-issue-none")
                .role("button")
                .label("No issue")
                .focusable(true)
                .w_full()
                .min_w(0.0)
                .min_h(size::ROW)
                .px(sp(2.5))
                .py(sp(1.5))
                .center_y()
                .radius(radius::CONTROL)
                .fill(if none_active {
                    t.card
                } else {
                    rune::Color::TRANSPARENT
                })
                .hover_fill(t.card)
                .cursor(Cursor::Pointer)
                .on_press(|state: &mut RuneShellState| {
                    state.apply(ShellAction::SelectIssue(None));
                })
                .child(
                    text("No issue").font(text_style(Type::CONTROL)).color(
                        if none_active { t.accent_text } else { t.text },
                    ),
                ),
        );
        if let Some(proj_id) = s.selected_project.clone() {
            let at = AtProject {
                project: proj_id.into(),
            };
            for (_, book) in contributions_by(s, points::ISSUES, &at) {
                for issue in book.issues.iter().take(16) {
                    let id = issue.id.clone();
                    let active =
                        s.selected_issue.as_deref() == Some(id.as_str());
                    picker = picker.child(
                        row()
                            .key(format!("pick-issue-{}", issue.id))
                            .role("button")
                            .label(issue.title.clone())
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
                            .fill(if active {
                                t.card
                            } else {
                                rune::Color::TRANSPARENT
                            })
                            .hover_fill(t.card)
                            .cursor(Cursor::Pointer)
                            .on_press(move |state: &mut RuneShellState| {
                                state.apply(ShellAction::SelectIssue(Some(
                                    id.clone(),
                                )));
                            })
                            .child(
                                text(&issue.title)
                                    .font(text_style(Type::CONTROL))
                                    .color(if active {
                                        t.accent_text
                                    } else {
                                        t.text
                                    })
                                    .truncate()
                                    .grow(1.0)
                                    .min_w(0.0),
                            )
                            .child(pieces::mono_pill(&issue.id, t)),
                    );
                }
            }
        }
        container = container.child(picker);
    }

    if s.mention_picker_open && !s.repositories.is_empty() {
        let mut picker = col()
            .key("mention-popover")
            .w_full()
            .min_w(0.0)
            .max_h(200.0)
            .padding(sp(1.5))
            .gap(sp(0.5))
            .radius(radius::BOX)
            .fill(t.raised)
            .border(size::LINE, t.border_strong)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .motion(tok::motion::SNAPPY);
        for repo in s.repositories.iter().take(12) {
            let repo_name = repo.name.clone();
            picker = picker.child(
                row()
                    .key(format!("mention-repo-{}", repo.name))
                    .role("button")
                    .label(repo.name.clone())
                    .focusable(true)
                    .w_full()
                    .min_w(0.0)
                    .min_h(size::ROW)
                    .px(sp(2.5))
                    .py(sp(1.5))
                    .center_y()
                    .radius(radius::CONTROL)
                    .hover_fill(t.card)
                    .cursor(Cursor::Pointer)
                    .on_press(move |state: &mut RuneShellState| {
                        let cur = state.composer.text.to_owned();
                        let next = if cur.ends_with('@') {
                            format!("{cur}{repo_name} ")
                        } else if cur.is_empty() {
                            format!("@{repo_name} ")
                        } else {
                            format!("{cur} @{repo_name} ")
                        };
                        state.set_composer_text(next);
                        state.mention_picker_open = false;
                    })
                    .child(
                        text(format!("@{}", repo.name))
                            .font(text_style(Type::CONTROL))
                            .color(t.text)
                            .truncate(),
                    ),
            );
        }
        container = container.child(picker);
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

    let model_btn = pieces::word(&model, t)
        .key("composer-model-picker")
        .role("button")
        .label(model.clone())
        .focusable(true)
        .cursor(Cursor::Pointer)
        .hover_fill(t.card)
        .on_press(|state: &mut RuneShellState| {
            state.model_picker_open = !state.model_picker_open;
            state.effort_picker_open = false;
            state.issue_picker_open = false;
            state.mention_picker_open = false;
        });

    let effort_label = s.selected_effort.label();
    let effort_btn = pieces::word(effort_label, t)
        .key("composer-effort-picker")
        .role("button")
        .label(effort_label)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .hover_fill(t.card)
        .on_press(|state: &mut RuneShellState| {
            state.effort_picker_open = !state.effort_picker_open;
            state.model_picker_open = false;
            state.issue_picker_open = false;
            state.mention_picker_open = false;
        });

    let issue_label = s
        .selected_issue
        .clone()
        .unwrap_or_else(|| "no issue".to_owned());
    let issue_btn = pieces::word(&issue_label, t)
        .key("composer-issue-picker")
        .role("button")
        .label(issue_label)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .hover_fill(t.card)
        .on_press(|state: &mut RuneShellState| {
            state.issue_picker_open = !state.issue_picker_open;
            state.model_picker_open = false;
            state.effort_picker_open = false;
            state.mention_picker_open = false;
        });

    let sentence = if is_new {
        pieces::with_sentence(
            [
                Phrase::Said("for".to_owned()),
                Phrase::Word(issue_btn),
                Phrase::Said("with".to_owned()),
                Phrase::Word(model_btn),
                Phrase::Word(effort_btn),
            ],
            t,
        )
    } else {
        pieces::with_sentence(
            [
                Phrase::Said("with".to_owned()),
                Phrase::Word(model_btn),
                Phrase::Word(effort_btn),
            ],
            t,
        )
    };

    let hints = vec![
        pieces::kbd("@", t)
            .key("composer-mention-btn")
            .role("button")
            .label("Mention")
            .focusable(true)
            .cursor(Cursor::Pointer)
            .on_press(|state: &mut RuneShellState| {
                state.mention_picker_open = !state.mention_picker_open;
                state.model_picker_open = false;
                state.effort_picker_open = false;
                state.issue_picker_open = false;
            }),
        pieces::kbd("/", t)
            .key("composer-slash-btn")
            .role("button")
            .label("Slash commands")
            .focusable(true)
            .cursor(Cursor::Pointer)
            .on_press(|state: &mut RuneShellState| {
                state.set_composer_text("/");
            }),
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
        actions.push(
            pieces::btn("Save for later", BtnKind::Secondary, BtnSize::Base, t)
                .key("composer-save-later")
                .focusable(true)
                .on_press(|state: &mut RuneShellState| {
                    state.apply(ShellAction::SaveForLater);
                }),
        );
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

fn content_width(s: &RuneShellState, layout: ShellLayout) -> f32 {
    let base = s.screen_width();
    if layout.is_phone() {
        (base - sp(8.0)).max(200.0)
    } else {
        (base - size::SIDEBAR - sp(12.0)).max(320.0)
    }
}

fn workspace_run_screen(
    s: &RuneShellState,
    run_id: &heiko_agent::tool::RunId,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let run_opt = s.with_workspace(|ws| {
        ws.synced.runs.iter().find(|r| &r.id == run_id).cloned()
    });
    let Some(run) = run_opt else {
        return run_screen(s, run_id.0.as_ref(), layout, t);
    };

    let pad_x = if layout.is_phone() { sp(3.5) } else { sp(6.0) };
    let is_phone = layout.is_phone();
    let thread_w = size::THREAD.min(content_width(s, layout));
    let branch = s
        .runs
        .iter()
        .find(|r| r.id == run.id.0.as_ref())
        .map(|r| r.branch.clone())
        .unwrap_or_else(|| "main".to_owned());

    let run_head = col()
        .w_full()
        .min_w(0.0)
        .items_start()
        .gap(sp(2.5))
        .pb(sp(3.5))
        .child(pieces::name_tag(&branch, t))
        .child(pieces::page_title(&run.title, is_phone, t));

    let mut feed_items: Vec<El> = Vec::new();
    for (idx, item) in run.items.iter().enumerate() {
        match item {
            Item::User(body) => {
                let at_msg = AtMessage {
                    run: run.info(),
                    index: idx,
                    text: body.clone(),
                };
                let custom =
                    drawn_point(s, points::USER_MESSAGE, &at_msg, thread_w);
                if !custom.is_empty() {
                    feed_items.push(
                        col().w_full().min_w(0.0).pb(sp(3.5)).children(custom),
                    );
                } else {
                    feed_items.push(
                        col()
                            .w_full()
                            .min_w(0.0)
                            .pb(sp(3.5))
                            .child(pieces::you_message("C", body, t)),
                    );
                }
            }
            Item::Text(body) | Item::Heiko(body) => {
                feed_items.push(
                    col()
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
                );
            }
            Item::Tool(card) => {
                feed_items.push(render_live_tool_card(
                    s, &run, card, thread_w, is_phone, t,
                ));
            }
            _ => {}
        }
    }

    let at_run = AtRun { run: run.info() };
    for extra in drawn_point(s, points::RUN_BANNER, &at_run, thread_w) {
        feed_items.push(extra);
    }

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
                .children(feed_items),
        );

    let replaced = drawn_point(s, points::COMPOSER, &at_run, thread_w);
    let composer_inner = if !replaced.is_empty() {
        col().w_full().min_w(0.0).gap(sp(2.0)).children(replaced)
    } else {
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
        )
    };

    let composer_wrap = col()
        .w_full()
        .min_w(0.0)
        .items_center()
        .px(pad_x)
        .pb(sp(4.0))
        .child(
            col()
                .w_full()
                .max_w(size::THREAD)
                .min_w(0.0)
                .child(composer_inner),
        );

    col()
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .child(feed)
        .child(composer_wrap)
}

fn render_live_tool_card(
    s: &RuneShellState,
    run: &RunView,
    card: &ToolCard,
    thread_w: f32,
    _is_phone: bool,
    t: &Theme,
) -> El {
    let at = AtCard {
        run: run.info(),
        call_id: card.call_id.clone(),
        tool: card.tool.clone(),
        keys: card.anchors.iter().map(|(_, k)| k.clone()).collect(),
        data: card.data.clone(),
        summary: card.summary.clone(),
        cut: card.cut.as_deref().cloned(),
    };
    let (drew, step) = if card.dropped.is_none() {
        contributions_by(s, points::CARD, &at)
            .into_iter()
            .next()
            .map_or((None, Step::default()), |(p, st)| (Some(p), st))
    } else {
        (None, Step::default())
    };

    let state: Option<State> = if step.waits {
        Some(State::Asks)
    } else if step.failed.is_some() {
        Some(State::Failing)
    } else if step.going {
        Some(State::Working)
    } else {
        match &card.state {
            ToolState::Running => Some(State::Working),
            ToolState::Failed(_) | ToolState::Blocked { .. } => {
                Some(State::Failing)
            }
            ToolState::Flagged { .. } => Some(State::Asks),
            ToolState::Done { .. } => None,
        }
    };

    let mark_text =
        state.map_or("none".to_owned(), |st| format!("{st:?}").to_lowercase());
    let lead_glyph = match state {
        Some(st) => pieces::status_icon(st, t),
        None => pieces::feed_icon(pieces::tool_icon(&card.tool, step.kind), t),
    };
    let lead = row()
        .key(format!("mark-{}", card.call_id))
        .role("mark")
        .label(mark_text)
        .center_y()
        .shrink_by(0.0)
        .child(lead_glyph);

    let subject = step.subject.clone().unwrap_or_else(|| card.summary.clone());
    let said = step
        .receipt
        .iter()
        .map(Receipt::text)
        .collect::<Vec<_>>()
        .join(" · ");
    let receipt_text = if !said.is_empty() {
        said
    } else {
        match &card.state {
            ToolState::Done { summary } => summary.clone().unwrap_or_default(),
            ToolState::Failed(err) => err.clone(),
            ToolState::Blocked { reason, .. } => reason.clone(),
            ToolState::Running | ToolState::Flagged { .. } => String::new(),
        }
    };

    let receipt_el = (!receipt_text.is_empty()).then(|| {
        row()
            .key(format!("receipt-{}", card.call_id))
            .role("receipt")
            .label(receipt_text.clone())
            .center_y()
            .shrink_by(0.0)
            .child(
                text(&receipt_text)
                    .font(text_style(Type::CAPTION))
                    .color(t.dim)
                    .truncate(),
            )
    });

    let is_path = !matches!(
        step.kind,
        None | Some(heiko_ui_data::theme::ToolKind::People)
    );
    let row_el =
        pieces::feed_row(lead, &card.tool, &subject, is_path, receipt_el, t);

    let mut out = col()
        .key(format!("tool-{}", card.call_id))
        .w_full()
        .min_w(0.0)
        .child(pieces::feed_line(true, t))
        .child(row_el);

    if let (Some(plugin), Some(action_node)) = (drew, step.action.as_ref()) {
        let origin = Origin {
            run: Some(run.id.clone()),
            params: Default::default(),
        };
        out = out.child(plugin_tree(
            s,
            plugin,
            &format!("{plugin}-card-{}-action", card.call_id),
            action_node,
            origin,
            thread_w,
        ));
    }

    out
}

fn models_screen(s: &RuneShellState, layout: ShellLayout, t: &Theme) -> El {
    let mut rows = col().w_full().min_w(0.0).gap(sp(3.0));

    if s.workspace_backed {
        let width = content_width(s, layout);
        for panel in drawn_point(s, points::MODELS, &AtApp, width) {
            rows = rows.child(panel);
        }
    }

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
                                "{} · {} · {} context",
                                model.id,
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
                    if state.workspace_backed
                        && let Some(erased) = registry().get(&name)
                        && let Some(first_page) = erased.pages().first()
                    {
                        state.navigate_workspace(Route::Plugin {
                            plugin: name.clone(),
                            page: first_page.name.to_owned(),
                            params: Default::default(),
                        });
                        return;
                    }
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
    let add_btn = pieces::btn(
        "Add a repository",
        BtnKind::Primary,
        if layout.is_phone() {
            BtnSize::Touch
        } else {
            BtnSize::Medium
        },
        t,
    )
    .key("add-repository")
    .on_press(|state: &mut RuneShellState| {
        if state.workspace_backed {
            let meta = plugin_setup_meta(state);
            state.update_workspace(|ws| {
                let events = ws.pick_repos(&meta);
                ((), events)
            });
        }
    });

    let mut rows = col()
        .w_full()
        .min_w(0.0)
        .gap(sp(2.5))
        .child(row().w_full().min_w(0.0).child(add_btn));

    for repo in &s.repositories {
        let repo_name = repo.name.clone();
        let is_open = s.repo_row_menu.as_deref() == Some(repo.name.as_str());
        let mut card = col()
            .w_full()
            .min_w(0.0)
            .radius(radius::CARD)
            .fill(t.card)
            .border(size::LINE, t.border)
            .child(
                row()
                    .key(format!("repo-{}", repo.name))
                    .role("button")
                    .label(repo.name.clone())
                    .focusable(true)
                    .w_full()
                    .min_w(0.0)
                    .min_h(size::SETTING_ROW)
                    .px(sp(3.5))
                    .py(sp(2.5))
                    .center_y()
                    .justify_between()
                    .gap(sp(2.0))
                    .cursor(Cursor::Pointer)
                    .hover_fill(t.raised)
                    .on_press(move |state: &mut RuneShellState| {
                        if state.repo_row_menu.as_deref()
                            == Some(repo_name.as_str())
                        {
                            state.repo_row_menu = None;
                        } else {
                            state.repo_row_menu = Some(repo_name.clone());
                        }
                    })
                    .child(
                        row()
                            .grow(1.0)
                            .min_w(0.0)
                            .center_y()
                            .gap(sp(2.5))
                            .child(icon(
                                Icon::Branch,
                                IconSize::LARGE,
                                t.text_soft,
                            ))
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
                            format!("{} open PRs", repo.changed_files)
                        })
                        .font(text_style(Type::NUM))
                        .color(t.muted),
                    ),
            );
        if is_open {
            card = card.child(
                row()
                    .w_full()
                    .min_w(0.0)
                    .px(sp(3.5))
                    .py(sp(2.5))
                    .gap(sp(2.0))
                    .flex_wrap()
                    .border_sides([size::LINE, 0.0, 0.0, 0.0], t.hairline)
                    .child(
                        text(format!("Branch: {}", repo.branch))
                            .font(text_style(Type::CAPTION))
                            .color(t.dim),
                    ),
            );
        }
        rows = rows.child(card);
    }

    page_shell(layout, "Repositories", rows, t)
}

fn plugin_page_screen(
    s: &RuneShellState,
    plugin_name: &str,
    page: &str,
    params: &std::collections::BTreeMap<String, String>,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let Some(erased) = registry().get(plugin_name) else {
        return page_shell(
            layout,
            plugin_name,
            text(format!("Plugin '{plugin_name}' is not installed."))
                .font(text_style(Type::BODY))
                .color(t.muted),
            t,
        );
    };
    let name = erased.name();
    let (drawn, _) = with_plugin(s, erased.as_ref(), None, params, |p, env| {
        p.draw_page(page, env)
    });
    let (title_opt, _) =
        with_plugin(s, erased.as_ref(), None, params, |p, env| {
            p.page_title(page, env)
        });
    let title = title_opt.unwrap_or_else(|| page.to_owned());
    let Some((node, framed)) = drawn else {
        return page_shell(
            layout,
            &title,
            text("Nothing to show on this page.")
                .font(text_style(Type::BODY))
                .color(t.muted),
            t,
        );
    };
    let origin = Origin {
        run: None,
        params: params.clone(),
    };
    let width = if framed {
        content_width(s, layout)
    } else if layout.is_phone() {
        s.screen_width()
    } else {
        (s.screen_width() - size::SIDEBAR).max(320.0)
    };
    let tree_el = plugin_tree(
        s,
        name,
        &format!("{name}-page-{page}"),
        &node,
        origin,
        width,
    );
    if framed {
        page_shell(layout, &title, tree_el, t)
    } else {
        col()
            .w_full()
            .h_full()
            .min_w(0.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(tree_el)
    }
}

fn runs_phone_screen(s: &RuneShellState, layout: ShellLayout, t: &Theme) -> El {
    let mut rows = col().w_full().min_w(0.0).gap(sp(2.0));
    for run in &s.runs {
        let run_id = run.id.clone();
        let st = run_state(run);
        rows = rows.child(
            row()
                .key(format!("runs-row-{}", run.id))
                .role("button")
                .label(run.title.clone())
                .focusable(true)
                .w_full()
                .min_w(0.0)
                .min_h(size::SETTING_ROW)
                .px(sp(3.0))
                .py(sp(2.5))
                .center_y()
                .gap(sp(2.5))
                .radius(radius::CARD)
                .fill(t.card)
                .border(size::LINE, t.border)
                .cursor(Cursor::Pointer)
                .on_press(move |state: &mut RuneShellState| {
                    state.navigate_workspace(Route::Run(
                        heiko_agent::tool::RunId(run_id.as_str().into()),
                    ));
                })
                .child(pieces::status_icon(st, t))
                .child(
                    text(&run.title)
                        .font(text_style(Type::ENTRY))
                        .color(t.text)
                        .truncate()
                        .grow(1.0)
                        .min_w(0.0),
                ),
        );
    }
    page_shell(layout, "Runs", rows, t)
}

fn more_phone_screen(
    _s: &RuneShellState,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let nav_items: [(&str, &str, Route); 4] = [
        ("more-repos", "Repositories", Route::Repositories),
        ("more-plugins", "Plugins", Route::Plugins),
        ("more-history", "History", Route::History),
        ("more-models", "Models and accounts", Route::Models),
    ];
    let mut rows = col().w_full().min_w(0.0).gap(sp(2.0));
    for (key, label, target) in nav_items {
        rows = rows.child(
            row()
                .key(key)
                .role("button")
                .label(label)
                .focusable(true)
                .w_full()
                .min_w(0.0)
                .min_h(size::SETTING_ROW)
                .px(sp(3.5))
                .py(sp(2.5))
                .center_y()
                .justify_between()
                .radius(radius::CARD)
                .fill(t.card)
                .border(size::LINE, t.border)
                .cursor(Cursor::Pointer)
                .on_press(move |state: &mut RuneShellState| {
                    state.navigate_workspace(target.clone());
                })
                .child(text(label).font(text_style(Type::ENTRY)).color(t.text))
                .child(icon(Icon::Chevron, IconSize::SMALL, t.dim)),
        );
    }
    page_shell(layout, "More", rows, t)
}

fn compare_screen(
    s: &RuneShellState,
    main_id: &heiko_agent::tool::RunId,
    fork_id: &heiko_agent::tool::RunId,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let main_title = s
        .runs
        .iter()
        .find(|r| r.id == main_id.0.as_ref())
        .map(|r| r.title.clone())
        .unwrap_or_else(|| main_id.0.to_string());
    let fork_title = s
        .runs
        .iter()
        .find(|r| r.id == fork_id.0.as_ref())
        .map(|r| r.title.clone())
        .unwrap_or_else(|| fork_id.0.to_string());

    let body = col()
        .w_full()
        .min_w(0.0)
        .gap(sp(3.0))
        .child(
            col()
                .w_full()
                .min_w(0.0)
                .padding(sp(3.5))
                .gap(sp(1.5))
                .radius(radius::CARD)
                .fill(t.card)
                .border(size::LINE, t.border)
                .child(
                    text("Main").font(text_style(Type::CAPTION)).color(t.dim),
                )
                .child(
                    text(main_title)
                        .font(text_style(Type::ENTRY))
                        .color(t.text)
                        .wrap(),
                ),
        )
        .child(
            col()
                .w_full()
                .min_w(0.0)
                .padding(sp(3.5))
                .gap(sp(1.5))
                .radius(radius::CARD)
                .fill(t.card)
                .border(size::LINE, t.border)
                .child(
                    text("Fork").font(text_style(Type::CAPTION)).color(t.dim),
                )
                .child(
                    text(fork_title)
                        .font(text_style(Type::ENTRY))
                        .color(t.text)
                        .wrap(),
                ),
        );
    page_shell(layout, "Compare", body, t)
}

fn plan_screen(
    s: &RuneShellState,
    run_id: &heiko_agent::tool::RunId,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let run_opt = s.with_workspace(|ws| {
        ws.synced.runs.iter().find(|r| &r.id == run_id).cloned()
    });
    let mut body = col().w_full().min_w(0.0).gap(sp(3.0));
    if let Some(run) = run_opt {
        body = body.child(
            text(&run.title)
                .font(text_style(Type::SECTION))
                .color(t.text)
                .wrap(),
        );
    } else {
        body = body.child(
            text("No plan available for this run.")
                .font(text_style(Type::BODY))
                .color(t.muted),
        );
    }
    page_shell(layout, "Plan", body, t)
}

fn pull_request_screen(
    s: &RuneShellState,
    run_id: &heiko_agent::tool::RunId,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let (title, pr_url) = s.with_workspace(|ws| {
        let run = ws.synced.runs.iter().find(|r| &r.id == run_id);
        let title = run
            .map(|r| r.title.clone())
            .unwrap_or_else(|| "Pull request".to_owned());
        let url = ws
            .synced
            .pull_requests
            .get(run_id)
            .map(|p| format!("{} ({} -> {})", p.repo_name, p.head, p.base));
        (title, url)
    });
    let mut card = col()
        .w_full()
        .min_w(0.0)
        .padding(sp(4.0))
        .gap(sp(2.0))
        .radius(radius::CARD)
        .fill(t.card)
        .border(size::LINE, t.border)
        .child(
            text(title)
                .font(text_style(Type::SECTION))
                .color(t.bright)
                .wrap(),
        );
    if let Some(url) = pr_url {
        card = card.child(
            text(url)
                .font(text_style(Type::PATH))
                .color(t.accent_text)
                .wrap(),
        );
    } else {
        card = card.child(
            text("Ready to open a pull request for this run.")
                .font(text_style(Type::BODY))
                .color(t.text_soft)
                .wrap(),
        );
    }
    page_shell(layout, "Pull request", card, t)
}

fn issues_screen(
    s: &RuneShellState,
    view: IssuesView,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let title = match view {
        IssuesView::Board | IssuesView::List | IssuesView::Page(_) => "Issues",
    };
    let mut body = col().w_full().min_w(0.0).gap(sp(3.0));
    if let Some(proj_id) = s.selected_project.clone() {
        let at = AtProject {
            project: proj_id.into(),
        };
        let books = contributions_by(s, points::ISSUES, &at);
        if books.is_empty() {
            body = body.child(
                text("No issues in this project.")
                    .font(text_style(Type::BODY))
                    .color(t.muted),
            );
        } else {
            for (_, book) in books {
                for issue in book.issues.iter().take(24) {
                    let issue_id = issue.id.clone();
                    body = body.child(
                        row()
                            .key(format!("issue-{}", issue.id))
                            .role("button")
                            .label(issue.title.clone())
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
                                state.navigate_workspace(Route::issue(
                                    issue_id.clone(),
                                ));
                            })
                            .child(
                                text(&issue.title)
                                    .font(text_style(Type::ENTRY))
                                    .color(t.text)
                                    .truncate()
                                    .grow(1.0)
                                    .min_w(0.0),
                            )
                            .child(pieces::mono_pill(&issue.id, t)),
                    );
                }
            }
        }
    }
    page_shell(layout, title, body, t)
}

fn issue_screen(
    s: &RuneShellState,
    issue_id: &str,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let mut found_title = issue_id.to_owned();
    let mut found_body = String::new();
    if let Some(proj_id) = s.selected_project.clone() {
        let at = AtProject {
            project: proj_id.into(),
        };
        for (_, book) in contributions_by(s, points::ISSUES, &at) {
            if let Some(issue) = book.issues.iter().find(|i| i.id == issue_id) {
                found_title = issue.title.clone();
                found_body = issue.description.clone();
                break;
            }
        }
    }
    let body = col()
        .w_full()
        .min_w(0.0)
        .gap(sp(3.0))
        .child(pieces::mono_pill(issue_id, t))
        .child(
            text(if found_body.is_empty() {
                "No description."
            } else {
                &found_body
            })
            .font(text_style(Type::BODY))
            .color(t.text_soft)
            .wrap(),
        );
    page_shell(layout, &found_title, body, t)
}

fn pairing_screen(
    _s: &RuneShellState,
    step: PairStep,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let (heading, subtitle) = match step {
        PairStep::Welcome => (
            "Pair with your computer",
            "Scan the QR code from heiko on your computer or enter its address to connect.",
        ),
        PairStep::Scan => (
            "Scan pairing code",
            "Point your camera at the QR code shown on your computer.",
        ),
        PairStep::Address => (
            "Enter computer address",
            "Type your computer's address and pairing code to connect.",
        ),
        PairStep::Paired => (
            "Paired",
            "Connected to your computer. Your runs and inbox will stay in sync.",
        ),
        PairStep::Unreachable => (
            "Computer unreachable",
            "Check that heiko is running on your computer and try again.",
        ),
    };
    let body = col().w_full().min_w(0.0).gap(sp(3.0)).child(
        col()
            .w_full()
            .min_w(0.0)
            .padding(sp(4.0))
            .gap(sp(2.0))
            .radius(radius::CARD)
            .fill(t.card)
            .border(size::LINE, t.border)
            .child(
                text(heading)
                    .font(text_style(Type::SECTION))
                    .color(t.bright)
                    .wrap(),
            )
            .child(
                text(subtitle)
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
            .child(pieces::prop_row(
                "Mode",
                pieces::pill(s.selected_effort.label(), &t),
                &t,
            ))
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

    let event_count =
        s.active_run().map(|run| run.transcript.len()).unwrap_or(0);

    let mut footer = col().w_full().min_w(0.0).child(
        row()
            .key("inspector-details-toggle")
            .role("button")
            .label("Details")
            .focusable(true)
            .w_full()
            .min_w(0.0)
            .h(size::TOP_BAR)
            .px(sp(4.5))
            .center_y()
            .justify_between()
            .cursor(Cursor::Pointer)
            .hover_fill(t.card)
            .border_sides([size::LINE, 0.0, 0.0, 0.0], t.hairline)
            .on_press(|state: &mut RuneShellState| {
                state.apply(ShellAction::ToggleInspectorDetails);
            })
            .child(
                text("Details")
                    .font(text_style(Type::CONTROL))
                    .color(t.text_soft),
            )
            .child(icon(Icon::Chevron, IconSize::SMALL, t.dim)),
    );

    if s.inspector_events_open {
        let mut events_list = col()
            .key("inspector-events-list")
            .w_full()
            .min_w(0.0)
            .max_h(180.0)
            .px(sp(4.5))
            .py(sp(2.0))
            .gap(sp(1.0))
            .border_sides([size::LINE, 0.0, 0.0, 0.0], t.hairline)
            .scroll(ScrollSpec {
                stick_bottom: false,
            });
        if let Some(run) = s.active_run()
            && !run.transcript.is_empty()
        {
            for item in run.transcript.iter().rev().take(10) {
                let summary = match item {
                    TranscriptItem::User { body, .. } => {
                        format!("User: {body}")
                    }
                    TranscriptItem::Assistant { body, .. } => {
                        format!("Assistant: {body}")
                    }
                    TranscriptItem::Step { step, .. } => {
                        format!("{} {}", step.verb, step.subject)
                    }
                };
                events_list = events_list.child(
                    text(summary)
                        .font(text_style(Type::CAPTION))
                        .color(t.muted)
                        .truncate(),
                );
            }
        } else {
            events_list = events_list.child(
                text("No events yet.")
                    .font(text_style(Type::CAPTION))
                    .color(t.dim),
            );
        }
        footer = footer.child(events_list);
    }

    footer = footer.child(
        row()
            .key("inspector-events-toggle")
            .role("button")
            .label("Events")
            .focusable(true)
            .w_full()
            .min_w(0.0)
            .h(size::TOP_BAR)
            .px(sp(4.5))
            .center_y()
            .justify_between()
            .cursor(Cursor::Pointer)
            .hover_fill(t.card)
            .border_sides([size::LINE, 0.0, 0.0, 0.0], t.hairline)
            .on_press(|state: &mut RuneShellState| {
                state.apply(ShellAction::ToggleInspectorEvents);
            })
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
                        text(event_count.to_string())
                            .font(text_style(Type::CAPTION))
                            .color(t.dim),
                    )
                    .child(icon(Icon::Up, IconSize::SMALL, t.dim)),
            ),
    );

    let mut panel = col()
        .key("shell-inspector")
        .w(size::PROPS)
        .h_full()
        .shrink_by(0.0)
        .min_h(0.0)
        .fill(t.bg)
        .border_sides([0.0, 0.0, 0.0, size::LINE], t.hairline);
    if s.inspector_details_open {
        panel = panel.child(upper);
    }
    panel.child(spacer()).child(footer)
}
