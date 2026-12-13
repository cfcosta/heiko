//! Flat-printed ADR 0057 / ADR 0075 screen views for Heiko's Rune shell.

use std::rc::Rc;

use heiko_ui_data::theme::control;
use heiko_ui_kit_rune::{
    assets::{Icon, State, icon},
    pieces::{self, BtnKind, BtnSize, ComposerLook, Hang, Phrase},
    theme::{
        IconSize,
        Theme,
        Type,
        Weight,
        radius,
        size,
        sp,
        text_style,
        text_style_weighted,
    },
};
use heiko_ui_plugin::{
    points::{self, AtAnchor, AtApp, AtCard, AtMessage, AtProject, AtRun},
    step::{Body, Receipt, Step},
    tree::{Node, StepState, Tone as TreeTone, open_key},
};
use heiko_ui_state::{
    plugins::{Origin, registry},
    route::Route,
    view::{
        Ending,
        Item,
        RunStatus as ViewRunStatus,
        RunView,
        ToolCard,
        ToolState,
    },
};
use rune::{
    Cursor,
    El,
    ScrollSpec,
    col,
    edit_access,
    el,
    hairline,
    row,
    text,
    text_input,
    tok,
};

use crate::{
    bridge::{
        format_retry_label,
        format_stop_notice,
        resolve_run_repository_names,
    },
    plugins::{
        contributions_by,
        drawn_point,
        handle_plugin_act,
        plugin_tree,
        with_plugin,
    },
    setup_screen::render_setup_shell,
    state::{
        InboxItem,
        PendingSteer,
        RunStatus,
        RunSummary,
        RuneShellState,
        ShellAction,
        ShellLayout,
        ShellRoute,
        SpineStep,
        SpineStepState,
        SteeringDelivery,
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

pub(crate) fn status_display_label(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Running => "Working",
        RunStatus::Waiting => "Waiting",
        RunStatus::Done => "Done",
        RunStatus::Failed => "Failed",
        RunStatus::Stopped => "Stopped",
    }
}

fn composer_model_name(s: &RuneShellState) -> &str {
    // This is the model for the next turn, not the model of the last reply.
    s.models
        .iter()
        .find(|m| m.active)
        .or_else(|| s.models.first())
        .map(|m| m.id.as_str())
        .unwrap_or("gpt-6.2-sol")
}

/// Renders the active route inside the shell's main content panel.
pub fn render_screen(
    s: &RuneShellState,
    layout: ShellLayout,
    mount_modal: &dyn Fn(El),
) -> El {
    render_screen_with_options(s, layout, mount_modal, true)
}

pub(crate) fn render_screen_with_options(
    s: &RuneShellState,
    layout: ShellLayout,
    mount_modal: &dyn Fn(El),
    include_run_header: bool,
) -> El {
    let t = Theme::heiko();
    let route = s.with_workspace(|ws| ws.route().clone());
    match route {
        Route::Inbox { .. } => inbox_screen(s, layout, &t),
        Route::NewRun => new_run_screen(s, layout, &t),
        Route::Run(run_id) => {
            workspace_run_screen(s, &run_id, layout, &t, include_run_header)
        }
        Route::Runs => runs_phone_screen(s, layout, &t),
        Route::More => more_phone_screen(s, layout, &t),
        Route::History => history_screen(s, layout, &t),
        Route::Models => models_screen(s, layout, &t),
        Route::Plugins => {
            crate::repos_plugins_screens::plugins_screen(s, layout, &t)
        }
        Route::Repositories => {
            crate::repos_plugins_screens::repositories_screen(s, layout, &t)
        }
        Route::Workspace => {
            crate::workspace_screen::workspace_screen(s, layout, &t)
        }
        Route::Active => crate::active_screen::active_screen(s, layout, &t),
        Route::Setup(step) => {
            render_setup_shell(s, step, layout.is_phone(), 0.0, &t)
        }
        Route::Pair(step) => {
            crate::pairing_screen::pairing_screen(s, step, layout, &t)
        }
        Route::Compare { main, fork } => {
            crate::review_screens::compare_screen(s, &main, &fork, layout, &t)
        }
        Route::Plan(run_id) => {
            crate::review_screens::plan_screen(s, &run_id, layout, &t)
        }
        Route::PullRequest(run_id) => {
            crate::review_screens::pull_request_screen(s, &run_id, layout, &t)
        }
        Route::Issues { view, .. } => {
            crate::issues_screen::issues_screen(s, view, layout, &t)
        }
        Route::Issue { issue } => {
            crate::issues_screen::issue_screen(s, &issue, layout, &t)
        }
        Route::Plugin {
            plugin,
            page,
            params,
        } => plugin_page_screen(
            s,
            &plugin,
            &page,
            &params,
            layout,
            &t,
            mount_modal,
        ),
    }
}

pub(crate) fn page_shell(
    layout: ShellLayout,
    title: &str,
    body: El,
    t: &Theme,
) -> El {
    page_shell_with_action(layout, title, None, body, t)
}

pub(crate) fn page_shell_with_action(
    layout: ShellLayout,
    title: &str,
    action: Option<El>,
    body: El,
    t: &Theme,
) -> El {
    let pad_x = if layout.is_phone() { sp(4.0) } else { sp(6.0) };
    let pad_y = if layout.is_phone() { sp(4.0) } else { sp(5.0) };

    let header = match action {
        Some(el) => row()
            .w_full()
            .min_w(0.0)
            .center_y()
            .justify_between()
            .gap(sp(2.0))
            .child(pieces::page_title(title, layout.is_phone(), t))
            .child(el),
        None => pieces::page_title(title, layout.is_phone(), t),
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
                .child(header)
                .child(hairline(t.hairline).w_full())
                .child(body),
        )
}

// ── Inbox screen (two-pane on desktop/narrow, single-column on phone) ─────────

fn inbox_tabs(
    is_done_tab: bool,
    waiting_count: usize,
    done_count: usize,
    is_phone: bool,
    t: &Theme,
) -> El {
    let tab_h = if is_phone { size::TOUCH } else { size::TAB };
    let pad_x = if is_phone { sp(2.5) } else { sp(2.0) };

    let waiting_tab = row()
        .key("inbox-tab-waiting")
        .role("tab")
        .label("Waiting")
        .checked(!is_done_tab)
        .focusable(true)
        .center_y()
        .gap(sp(1.5))
        .h(tab_h)
        .px(pad_x)
        .radius(radius::CONTROL)
        .cursor(Cursor::Pointer)
        .fill(if !is_done_tab {
            t.card
        } else {
            rune::Color::TRANSPARENT
        })
        .hover_fill(t.card)
        .on_press(|state: &mut RuneShellState| {
            state.apply(ShellAction::SetInboxDone(false));
        })
        .child(
            text("Waiting")
                .font(text_style(Type::CONTROL))
                .color(if !is_done_tab { t.text } else { t.dim }),
        )
        .child(pieces::badge(
            waiting_count.to_string(),
            waiting_count > 0,
            t,
        ));

    let mut done_tab = row()
        .key("inbox-tab-done")
        .role("tab")
        .label("Done")
        .checked(is_done_tab)
        .focusable(true)
        .center_y()
        .gap(sp(1.5))
        .h(tab_h)
        .px(pad_x)
        .radius(radius::CONTROL)
        .cursor(Cursor::Pointer)
        .fill(if is_done_tab {
            t.card
        } else {
            rune::Color::TRANSPARENT
        })
        .hover_fill(t.card)
        .on_press(|state: &mut RuneShellState| {
            state.apply(ShellAction::SetInboxDone(true));
        })
        .child(
            text("Done")
                .font(text_style(Type::CONTROL))
                .color(if is_done_tab { t.text } else { t.dim }),
        );
    if done_count > 0 {
        done_tab =
            done_tab.child(pieces::badge(done_count.to_string(), false, t));
    }

    row()
        .center_y()
        .gap(if is_phone { sp(2.0) } else { sp(1.5) })
        .child(waiting_tab)
        .child(done_tab)
}

fn inbox_screen(s: &RuneShellState, layout: ShellLayout, t: &Theme) -> El {
    if layout.is_phone() {
        return phone_inbox_screen(s, t);
    }

    let left_w = if layout == ShellLayout::Desktop {
        320.0
    } else {
        256.0
    };
    let waiting_count = s.attention_count();
    let done_count = s.done_inbox_count();
    let is_done_tab = s.is_inbox_done_tab();

    let left_header = row()
        .w_full()
        .h(size::TOP_BAR)
        .min_w(0.0)
        .px(sp(3.5))
        .center_y()
        .justify_between()
        .gap(sp(2.0))
        .border_sides([0.0, 0.0, size::LINE, 0.0], t.border)
        .child(inbox_tabs(is_done_tab, waiting_count, done_count, false, t))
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
        .child(render_inbox_list(s, false, is_done_tab, t));

    let left_pane = col()
        .w(left_w)
        .h_full()
        .shrink_by(0.0)
        .min_h(0.0)
        .border_sides([0.0, size::LINE, 0.0, 0.0], t.hairline)
        .child(left_header)
        .child(left_list);

    let preview_pane = render_inbox_preview(s, layout, is_done_tab, t);

    row()
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .child(left_pane)
        .child(preview_pane)
}

fn phone_inbox_screen(s: &RuneShellState, t: &Theme) -> El {
    let waiting_count = s.attention_count();
    let done_count = s.done_inbox_count();
    let is_done_tab = s.is_inbox_done_tab();
    let tab_strip = row()
        .w_full()
        .min_w(0.0)
        .px(sp(3.5))
        .py(sp(2.0))
        .center_y()
        .border_sides([0.0, 0.0, size::LINE, 0.0], t.hairline)
        .child(inbox_tabs(is_done_tab, waiting_count, done_count, true, t));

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
                .child(render_inbox_list(s, true, is_done_tab, t)),
        )
}

fn render_inbox_list(
    s: &RuneShellState,
    is_phone: bool,
    is_done_tab: bool,
    t: &Theme,
) -> El {
    let mut list = col().w_full().min_w(0.0);

    if is_done_tab {
        let done_items = s.done_inbox_entries();
        if done_items.is_empty() {
            return list.child(
                row()
                    .key("inbox-done-empty")
                    .w_full()
                    .padding(sp(5.0))
                    .child(
                        text("No resolved items yet.")
                            .font(text_style(Type::BODY))
                            .color(t.muted),
                    ),
            );
        }
        let preview_id = s.done_preview_item().map(|p| p.id);
        for entry in done_items {
            let selected =
                !is_phone && preview_id.as_deref() == Some(entry.id.as_str());
            let entry_id = entry.id.clone();
            let run_id = entry.run_id.clone();
            let legacy_key = entry
                .id
                .strip_prefix("inbox-plugin/")
                .and_then(|qualified| qualified.split_once('/'))
                .map_or(entry.id.as_str(), |(_, item)| item);
            let mut r = row()
                .key(format!("inbox-done-item-{legacy_key}"))
                .role("button")
                .label(entry.title.clone())
                .checked(selected)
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
                    if is_phone {
                        if let Some(run_id) = run_id.clone() {
                            state.apply(ShellAction::Navigate(
                                ShellRoute::Run(run_id),
                            ));
                        }
                    } else {
                        state.apply(ShellAction::SelectInboxItem(
                            entry_id.clone(),
                        ));
                    }
                });
            r = if selected {
                r.fill(t.card)
            } else {
                r.hover_fill(t.card)
            };
            let caption = if entry.resolution.is_empty() {
                entry.summary.clone()
            } else {
                entry.resolution.clone()
            };
            list = list.child(
                r.child(
                    row().pt(sp(0.5)).child(pieces::status_icon(State::Met, t)),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(sp(0.75))
                        .child(
                            text(&entry.title)
                                .font(text_style_weighted(
                                    Type::ENTRY,
                                    Weight::SEMIBOLD,
                                ))
                                .color(t.text)
                                .truncate(),
                        )
                        .child(
                            text(caption)
                                .font(text_style(Type::CAPTION))
                                .color(t.text_soft)
                                .truncate(),
                        ),
                ),
            );
        }
        return list;
    }

    let waiting_items = s.waiting_inbox_items();
    let plugin_items = s.plugin_inbox_items();

    if waiting_items.is_empty() && plugin_items.is_empty() {
        return list.child(
            row().w_full().padding(sp(5.0)).child(
                text("All caught up.")
                    .font(text_style(Type::BODY))
                    .color(t.muted),
            ),
        );
    }

    let preview_id = s.inbox_preview_item().map(|p| p.id.as_str());
    for item in waiting_items {
        let selected = !is_phone && preview_id == Some(item.id.as_str());
        list = list.child(inbox_row(item, selected, is_phone, t));
    }

    let proj_for_act = s
        .active_workspace_project_id()
        .map(|p| p.0)
        .or_else(|| s.selected_project.clone())
        .unwrap_or_default();
    for (plugin, pitem) in plugin_items {
        list = list.child(inbox_plugin_row(
            plugin,
            &pitem,
            &proj_for_act,
            None,
            t,
        ));
    }

    list
}

pub(crate) fn inbox_plugin_row(
    plugin: &'static str,
    pitem: &heiko_ui_plugin::points::InboxItem,
    project: &str,
    installation: Option<u64>,
    t: &Theme,
) -> El {
    let key = if installation.is_some() {
        format!("inbox-plugin-{plugin}-{}", pitem.id)
    } else {
        format!("inbox-plugin-{}", pitem.id)
    };
    let label = if let Some(installation) = installation {
        let bound_project = project.to_owned();
        let id = pitem.id.clone();
        let selected = crate::state::inbox_plugin_resolution_id(plugin, &id);
        pieces::btn(&pitem.title, BtnKind::Ghost, BtnSize::Small, t)
            .key(format!("inbox-plugin-preview-{plugin}-{id}"))
            .on_press(move |state: &mut RuneShellState| {
                if inbox_plugin_row_current(
                    state,
                    &bound_project,
                    Some(installation),
                ) && state
                    .plugin_inbox_items()
                    .iter()
                    .any(|(owner, item)| *owner == plugin && item.id == id)
                {
                    state.apply(ShellAction::SelectInboxItem(selected.clone()));
                }
            })
    } else {
        text(&pitem.title)
            .font(text_style_weighted(Type::ENTRY, Weight::SEMIBOLD))
            .color(t.text)
            .truncate()
    };
    let mut card = col()
        .key(key)
        .w_full()
        .min_w(0.0)
        .px(sp(3.5))
        .py(sp(2.5))
        .gap(sp(1.5))
        .border_sides([0.0, 0.0, size::LINE, 0.0], t.hairline)
        .child(label);
    if !pitem.line.is_empty() {
        card = card.child(
            text(&pitem.line)
                .font(text_style(Type::CAPTION))
                .color(t.muted)
                .wrap(),
        );
    }
    if !pitem.actions.is_empty() {
        let mut btns = row().w_full().min_w(0.0).gap(sp(1.5)).flex_wrap();
        for (aidx, act) in pitem.actions.iter().enumerate() {
            let expected_action = act.clone();
            let expected_id = pitem.id.clone();
            let proj_param = project.to_owned();
            let run_param = pitem.run.clone();
            btns = btns.child(
                pieces::btn(
                    &act.label,
                    if act.primary {
                        BtnKind::Primary
                    } else {
                        BtnKind::Secondary
                    },
                    BtnSize::Small,
                    t,
                )
                .key(format!("inbox-plugin-act-{}-{aidx}", pitem.id))
                .focusable(true)
                .on_press(move |state: &mut RuneShellState| {
                    if !inbox_plugin_row_current(
                        state,
                        &proj_param,
                        installation,
                    ) {
                        return;
                    }
                    let current = state.plugin_inbox_items().into_iter().find(
                        |(owner, item)| {
                            *owner == plugin
                                && item.id == expected_id
                                && item.run == run_param
                                && item.actions.get(aidx)
                                    == Some(&expected_action)
                        },
                    );
                    if let Some((owner, item)) = current {
                        apply_inbox_plugin_answer(
                            state,
                            owner,
                            &proj_param,
                            &item,
                            &expected_action,
                        );
                    }
                }),
            );
        }
        card = card.child(btns);
    }
    card
}

fn inbox_plugin_row_current(
    state: &RuneShellState,
    project: &str,
    installation: Option<u64>,
) -> bool {
    installation.is_none_or(|expected| matches!(
        &state.window_root, crate::shell::root::ActiveRoot::Installed { installation, .. } if *installation == expected
    )) && state.with_workspace(|workspace| matches!(workspace.route(), Route::Inbox { done: false, .. }))
        && state.active_workspace_project_id().as_ref().is_some_and(|active| active.as_str() == project)
}

pub(crate) fn apply_inbox_plugin_answer(
    state: &mut RuneShellState,
    plugin: &'static str,
    project: &str,
    item: &heiko_ui_plugin::points::InboxItem,
    action: &heiko_ui_plugin::points::InboxAction,
) {
    state.record_resolved_inbox(crate::state::ResolvedInboxItem {
        id: crate::state::inbox_plugin_resolution_id(plugin, &item.id),
        project_id: project.to_owned(),
        run_id: item.run.as_ref().map(|run| run.0.to_string()),
        title: item.title.clone(),
        summary: item.line.clone(),
        resolution: if action.said.trim().is_empty() {
            action.label.clone()
        } else {
            action.said.clone()
        },
    });
    let mut origin = Origin {
        run: item.run.clone(),
        params: Default::default(),
    };
    if !project.is_empty() {
        origin
            .params
            .insert("project".to_owned(), project.to_owned());
    }
    crate::plugins::dispatch_plugin_action(
        state,
        plugin,
        &action.action,
        &action.args,
        &origin,
    );
}

fn inbox_row(
    item: &InboxItem,
    selected: bool,
    is_phone: bool,
    t: &Theme,
) -> El {
    let item_id = item.id.clone();
    let run_id = item.run_id.clone();
    let st = status_to_state(item.status);
    let glyph = pieces::status_icon(st, t);

    let mut r = row()
        .key(format!("inbox-item-{}", item.id))
        .role("button")
        .label(item.title.clone())
        .checked(selected)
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
            if is_phone {
                state.apply(ShellAction::Navigate(ShellRoute::Run(
                    run_id.clone(),
                )));
            } else {
                state.apply(ShellAction::SelectInboxItem(item_id.clone()));
            }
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

pub(crate) fn render_inbox_preview(
    s: &RuneShellState,
    layout: ShellLayout,
    is_done_tab: bool,
    t: &Theme,
) -> El {
    if is_done_tab {
        let Some(entry) = s.done_preview_item() else {
            return col().grow(1.0).h_full().min_w(0.0).center().child(
                text("No resolved items yet.")
                    .font(text_style(Type::BODY))
                    .color(t.dim),
            );
        };
        let mut preview_header = row()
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
                    .child(pieces::status_icon(State::Met, t))
                    .child(
                        text(&entry.title)
                            .font(text_style_weighted(
                                Type::CONTROL,
                                Weight::SEMIBOLD,
                            ))
                            .color(t.text)
                            .truncate()
                            .grow(1.0)
                            .min_w(0.0),
                    ),
            );
        if let Some(open_run_id) = entry.run_id.clone() {
            preview_header = preview_header.child(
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
        }

        let preview_body = inbox_done_body(s, &entry, layout, t);

        return col()
            .grow(1.0)
            .h_full()
            .min_w(0.0)
            .min_h(0.0)
            .child(preview_header)
            .child(preview_body);
    }

    let Some(item) = s.inbox_preview_item() else {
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

    let preview_body = inbox_waiting_body(s, item, layout, t);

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

pub(crate) fn inbox_done_body(
    s: &RuneShellState,
    entry: &crate::state::ResolvedInboxItem,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let run = entry
        .run_id
        .as_deref()
        .and_then(|id| s.runs.iter().find(|r| r.id == id));
    let mut detail = col().w_full().max_w(size::THREAD).min_w(0.0).gap(sp(2.5));
    if !entry.resolution.is_empty() {
        detail = detail.child(
            text(&entry.resolution)
                .font(text_style_weighted(Type::BODY, Weight::SEMIBOLD))
                .color(t.text)
                .wrap(),
        );
    }
    if !entry.summary.is_empty() {
        detail = detail.child(
            text(&entry.summary)
                .font(text_style(Type::BODY))
                .color(t.text_soft)
                .wrap(),
        );
    }
    if let Some(run) = run {
        for item in &run.transcript {
            detail = detail.child(render_transcript_item(
                item,
                layout.is_phone(),
                t,
            ));
        }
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
        .child(detail);

    preview_body
}

pub(crate) fn inbox_waiting_body(
    s: &RuneShellState,
    item: &InboxItem,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let run = s.runs.iter().find(|run| run.id == item.run_id);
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

    preview_body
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
                .children(launch_rows(s, t))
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

/// The active project's launches the host has not started yet (issues
/// #101, #102): one row each, under the composer, so a sent prompt is
/// never just gone. One the host could not start says why, and can be
/// sent again as it was or taken back into the composer.
fn launch_rows(s: &RuneShellState, t: &Theme) -> Option<El> {
    use heiko_ui_state::launch::LaunchState;
    let launches: Vec<heiko_ui_state::launch::Launch> =
        s.with_workspace(|ws| {
            let project = ws.active_project_id().unwrap_or_default();
            ws.launches.of_project(&project).cloned().collect()
        });
    if launches.is_empty() {
        return None;
    }
    let mut rows = col()
        .key("launches")
        .w_full()
        .min_w(0.0)
        .radius(radius::BOX)
        .fill(t.card)
        .border(size::LINE, t.border);
    let count = launches.len();
    for (idx, launch) in launches.into_iter().enumerate() {
        let request = launch.request.clone();
        let (state, word) = match &launch.state {
            LaunchState::Pending => (State::Working, "Starting…"),
            LaunchState::Failed(_) => (State::Failing, "Not started"),
        };
        let head = row()
            .w_full()
            .min_w(0.0)
            .center_y()
            .gap(sp(3.0))
            .child(pieces::status_icon(state, t))
            .child(
                text(launch.headline())
                    .font(text_style(Type::CONTROL))
                    .color(t.text)
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(
                text(word)
                    .key(format!("launch-state-{request}"))
                    .font(text_style(Type::CAPTION))
                    .color(if matches!(state, State::Failing) {
                        t.red
                    } else {
                        t.dim
                    }),
            );
        let mut r = col()
            .key(format!("launch-{request}"))
            .w_full()
            .min_w(0.0)
            .min_h(size::TABLE_ROW)
            .px(sp(3.5))
            .py(sp(2.0))
            .gap(sp(2.0))
            .child(head);
        if let LaunchState::Failed(reason) = &launch.state {
            let (retry, edit, drop) =
                (request.clone(), request.clone(), request.clone());
            r = r
                .child(
                    text(reason)
                        .key(format!("launch-reason-{request}"))
                        .font(text_style(Type::CAPTION))
                        .color(t.muted)
                        .wrap(),
                )
                .child(
                    row()
                        .gap(sp(2.0))
                        .child(
                            pieces::btn(
                                "Retry",
                                BtnKind::Secondary,
                                BtnSize::Small,
                                t,
                            )
                            .key(format!("launch-retry-{request}"))
                            .focusable(true)
                            .on_press(
                                move |state: &mut RuneShellState| {
                                    state.update_workspace(|ws| {
                                        ((), ws.retry_launch(&retry))
                                    });
                                },
                            ),
                        )
                        .child(
                            pieces::btn(
                                "Edit",
                                BtnKind::Secondary,
                                BtnSize::Small,
                                t,
                            )
                            .key(format!("launch-edit-{request}"))
                            .focusable(true)
                            .on_press(
                                move |state: &mut RuneShellState| {
                                    state.edit_launch(&edit);
                                },
                            ),
                        )
                        .child(
                            pieces::btn(
                                "Dismiss",
                                BtnKind::Ghost,
                                BtnSize::Small,
                                t,
                            )
                            .key(format!("launch-dismiss-{request}"))
                            .focusable(true)
                            .on_press(
                                move |state: &mut RuneShellState| {
                                    state.update_workspace(|ws| {
                                        ws.dismiss_launch(&drop);
                                        ((), Vec::new())
                                    });
                                },
                            ),
                        ),
                );
        }
        if idx + 1 != count {
            r = r.border_sides([0.0, 0.0, size::LINE, 0.0], t.hairline);
        }
        rows = rows.child(r);
    }
    Some(rows)
}

fn transcript_user_row() -> El {
    // Keep the same clearance from the activity rows on either side.
    col().w_full().min_w(0.0).py(sp(3.5))
}

fn render_transcript_item(
    item: &TranscriptItem,
    is_phone: bool,
    t: &Theme,
) -> El {
    match item {
        TranscriptItem::User { body, .. } => {
            transcript_user_row().child(pieces::you_message("C", body, t))
        }
        TranscriptItem::Assistant { body, .. } => col()
            .w_full()
            .min_w(0.0)
            .pt(sp(2.0))
            .pb(sp(3.0))
            .child(pieces::feed_line(true, t))
            .child(pieces::feed_said(
                heiko_ui_tree_rune::prose::draw_markdown_prose_with_links(
                    body,
                    &heiko_ui_data::theme::Palette::HEIKO,
                    |state: &mut RuneShellState, url| {
                        state.push_desktop_action(
                            crate::DesktopAction::OpenUrl(url.to_owned()),
                        );
                    },
                ),
                is_phone,
                t,
            )),
        TranscriptItem::Step { step, .. } => {
            render_spine_step(step, is_phone, t)
        }
        TranscriptItem::Notice {
            id,
            label,
            detail,
            is_error,
        } => render_transcript_notice(
            id,
            label,
            detail.as_deref(),
            *is_error,
            false,
            is_phone,
            t,
        ),
    }
}

/// A retry or a stop as one spine row (ADR 0074), its diagnostic hanging
/// under it: red for a failure, a clock for an automatic retry.
fn render_transcript_notice(
    key: &str,
    headline: &str,
    detail: Option<&str>,
    is_error: bool,
    is_retry: bool,
    is_phone: bool,
    t: &Theme,
) -> El {
    let glyph = if is_error {
        pieces::status_icon(State::Failing, t)
    } else if is_retry {
        pieces::feed_icon(Icon::Clock, t)
    } else {
        pieces::feed_icon(Icon::Stop, t)
    };
    let says = text(headline)
        .font(text_style_weighted(Type::CONTROL, Weight::SEMIBOLD))
        .color(if is_error { t.red } else { t.text })
        .wrap_anywhere()
        .shrink();
    let mut out = col()
        .key(key.to_owned())
        .w_full()
        .min_w(0.0)
        .child(pieces::feed_line(true, t))
        .child(pieces::feed_row_of(glyph, says, None, t));
    if let Some(detail) = detail.filter(|d| !d.trim().is_empty()) {
        out = out.child(pieces::feed_said(
            text(detail)
                .font(text_style(Type::CAPTION))
                .color(t.text_soft)
                .wrap_anywhere()
                .selectable(true)
                .shrink(),
            is_phone,
            t,
        ));
    }
    out
}

fn render_ended_run_bar(
    ending: &Ending,
    parent: Option<&heiko_agent::tool::RunId>,
    is_phone: bool,
    t: &Theme,
) -> El {
    let (headline, parent_target) = match ending {
        Ending::Merged { .. } => {
            ("Merged. This run takes no more messages.", None)
        }
        Ending::Landed { on, .. } => (
            "Landed on its parent. This run takes no more messages.",
            Some(on.clone()),
        ),
        Ending::Dropped => {
            ("Dropped. This run takes no more messages.", parent.cloned())
        }
    };

    let mut actions = row().center_y().flex_wrap().gap(sp(2.0));
    if let Some(parent_id) = parent_target {
        actions = actions.child(
            pieces::btn(
                "Open parent run",
                BtnKind::Secondary,
                BtnSize::Small,
                t,
            )
            .key("run-ended-open-parent-btn")
            .on_press(move |state: &mut RuneShellState| {
                state.navigate_workspace(Route::Run(parent_id.clone()));
            }),
        );
    }
    actions = actions.child(
        pieces::btn("New run", BtnKind::Primary, BtnSize::Small, t)
            .key("run-ended-new-run-btn")
            .on_press(|state: &mut RuneShellState| {
                state.navigate_workspace(Route::NewRun);
            }),
    );

    let msg = text(headline)
        .font(text_style(Type::CONTROL))
        .color(t.text_soft)
        .wrap_anywhere()
        .shrink();

    let inner = if is_phone {
        col()
            .w_full()
            .min_w(0.0)
            .gap(sp(2.5))
            .child(msg)
            .child(actions)
    } else {
        row()
            .w_full()
            .min_w(0.0)
            .center_y()
            .justify_between()
            .gap(sp(3.0))
            .child(el().grow(1.0).min_w(0.0).child(msg))
            .child(actions)
    };

    col()
        .key("run-ended-bar")
        .w_full()
        .min_w(0.0)
        .pt(sp(3.0))
        .border_sides([size::LINE, 0.0, 0.0, 0.0], t.hairline)
        .child(inner)
}

/// Renders one ADR 0060 / ADR 0075 spine step directly on the continuous 1px vertical spine.
fn render_spine_step(step: &SpineStep, is_phone: bool, t: &Theme) -> El {
    let hang = if is_phone { Hang::Phone } else { Hang::Feed };
    // A long receipt is cut short rather than pushing the row past a
    // narrow pane, such as the Done inbox's preview on a 720-wide desktop.
    let receipt_el = (!step.receipt.is_empty()).then(|| {
        text(&step.receipt)
            .font(text_style(Type::CAPTION))
            .color(t.dim)
            .truncate()
            .min_w(0.0)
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

pub(crate) type ComposerAuthority = Rc<dyn Fn(&RuneShellState) -> bool>;
pub(crate) type ComposerSubmit = Rc<dyn Fn(&mut RuneShellState)>;

pub(crate) fn draw_inbox_reply(
    state: &RuneShellState,
    layout: ShellLayout,
    theme: &Theme,
    permits: ComposerAuthority,
    submit: ComposerSubmit,
) -> El {
    draw_composer(
        state,
        layout,
        "Send",
        "Or answer in your own words",
        ComposerLook::Run,
        theme,
        Some(permits),
        Some(submit),
        true,
        heiko_ui_client::composer::Mode::Preview,
    )
}

pub(crate) fn draw_scoped_composer(
    state: &RuneShellState,
    layout: ShellLayout,
    theme: &Theme,
    permits: ComposerAuthority,
) -> Option<El> {
    let mode = state.with_workspace(|workspace| {
        crate::shell::client_children::composer_mode(
            workspace,
            workspace.selected_client_run().run(),
        )
    })?;
    let (verb, placeholder, look) = match mode {
        heiko_ui_client::composer::Mode::NewRun => {
            ("Start", "Describe the task", ComposerLook::New)
        }
        heiko_ui_client::composer::Mode::Run => (
            "Send",
            "Steer the run",
            if layout.is_phone() {
                ComposerLook::Phone
            } else {
                ComposerLook::Run
            },
        ),
        heiko_ui_client::composer::Mode::Preview => {
            ("Send", "Or answer in your own words", ComposerLook::Run)
        }
    };
    Some(draw_composer(
        state,
        layout,
        verb,
        placeholder,
        look,
        theme,
        Some(permits),
        None,
        false,
        mode,
    ))
}

fn composer_bar(
    state: &RuneShellState,
    layout: ShellLayout,
    verb: &'static str,
    placeholder: &str,
    look: ComposerLook,
    theme: &Theme,
) -> El {
    let mode = if look == ComposerLook::New {
        heiko_ui_client::composer::Mode::NewRun
    } else {
        heiko_ui_client::composer::Mode::Run
    };
    draw_composer(
        state,
        layout,
        verb,
        placeholder,
        look,
        theme,
        None,
        None,
        true,
        mode,
    )
}

fn draw_composer_field(
    s: &RuneShellState,
    is_new: bool,
    placeholder: &str,
    t: &Theme,
    permits: Option<ComposerAuthority>,
    submit: Option<ComposerSubmit>,
) -> El {
    let field_style = text_style(if is_new {
        Type::COMPOSER_LARGE
    } else {
        Type::COMPOSER
    });
    let may_edit = permits.clone();
    let may_notify = permits.clone();
    let may_paste = permits.clone();
    let may_enter = permits;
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
        .on_edit(edit_access(move |state: &mut RuneShellState| {
            if may_edit.as_ref().is_none_or(|allows| allows(state)) {
                &mut state.composer
            } else {
                state.client_editors.ignore()
            }
        }))
        .on_input_change(move |state: &mut RuneShellState, _tx| {
            if may_notify.as_ref().is_none_or(|allows| allows(state)) {
                state.composer_input_changed();
            }
        })
        .on_input_paste(move |state: &mut RuneShellState, content, _tx| {
            may_paste.as_ref().is_none_or(|allows| allows(state))
                && state.attach_clipboard_content(content)
        })
        .on_submit(move |state: &mut RuneShellState, _tx| {
            if state.composer.is_composing()
                || state.composer_popover.is_open()
                || !state.slash_suggestions().is_empty()
            {
                return;
            }
            if may_enter.as_ref().is_none_or(|allows| allows(state)) {
                if let Some(submit) = &submit {
                    submit(state);
                } else {
                    state.apply(ShellAction::SubmitPrompt);
                }
            }
        });

    if s.focus_plugin_composer {
        field.on_mount(|state: &mut RuneShellState, tx| {
            if std::mem::take(&mut state.focus_plugin_composer) {
                tx.focus_when_shown("composer-input", false);
            }
        })
    } else {
        field
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_composer(
    s: &RuneShellState,
    layout: ShellLayout,
    submit_verb: &'static str,
    placeholder: &str,
    look: ComposerLook,
    t: &Theme,
    permits: Option<ComposerAuthority>,
    submit: Option<ComposerSubmit>,
    wrap_field: bool,
    mode: heiko_ui_client::composer::Mode,
) -> El {
    let suggestions = s.slash_suggestions();
    let is_new = look == ComposerLook::New;
    let model = composer_model_name(s).to_owned();
    let has_speed_picker = s.composer_speeds().count() > 1;

    let mut container = col().w_full().min_w(0.0).gap(sp(2.0));

    if !suggestions.is_empty() {
        container = container
            .on_key_preview(|state: &mut RuneShellState, event, _| {
                matches!(event.key, rune::Key::Escape)
                    && state.dismiss_slash_suggestions()
            })
            .on_any_press(|state: &mut RuneShellState, _, p, _| {
                if p.x < 0.0 || p.y < 0.0 || p.x >= p.w || p.y >= p.h {
                    state.dismiss_slash_suggestions();
                }
            });
        let mut popover = col()
            .key("slash-popover")
            .w_full()
            .min_w(0.0)
            .padding(sp(1.5))
            .gap(sp(0.5))
            .radius(radius::BOX)
            .fill(t.raised)
            .border(size::LINE, t.border_strong);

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

    if s.composer_popover
        .is(crate::machines::ComposerPopover::Model)
        && !s.models.is_empty()
    {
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
            });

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

    if s.composer_popover
        .is(crate::machines::ComposerPopover::Effort)
    {
        let mut picker = col()
            .key("effort-picker-popover")
            .w_full()
            .min_w(0.0)
            .padding(sp(1.5))
            .gap(sp(0.5))
            .radius(radius::BOX)
            .fill(t.raised)
            .border(size::LINE, t.border_strong);
        let efforts = [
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

    if has_speed_picker
        && s.composer_popover
            .is(crate::machines::ComposerPopover::Speed)
    {
        let mut picker = col()
            .key("speed-picker-popover")
            .w_full()
            .min_w(0.0)
            .padding(sp(1.5))
            .gap(sp(0.5))
            .radius(radius::BOX)
            .fill(t.raised)
            .border(size::LINE, t.border_strong);
        for speed in s.composer_speeds() {
            let active = s.selected_speed == speed;
            let label = speed.label();
            picker = picker.child(
                row()
                    .key(format!("pick-speed-{}", label.to_ascii_lowercase()))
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
                        state.apply(ShellAction::SetSpeed(speed));
                    })
                    .child(
                        text(label)
                            .font(text_style(Type::CONTROL))
                            .color(if active { t.accent_text } else { t.text }),
                    )
                    .child(
                        text(if speed.is_standard() {
                            "Default speed"
                        } else {
                            "Increased usage"
                        })
                        .font(text_style(Type::CAPTION))
                        .color(t.muted),
                    ),
            );
        }
        container = container.child(picker);
    }

    if s.composer_popover
        .is(crate::machines::ComposerPopover::Issue)
        && is_new
    {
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
            });
        let (picked, project) = s.with_workspace(|ws| {
            (
                ws.new_run_issue().map(str::to_owned),
                ws.active_project_id(),
            )
        });
        let none_active = picked.is_none();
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
        // Only the active project's issues: a pick is that project's.
        if let Some(project) = project {
            let at = AtProject { project };
            for (_, book) in contributions_by(s, points::ISSUES, &at) {
                for issue in book.issues.iter().take(16) {
                    let id = issue.id.clone();
                    let active = picked.as_deref() == Some(id.as_str());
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

    if s.composer_popover
        .is(crate::machines::ComposerPopover::Mention)
        && !s.repositories.is_empty()
    {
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
            });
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
                        state.composer_popover.close();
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

    let field = if wrap_field {
        let base_permits = permits.clone();
        let submit_from_field = submit.clone();
        s.wrap_composer_field(layout, mode, |authority| {
            let combined: Option<ComposerAuthority> =
                match (&base_permits, authority) {
                    (Some(outer), Some(inner)) => {
                        let outer = Rc::clone(outer);
                        Some(Rc::new(move |state| outer(state) && inner(state)))
                    }
                    (Some(outer), None) => Some(Rc::clone(outer)),
                    (None, Some(inner)) => Some(inner),
                    (None, None) => None,
                };
            draw_composer_field(
                s,
                is_new,
                placeholder,
                t,
                combined,
                submit_from_field.clone(),
            )
        })
    } else {
        draw_composer_field(
            s,
            is_new,
            placeholder,
            t,
            permits.clone(),
            submit.clone(),
        )
    };

    let draft_key = s.with_workspace(|ws| ws.composer_draft_key());
    let draft_attachments = draft_key
        .as_deref()
        .map(|key| s.draft_media.attachments_for(key))
        .unwrap_or(&[]);
    let input_area = if !draft_attachments.is_empty() {
        let mut chips = row()
            .key("composer-attachments")
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .gap(sp(1.5))
            .mb(sp(2.0));
        let owner_key = draft_key.clone().unwrap_or_default();
        for item in draft_attachments {
            let meta = item.image.size_label();
            let att_id = item.id.clone();
            let remove_key = owner_key.clone();
            let chip = row()
                .key(format!("composer-attachment-{}", item.id))
                .min_w(0.0)
                .center_y()
                .gap(sp(1.5))
                .py(sp(1.0))
                .pl(sp(2.0))
                .pr(sp(1.5))
                .fill(t.panel)
                .border(size::LINE, t.border)
                .radius(radius::CONTROL)
                .child(
                    text(&item.image.label)
                        .font(text_style(Type::CONTROL))
                        .color(t.text)
                        .max_w(180.0)
                        .truncate(),
                )
                .child(text(meta).font(text_style(Type::SMALL)).color(t.dim))
                .child(
                    el().key(format!("composer-attachment-remove-{}", item.id))
                        .role("button")
                        .label(format!("Remove {}", item.image.label))
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .px(sp(1.0))
                        .radius(radius::CONTROL)
                        .hover_fill(t.card)
                        .on_press(move |state: &mut RuneShellState| {
                            state.draft_media.remove(&remove_key, &att_id);
                        })
                        .child(
                            text("×")
                                .font(text_style(Type::CONTROL))
                                .color(t.muted),
                        ),
                );
            chips = chips.child(chip);
        }
        col().w_full().min_w(0.0).child(chips).child(field)
    } else if s.composer_images.is_empty() {
        field
    } else {
        let mut chips = row()
            .key("composer-attachments")
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .gap(sp(1.5))
            .mb(sp(2.0));
        for (idx, img) in s.composer_images.iter().enumerate() {
            let meta = img.size_label();
            let chip = row()
                .key(format!("composer-attachment-{idx}"))
                .min_w(0.0)
                .center_y()
                .gap(sp(1.5))
                .py(sp(1.0))
                .pl(sp(2.0))
                .pr(sp(1.5))
                .fill(t.panel)
                .border(size::LINE, t.border)
                .radius(radius::CONTROL)
                .child(
                    text(&img.label)
                        .font(text_style(Type::CONTROL))
                        .color(t.text)
                        .max_w(180.0)
                        .truncate(),
                )
                .child(text(meta).font(text_style(Type::SMALL)).color(t.dim))
                .child(
                    el().key(format!("composer-attachment-remove-{idx}"))
                        .role("button")
                        .label(format!("Remove {}", img.label))
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .px(sp(1.0))
                        .radius(radius::CONTROL)
                        .hover_fill(t.card)
                        .on_press(move |state: &mut RuneShellState| {
                            state.apply(ShellAction::RemoveComposerImage(idx));
                        })
                        .child(
                            text("×")
                                .font(text_style(Type::CONTROL))
                                .color(t.muted),
                        ),
                );
            chips = chips.child(chip);
        }
        col().w_full().min_w(0.0).child(chips).child(field)
    };

    let model_btn = pieces::word(&model, t)
        .key("composer-model-picker")
        .role("button")
        .label(model.clone())
        .focusable(true)
        .cursor(Cursor::Pointer)
        .hover_fill(t.card)
        .on_press(|state: &mut RuneShellState| {
            state.apply(ShellAction::ToggleComposerPopover(
                crate::machines::ComposerPopover::Model,
            ));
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
            state.apply(ShellAction::ToggleComposerPopover(
                crate::machines::ComposerPopover::Effort,
            ));
        });

    let issue_label = s
        .with_workspace(|ws| ws.new_run_issue().map(str::to_owned))
        .unwrap_or_else(|| "no issue".to_owned());
    let issue_btn = pieces::word(&issue_label, t)
        .key("composer-issue-picker")
        .role("button")
        .label(issue_label)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .hover_fill(t.card)
        .on_press(|state: &mut RuneShellState| {
            state.apply(ShellAction::ToggleComposerPopover(
                crate::machines::ComposerPopover::Issue,
            ));
        });

    let mut sentence = if is_new {
        vec![
            Phrase::Said("for".to_owned()),
            Phrase::Word(issue_btn),
            Phrase::Said("with".to_owned()),
            Phrase::Word(model_btn),
            Phrase::Word(effort_btn),
        ]
    } else {
        vec![
            Phrase::Said("with".to_owned()),
            Phrase::Word(model_btn),
            Phrase::Word(effort_btn),
        ]
    };
    if has_speed_picker {
        let speed_label = s.selected_speed.label();
        sentence.push(Phrase::Word(
            pieces::word(speed_label, t)
                .key("composer-speed-picker")
                .role("button")
                .label(format!("Speed: {speed_label}"))
                .focusable(true)
                .cursor(Cursor::Pointer)
                .hover_fill(t.card)
                .on_press(|state: &mut RuneShellState| {
                    state.apply(ShellAction::ToggleComposerPopover(
                        crate::machines::ComposerPopover::Speed,
                    ));
                }),
        ));
    }
    let sentence = pieces::with_sentence(sentence, t);

    let hints = vec![
        pieces::kbd("@", t)
            .key("composer-mention-btn")
            .role("button")
            .label("Mention")
            .focusable(true)
            .cursor(Cursor::Pointer)
            .on_press(|state: &mut RuneShellState| {
                state.apply(ShellAction::ToggleComposerPopover(
                    crate::machines::ComposerPopover::Mention,
                ));
            }),
        pieces::kbd("/", t)
            .key("composer-slash-btn")
            .role("button")
            .label("Slash commands")
            .focusable(true)
            .cursor(Cursor::Pointer)
            .on_press(|state: &mut RuneShellState| {
                state.apply(ShellAction::ToggleComposerPopover(
                    crate::machines::ComposerPopover::Slash,
                ));
            }),
    ];

    let btn_sz = if layout.is_phone() {
        BtnSize::Touch
    } else {
        BtnSize::Base
    };
    let may_submit = permits.clone();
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
    .on_press(move |state: &mut RuneShellState| {
        if !state.composer_override_unavailable()
            && may_submit.as_ref().is_none_or(|allows| allows(state))
        {
            state.apply(ShellAction::SubmitPrompt);
        }
    });

    let mut actions = Vec::new();
    if is_new && !layout.is_phone() {
        let save = s.composer_save();
        let pending = save.is_some_and(crate::state::ComposerSave::pending);
        let label = if pending {
            "Saving…"
        } else if save.is_some_and(|save| save.error.is_some()) {
            "Retry save"
        } else {
            "Save for later"
        };
        let save_button = if pending {
            pieces::btn_disabled(label, BtnKind::Secondary, BtnSize::Base, t)
        } else {
            pieces::btn(label, BtnKind::Secondary, BtnSize::Base, t)
                .focusable(true)
                .on_press(move |state: &mut RuneShellState| {
                    if !state.composer_override_unavailable()
                        && permits.as_ref().is_none_or(|allows| allows(state))
                    {
                        state.apply(ShellAction::SaveForLater)
                    }
                })
        };
        actions.push(save_button.key("composer-save-later"));
    }
    if submit.is_none() && !s.composer_override_unavailable() {
        actions.push(submit_btn);
    }

    let shell =
        pieces::composer_shell(input_area, sentence, hints, actions, look, t)
            .mt(0.0)
            .mb(0.0);

    if is_new
        && let Some(save) = s.composer_save()
        && let Some(error) = &save.error
    {
        let mut recovery = row()
            .center_y()
            .flex_wrap()
            .gap(sp(1.0))
            .child(text(error).color(t.red).wrap());
        if s.composer_text() != save.submitted_text() {
            recovery = recovery.child(
                pieces::btn(
                    "Restore submitted draft",
                    BtnKind::Ghost,
                    BtnSize::Small,
                    t,
                )
                .key("composer-save-restore")
                .on_press(|state: &mut RuneShellState| {
                    state.dismiss_composer_save(true)
                }),
            );
        }
        container = container.child(
            recovery.child(
                pieces::btn("Dismiss", BtnKind::Ghost, BtnSize::Small, t)
                    .key("composer-save-dismiss")
                    .on_press(|state: &mut RuneShellState| {
                        state.dismiss_composer_save(false)
                    }),
            ),
        );
    }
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
    include_header: bool,
) -> El {
    let run_opt = s.with_workspace(|ws| {
        ws.synced.runs.iter().find(|r| &r.id == run_id).cloned()
    });
    let Some(run) = run_opt else {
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
    let thread_w = size::THREAD.min(content_width(s, layout));
    let run_head = if include_header {
        let branch = s
            .runs
            .iter()
            .find(|r| r.id == run.id.0.as_ref())
            .map(|r| r.branch.clone())
            .unwrap_or_else(|| "main".to_owned());

        let mut run_head = col()
            .w_full()
            .min_w(0.0)
            .items_start()
            .gap(sp(2.5))
            .pb(sp(3.5))
            .child(pieces::name_tag(&branch, t))
            .child(pieces::page_title(&run.title, is_phone, t));
        if let heiko_ui_state::view::Origin::Fork { turn, .. } = &run.origin {
            run_head = run_head.child(
                text(format!("Forked from turn {turn}"))
                    .key("run-fork-origin")
                    .font(text_style(Type::CAPTION))
                    .color(t.dim),
            );
        }
        let review = s.with_workspace(|ws| {
            let pr = ws.synced.pull_requests.get(&run.id);
            heiko_ui_state::ship::offers_review(&run, pr)
                .then(|| ws.review_ship(&run.id))
        });
        if let Some(review) = review {
            run_head = run_head.child(review_ship_link(&run.id, &review, t));
        }
        Some(run_head)
    } else {
        None
    };

    let mut feed_items: Vec<El> = Vec::new();
    for (idx, item) in run.items.iter().enumerate() {
        match item {
            Item::User(body) if !body.trim().is_empty() => {
                let at_msg = AtMessage {
                    run: run.info(),
                    index: idx,
                    text: body.clone(),
                };
                let custom =
                    drawn_point(s, points::USER_MESSAGE, &at_msg, thread_w);
                let row = transcript_user_row();
                feed_items.push(if custom.is_empty() {
                    row.child(pieces::you_message("C", body, t))
                } else {
                    row.children(custom)
                });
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
                            heiko_ui_tree_rune::prose::draw_markdown_prose_with_links(
                                body,
                                &heiko_ui_data::theme::Palette::HEIKO,
                                |state: &mut RuneShellState, url| {
                                    state.push_desktop_action(
                                        crate::DesktopAction::OpenUrl(
                                            url.to_owned(),
                                        ),
                                    );
                                },
                            ),
                            is_phone,
                            t,
                        )),
                );
            }
            Item::Pictures(pictures) => {
                let mut images = col().w_full().min_w(0.0).gap(sp(2.0));
                for (n, picture) in pictures.iter().enumerate() {
                    use crate::state::PicturePreview;
                    let key = format!("transcript-picture-{idx}-{n}");
                    let attachment =
                        match s.transcript_pictures.get(&picture.key) {
                            Some(PicturePreview::Ready(pixels)) => el()
                                .key(key)
                                .role("img")
                                .label("Image attachment")
                                .w_full()
                                .max_w(440.0)
                                .h(192.0)
                                .radius(radius::CONTROL)
                                .pixels_fit(pixels, rune::SurfaceFit::Fit),
                            status => text(
                                if matches!(
                                    status,
                                    Some(PicturePreview::Unavailable)
                                ) {
                                    "Image attachment unavailable"
                                } else {
                                    "Loading image attachment…"
                                },
                            )
                            .key(key)
                            .font(text_style(Type::CAPTION))
                            .color(t.dim),
                        };
                    images = images.child(attachment);
                }
                feed_items.push(
                    transcript_user_row()
                        .pl(size::FEED_ICON + sp(3.0))
                        .child(images),
                );
            }
            Item::Tool(card) => {
                feed_items.push(render_live_tool_card(
                    s, &run, card, thread_w, is_phone, t,
                ));
            }
            Item::Anchor { key, by, .. } => {
                let at_anchor = AtAnchor {
                    run: run.info(),
                    key: key.clone(),
                    index: idx,
                };
                feed_items.extend(render_transcript_anchor(
                    s,
                    &at_anchor,
                    by.as_deref(),
                    thread_w,
                    is_phone,
                    t,
                ));
            }
            Item::Retry {
                attempt,
                delay,
                error,
            } => {
                let label = format_retry_label(*attempt, *delay);
                feed_items.push(render_transcript_notice(
                    &format!("transcript-retry-{idx}"),
                    &label,
                    (!error.trim().is_empty()).then_some(error.as_str()),
                    false,
                    true,
                    is_phone,
                    t,
                ));
            }
            Item::Stop { stop, .. } => {
                if let Some((label, detail, is_error)) =
                    format_stop_notice(stop)
                {
                    // An ended run takes no more messages: keep the
                    // reason, drop the hint to send one.
                    let detail =
                        detail.filter(|_| is_error || run.ending.is_none());
                    feed_items.push(render_transcript_notice(
                        &format!("transcript-stop-{idx}"),
                        &label,
                        detail.as_deref(),
                        is_error,
                        false,
                        is_phone,
                        t,
                    ));
                }
            }
            Item::TurnEnd { turn } => {
                let turn_num = *turn;
                feed_items.push(render_turn_checkpoint(
                    turn_num,
                    s.fork_action_status(run.id.0.as_ref()),
                    t,
                ));
            }
            _ => {}
        }
    }

    if matches!(run.status, ViewRunStatus::Interrupted)
        && !matches!(run.items.last(), Some(Item::Stop { .. }))
    {
        feed_items.push(render_transcript_notice(
            "transcript-interrupted",
            "Run interrupted",
            Some("Send a message to continue."),
            false,
            false,
            is_phone,
            t,
        ));
    }

    for steer in s.pending_steers_for(run.id.0.as_ref()) {
        feed_items.push(render_pending_steer(run.id.0.as_ref(), steer, t));
    }

    if include_header {
        if let Some(intent) = s.forks.get(run.id.0.as_ref())
            && let Some(error) = intent.error.as_deref()
        {
            feed_items.push(render_fork_failure(
                run.id.0.as_ref(),
                intent,
                error,
                is_phone,
                t,
            ));
        }

        if let Some(alert) =
            s.run_alert.as_ref().filter(|alert| *run.id.0 == *alert.run)
        {
            feed_items.push(render_run_alert_banner(
                &alert.title,
                &alert.message,
                is_phone,
                t,
            ));
        }
    }

    let at_run = AtRun { run: run.info() };
    for extra in drawn_point(s, points::RUN_BANNER, &at_run, thread_w) {
        feed_items.push(extra);
    }

    for (plugin, pane) in contributions_by(s, points::PANE, &at_run) {
        let origin = Origin {
            run: Some(run.id.clone()),
            params: Default::default(),
        };
        feed_items.push(
            col()
                .key(format!("run-pane-{plugin}"))
                .w_full()
                .min_w(0.0)
                .mt(sp(2.0))
                .padding(sp(3.0))
                .gap(sp(2.0))
                .radius(radius::CARD)
                .fill(t.card)
                .border(size::LINE, t.border)
                .child(
                    text(&pane.title)
                        .font(text_style_weighted(
                            Type::CONTROL,
                            Weight::SEMIBOLD,
                        ))
                        .color(t.bright)
                        .truncate(),
                )
                .child(plugin_tree(
                    s,
                    plugin,
                    &format!("{plugin}-pane"),
                    &pane.body,
                    origin,
                    (thread_w - sp(6.0)).max(200.0),
                )),
        );
    }

    let mut thread = col().w_full().max_w(size::THREAD).min_w(0.0);
    if let Some(run_head) = run_head {
        thread = thread.child(run_head);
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
        .child(thread.children(feed_items));

    let composer_wrap =
        workspace_run_footer_for(s, &run, layout, pad_x, thread_w, t);

    col()
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .child(feed)
        .child(composer_wrap)
}

pub(crate) fn workspace_run_footer(
    s: &RuneShellState,
    run_id: &heiko_agent::tool::RunId,
    layout: ShellLayout,
    t: &Theme,
) -> Option<El> {
    let run = s.with_workspace(|ws| {
        ws.synced.runs.iter().find(|r| &r.id == run_id).cloned()
    })?;
    let pad_x = if layout.is_phone() { sp(3.5) } else { sp(6.0) };
    let thread_w = size::THREAD.min(content_width(s, layout));
    Some(workspace_run_footer_for(
        s, &run, layout, pad_x, thread_w, t,
    ))
}

fn workspace_run_footer_for(
    s: &RuneShellState,
    run: &heiko_ui_state::view::RunView,
    layout: ShellLayout,
    pad_x: f32,
    thread_w: f32,
    t: &Theme,
) -> El {
    let is_phone = layout.is_phone();
    let at_run = AtRun { run: run.info() };
    let composer_bands =
        drawn_point(s, points::COMPOSER_BAND, &at_run, thread_w);
    let answer_placeholder =
        contributions_by(s, points::COMPOSER_ANSWER, &at_run)
            .into_iter()
            .next()
            .map(|(_, ans)| ans.placeholder);
    let replaced = drawn_point(s, points::COMPOSER, &at_run, thread_w);
    let composer_inner = if let Some(ending) = &run.ending {
        render_ended_run_bar(ending, run.origin.parent(), is_phone, t)
    } else if !replaced.is_empty() {
        col().w_full().min_w(0.0).gap(sp(2.0)).children(replaced)
    } else {
        let placeholder =
            answer_placeholder.as_deref().unwrap_or("Steer the run");
        composer_bar(
            s,
            layout,
            "Send",
            placeholder,
            if is_phone {
                ComposerLook::Phone
            } else {
                ComposerLook::Run
            },
            t,
        )
    };

    let mut composer_stack =
        col().w_full().max_w(size::THREAD).min_w(0.0).gap(sp(2.0));
    if !composer_bands.is_empty() {
        composer_stack = composer_stack.children(composer_bands);
    }
    composer_stack = composer_stack.child(composer_inner);

    col()
        .w_full()
        .min_w(0.0)
        .items_center()
        .px(pad_x)
        .pb(sp(4.0))
        .child(composer_stack)
}

/// A finished turn as one spine row (ADR 0074: every row the same): the
/// checkpoint it left, and the action that forks the run there.
fn render_turn_checkpoint(
    turn: u32,
    fork_status: Option<&str>,
    t: &Theme,
) -> El {
    let available = fork_status.is_none();
    let mut fork = row()
        .key(format!("fork-turn-{turn}"))
        .role("button")
        .label(format!("Fork from turn {turn}"))
        .focusable(available)
        .disabled(!available)
        .center_y()
        .gap(sp(1.0))
        .px(sp(2.0))
        .py(sp(0.75))
        .radius(radius::CONTROL)
        .child(
            text(fork_status.unwrap_or("Fork here"))
                .font(text_style(Type::CAPTION))
                .color(if available { t.text_soft } else { t.dim }),
        );
    if available {
        fork = fork.cursor(Cursor::Pointer).hover_fill(t.card).on_press(
            move |state: &mut RuneShellState| {
                state.apply(ShellAction::ForkActiveRunAt(turn));
            },
        );
    }
    let says = text(format!("Turn {turn} ended"))
        .font(text_style(Type::CAPTION))
        .color(t.dim)
        .truncate()
        .shrink();
    col()
        .key(format!("turn-checkpoint-{turn}"))
        .w_full()
        .min_w(0.0)
        .child(pieces::feed_line(true, t))
        .child(pieces::feed_row_of(
            pieces::feed_icon(Icon::Fork, t),
            says,
            Some(fork),
            t,
        ))
}

fn render_pending_steer(run_id: &str, steer: &PendingSteer, t: &Theme) -> El {
    let (status_text, status_color, recoverable) = match steer.delivery {
        SteeringDelivery::Sending => ("Sending…", t.dim, false),
        SteeringDelivery::Queued => {
            ("Queued · waiting for agent", t.blue, false)
        }
        SteeringDelivery::Cancelled => {
            ("Not read · the run was cancelled", t.red, true)
        }
        SteeringDelivery::Failed => (
            steer.error.as_deref().unwrap_or("Could not send"),
            t.red,
            true,
        ),
    };

    let mut meta = row()
        .w_full()
        .min_w(0.0)
        .center_y()
        .flex_wrap()
        .gap(sp(2.0))
        .child(
            text(status_text)
                .font(text_style(Type::CAPTION))
                .color(status_color)
                .wrap_anywhere(),
        );

    if recoverable {
        let run_for_recover = run_id.to_owned();
        let steer_id = steer.id;
        meta = meta.child(
            pieces::btn(
                "Restore to composer",
                BtnKind::Secondary,
                BtnSize::Small,
                t,
            )
            .key(format!("steer-recover-{steer_id}"))
            .on_press(move |state: &mut RuneShellState| {
                state.recover_pending_steer(&run_for_recover, steer_id);
            }),
        );
        let run_for_dismiss = run_id.to_owned();
        meta = meta.child(
            pieces::btn("Dismiss", BtnKind::Secondary, BtnSize::Small, t)
                .key(format!("steer-dismiss-{steer_id}"))
                .on_press(move |state: &mut RuneShellState| {
                    state.dismiss_pending_steer(&run_for_dismiss, steer_id);
                }),
        );
    }

    transcript_user_row()
        .key(format!("pending-steer-{}", steer.id))
        .child(
            col()
                .w_full()
                .min_w(0.0)
                .gap(sp(1.0))
                .child(pieces::you_message("C", &steer.text, t))
                .children(steer.images.iter().map(|image| {
                    text(&image.label)
                        .font(text_style(Type::CAPTION))
                        .color(t.dim)
                        .wrap()
                }))
                .child(
                    col()
                        .w_full()
                        .min_w(0.0)
                        .pl(size::FEED_ICON + sp(3.0))
                        .child(meta),
                ),
        )
}

fn render_fork_failure(
    source: &str,
    intent: &crate::state::ForkIntent,
    error: &str,
    is_phone: bool,
    t: &Theme,
) -> El {
    let retry = source.to_owned();
    let edit = source.to_owned();
    let dismiss = source.to_owned();
    let controls = row()
        .gap(sp(1.0))
        .child(
            pieces::btn("Retry", BtnKind::Secondary, BtnSize::Small, t)
                .key("fork-retry-btn")
                .on_press(move |state: &mut RuneShellState| {
                    state.retry_fork(&retry)
                }),
        )
        .child(
            pieces::btn("Edit draft", BtnKind::Secondary, BtnSize::Small, t)
                .key("fork-edit-btn")
                .disabled(intent.prompt.is_empty() && intent.images.is_empty())
                .on_press(move |state: &mut RuneShellState| {
                    state.edit_fork(&edit)
                }),
        )
        .child(
            pieces::btn("Dismiss", BtnKind::Secondary, BtnSize::Small, t)
                .key("fork-dismiss-btn")
                .on_press(move |state: &mut RuneShellState| {
                    state.dismiss_fork(&dismiss)
                }),
        );
    let mut detail = col().min_w(0.0).gap(sp(1.0)).child(
        text(error)
            .font(text_style(Type::CAPTION))
            .color(t.text_soft)
            .wrap_anywhere(),
    );
    if !intent.prompt.is_empty() {
        detail = detail.child(
            text(&intent.prompt)
                .font(text_style(Type::CAPTION))
                .color(t.text_soft)
                .wrap_anywhere()
                .selectable(true),
        );
    }
    detail = detail.child(controls);
    col()
        .key("fork-failed-banner")
        .w_full()
        .min_w(0.0)
        .child(pieces::feed_line(true, t))
        .child(pieces::feed_row_of(
            pieces::feed_icon(Icon::Warning, t),
            text("Could not fork the run")
                .font(text_style_weighted(Type::CONTROL, Weight::SEMIBOLD))
                .color(t.red),
            None,
            t,
        ))
        .child(pieces::feed_said(detail, is_phone, t))
}

/// A host alert about this run (a refused fork checkpoint, a message that
/// could not be sent) as a spine row the person can dismiss.
fn render_run_alert_banner(
    title: &str,
    message: &str,
    is_phone: bool,
    t: &Theme,
) -> El {
    let says = text(title)
        .font(text_style_weighted(Type::CONTROL, Weight::SEMIBOLD))
        .color(t.red)
        .wrap_anywhere()
        .shrink();
    let dismiss = pieces::btn("Dismiss", BtnKind::Secondary, BtnSize::Small, t)
        .key("run-alert-dismiss-btn")
        .on_press(|state: &mut RuneShellState| {
            state.dismiss_run_alert();
        });
    col()
        .key("run-alert-banner")
        .w_full()
        .min_w(0.0)
        .child(pieces::feed_line(true, t))
        .child(pieces::feed_row_of(
            pieces::feed_icon(Icon::Warning, t),
            says,
            Some(dismiss),
            t,
        ))
        .child(pieces::feed_said(
            text(message)
                .font(text_style(Type::CAPTION))
                .color(t.text_soft)
                .wrap_anywhere()
                .selectable(true)
                .shrink(),
            is_phone,
            t,
        ))
}

struct FallbackToolBody {
    args: Option<String>,
    output: Option<(String, bool)>,
    error: Option<String>,
}

fn fallback_tool_body(card: &ToolCard) -> Option<FallbackToolBody> {
    let args = match &card.data.args {
        serde_json::Value::Null => None,
        serde_json::Value::Object(map) if map.is_empty() => None,
        other => serde_json::to_string_pretty(other).ok(),
    };
    let output = if let Some(res) = card.data.result.as_ref() {
        (!res.text.is_empty()).then(|| (res.text.clone(), res.error))
    } else {
        card.data
            .partial
            .as_ref()
            .filter(|p| !p.is_empty())
            .map(|p| (p.clone(), false))
    };
    let error = match &card.state {
        ToolState::Failed(err) if !err.trim().is_empty() => {
            let already_shown = output
                .as_ref()
                .is_some_and(|(text, _)| text.contains(err.as_str()));
            (!already_shown).then(|| err.clone())
        }
        ToolState::Blocked { plugin, reason } if !reason.trim().is_empty() => {
            // Plugins usually say who blocked the call; say it once.
            if reason.starts_with("Blocked by") {
                Some(reason.clone())
            } else {
                Some(format!("Blocked by {plugin}: {reason}"))
            }
        }
        _ => None,
    };
    (args.is_some() || output.is_some() || error.is_some()).then_some(
        FallbackToolBody {
            args,
            output,
            error,
        },
    )
}

fn render_step_body(
    s: &RuneShellState,
    run: &RunView,
    card: &ToolCard,
    drew: Option<&'static str>,
    body: &Body,
    body_w: f32,
    t: &Theme,
) -> El {
    let palette = &heiko_ui_data::theme::Palette::HEIKO;
    match body {
        Body::Code {
            lang,
            text: code,
            first_line,
        } => heiko_ui_tree_rune::prose::draw_code_block(
            lang.as_deref(),
            code,
            *first_line,
            palette,
        ),
        Body::Diff { text: diff, path } => {
            heiko_ui_tree_rune::prose::draw_diff(diff, path.as_deref(), palette)
        }
        Body::Output {
            lines,
            bad,
            quiet,
            foot,
            ..
        } => {
            let mut list = col().w_full().min_w(0.0).gap(sp(0.5));
            for (idx, line) in lines.iter().enumerate() {
                let is_bad = bad
                    .as_ref()
                    .map_or(matches!(card.state, ToolState::Failed(_)), |b| {
                        b.contains(&idx)
                    });
                let is_quiet = quiet.contains(&idx);
                let color = if is_bad {
                    t.red
                } else if is_quiet {
                    t.dim
                } else {
                    t.text_soft
                };
                list = list.child(
                    text(line)
                        .font(text_style(Type::CODE))
                        .color(color)
                        .wrap_anywhere()
                        .selectable(true)
                        .shrink(),
                );
            }
            if !foot.is_empty() {
                list = list.child(
                    text(foot.join(" · "))
                        .font(text_style(Type::CAPTION))
                        .color(t.dim),
                );
            }
            col()
                .w_full()
                .min_w(0.0)
                .px(sp(3.0))
                .py(sp(2.0))
                .fill(t.well)
                .border(size::LINE, t.border)
                .radius(radius::CONTROL)
                .child(list)
        }
        Body::Record { pairs } => {
            let mut list = col().w_full().min_w(0.0).gap(sp(1.0));
            for kv in pairs {
                list = list.child(
                    row()
                        .w_full()
                        .min_w(0.0)
                        .items_start()
                        .gap(sp(2.0))
                        .child(
                            text(&kv.key)
                                .font(text_style_weighted(
                                    Type::CAPTION,
                                    Weight::SEMIBOLD,
                                ))
                                .color(t.dim)
                                .shrink_by(0.0),
                        )
                        .child(
                            text(&kv.value)
                                .font(text_style(Type::CODE))
                                .color(t.text_soft)
                                .wrap_anywhere()
                                .selectable(true)
                                .shrink(),
                        ),
                );
            }
            col()
                .w_full()
                .min_w(0.0)
                .px(sp(3.0))
                .py(sp(2.0))
                .fill(t.well)
                .border(size::LINE, t.border)
                .radius(radius::CONTROL)
                .child(list)
        }
        Body::Matches { lines } => {
            let mut list = col().w_full().min_w(0.0).gap(sp(0.75));
            for m in lines {
                list = list.child(
                    row()
                        .w_full()
                        .min_w(0.0)
                        .items_start()
                        .gap(sp(2.0))
                        .child(
                            text(format!("{}:{}", m.path, m.number))
                                .font(text_style(Type::CAPTION))
                                .color(t.dim)
                                .shrink_by(0.0),
                        )
                        .child(heiko_ui_tree_rune::prose::draw_marked(
                            &m.text, &m.spans, palette,
                        )),
                );
            }
            col()
                .w_full()
                .min_w(0.0)
                .px(sp(3.0))
                .py(sp(2.0))
                .fill(t.well)
                .border(size::LINE, t.border)
                .radius(radius::CONTROL)
                .child(list)
        }
        Body::Names { names, .. } => {
            row().w_full().min_w(0.0).flex_wrap().gap(sp(2.0)).children(
                names.iter().map(|n| {
                    text(&n.text)
                        .font(text_style(Type::CODE))
                        .color(note_subject_color(n.tone, t))
                        .selectable(true)
                }),
            )
        }
        Body::Calls {
            calls, after, foot, ..
        } => {
            let mut stack = col().w_full().min_w(0.0).gap(sp(1.5));
            for inner in calls {
                let inner_card = ToolCard::inner(inner);
                stack = stack.child(render_live_tool_card(
                    s,
                    run,
                    &inner_card,
                    body_w,
                    false,
                    t,
                ));
            }
            for extra in after {
                stack = stack.child(render_step_body(
                    s, run, card, drew, extra, body_w, t,
                ));
            }
            if !foot.is_empty() {
                stack = stack.child(
                    text(foot.join(" · "))
                        .font(text_style(Type::CAPTION))
                        .color(t.dim),
                );
            }
            stack
        }
        Body::Tree { node, .. } => {
            let plugin = drew.unwrap_or("heiko");
            let origin = Origin {
                run: Some(run.id.clone()),
                params: Default::default(),
            };
            plugin_tree(
                s,
                plugin,
                &format!("{plugin}-card-{}-body", card.call_id),
                node,
                origin,
                body_w,
            )
        }
    }
}

fn render_fallback_tool_body(fb: &FallbackToolBody, t: &Theme) -> El {
    let palette = &heiko_ui_data::theme::Palette::HEIKO;
    let mut sections = col().w_full().min_w(0.0).gap(sp(2.0));
    if let Some(args) = &fb.args {
        sections = sections.child(
            col()
                .w_full()
                .min_w(0.0)
                .gap(sp(1.0))
                .child(
                    text("Arguments")
                        .font(text_style_weighted(
                            Type::CAPTION,
                            Weight::SEMIBOLD,
                        ))
                        .color(t.dim),
                )
                .child(heiko_ui_tree_rune::prose::draw_code_block(
                    Some("json"),
                    args,
                    None,
                    palette,
                )),
        );
    }
    if let Some((out, is_err)) = &fb.output {
        let heading = if *is_err { "Error" } else { "Output" };
        let mut box_el = col()
            .w_full()
            .min_w(0.0)
            .px(sp(3.0))
            .py(sp(2.0))
            .fill(t.well)
            .border(size::LINE, if *is_err { t.red } else { t.border })
            .radius(radius::CONTROL)
            .child(
                text(out)
                    .font(text_style(Type::CODE))
                    .color(if *is_err { t.red } else { t.text_soft })
                    .wrap_anywhere()
                    .selectable(true)
                    .shrink(),
            );
        if *is_err {
            box_el = box_el.border_sides([0.0, 0.0, 0.0, 2.0], t.red);
        }
        sections = sections.child(
            col()
                .w_full()
                .min_w(0.0)
                .gap(sp(1.0))
                .child(
                    text(heading)
                        .font(text_style_weighted(
                            Type::CAPTION,
                            Weight::SEMIBOLD,
                        ))
                        .color(if *is_err { t.red } else { t.dim }),
                )
                .child(box_el),
        );
    }
    if let Some(err) = &fb.error {
        sections = sections.child(
            col()
                .w_full()
                .min_w(0.0)
                .pl(sp(2.5))
                .py(sp(1.0))
                .gap(sp(0.5))
                .border_sides([0.0, 0.0, 0.0, 2.0], t.red)
                .child(
                    text("Error")
                        .font(text_style_weighted(
                            Type::CAPTION,
                            Weight::SEMIBOLD,
                        ))
                        .color(t.red),
                )
                .child(
                    text(err)
                        .font(text_style(Type::CODE))
                        .color(t.red)
                        .wrap_anywhere()
                        .selectable(true)
                        .shrink(),
                ),
        );
    }
    sections
}

/// The run's way to its Review & ship screen (ADR 0082), with where its
/// work stands.
fn review_ship_link(
    run: &heiko_agent::tool::RunId,
    review: &heiko_ui_state::ship::ReviewShip,
    t: &Theme,
) -> El {
    let to = run.clone();
    row()
        .w_full()
        .min_w(0.0)
        .center_y()
        .gap(sp(3.0))
        .child(
            pieces::rule_link("Review & ship", t)
                .key("run-review-ship")
                .role("link")
                .label("Review & ship")
                .focusable(true)
                .on_press(move |state: &mut RuneShellState| {
                    state.navigate_workspace(
                        heiko_ui_state::route::Route::PullRequest(to.clone()),
                    );
                }),
        )
        .child(
            text(review.stage.label())
                .key("run-review-stage")
                .font(text_style(Type::LABEL))
                .color(t.dim),
        )
}

fn render_live_tool_card(
    s: &RuneShellState,
    run: &RunView,
    card: &ToolCard,
    thread_w: f32,
    is_phone: bool,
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
            ToolState::Failed(err) => {
                err.lines().next().unwrap_or(err.as_str()).to_owned()
            }
            ToolState::Blocked { reason, .. } => {
                reason.lines().next().unwrap_or(reason.as_str()).to_owned()
            }
            ToolState::Running | ToolState::Flagged { .. } => String::new(),
        }
    };

    let fallback = step
        .body
        .is_none()
        .then(|| fallback_tool_body(card))
        .flatten();
    let always_open =
        matches!(step.body, Some(Body::Tree { folds: false, .. }));
    let has_body = step.body.is_some() || fallback.is_some();
    let is_expanded = always_open
        || s.expanded_cards
            .contains(&(run.id.0.to_string(), card.call_id.clone()));

    let receipt_el = (!receipt_text.is_empty() || (has_body && !always_open))
        .then(|| {
            let mut r = row()
                .key(format!("receipt-{}", card.call_id))
                .role("receipt")
                .label(receipt_text.clone())
                .center_y()
                .gap(sp(1.5))
                .shrink()
                .min_w(0.0);
            if !receipt_text.is_empty() {
                r = r.child(
                    text(&receipt_text)
                        .font(text_style(Type::CAPTION))
                        .color(t.dim)
                        .shrink()
                        .min_w(0.0)
                        .truncate(),
                );
            }
            if has_body && !always_open {
                r = r.child(icon(
                    if is_expanded {
                        Icon::Down
                    } else {
                        Icon::Chevron
                    },
                    IconSize::SMALL,
                    t.dim,
                ));
            }
            r
        });

    let is_path = !matches!(
        step.kind,
        None | Some(heiko_ui_data::theme::ToolKind::People)
    );
    let mut row_el =
        pieces::feed_row(lead, &card.tool, &subject, is_path, receipt_el, t);
    if has_body && !always_open {
        let run_id_str = run.id.0.to_string();
        let call_id_str = card.call_id.clone();
        row_el = row_el
            .key(format!("tool-toggle-{}", card.call_id))
            .role("button")
            .label(format!("{} {}", card.tool, subject))
            .focusable(true)
            .radius(radius::CONTROL)
            .cursor(Cursor::Pointer)
            .hover_fill(t.card)
            .on_press(move |state: &mut RuneShellState| {
                state.toggle_card(&run_id_str, &call_id_str);
            });
    }

    let mut out = col()
        .key(format!("tool-{}", card.call_id))
        .w_full()
        .min_w(0.0)
        .child(pieces::feed_line(true, t))
        .child(row_el);

    if is_expanded {
        let hang = if is_phone { Hang::Phone } else { Hang::Feed };
        let body_w = (thread_w - hang.left()).max(160.0);
        let body_el = if let Some(body) = step.body.as_ref() {
            Some(render_step_body(s, run, card, drew, body, body_w, t))
        } else {
            fallback.as_ref().map(|fb| render_fallback_tool_body(fb, t))
        };
        if let Some(body_el) = body_el {
            out = out.child(
                col()
                    .key(format!("tool-body-{}", card.call_id))
                    .w_full()
                    .min_w(0.0)
                    .pl(hang.left())
                    .pt(sp(1.5))
                    .pb(sp(1.5))
                    .child(body_el),
            );
        }
    }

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

    for badge in drawn_point(s, points::CARD_BADGE, &at, thread_w) {
        out = out.child(badge);
    }
    for body in drawn_point(s, points::CARD_BODY, &at, thread_w) {
        out = out.child(body);
    }

    out
}

fn anchor_source_label(source: &str) -> &str {
    source.strip_prefix("heiko-").unwrap_or(source)
}

fn anchor_icon(source: &str) -> Icon {
    if source.contains("memory") {
        Icon::Note
    } else if source.contains("goal") {
        Icon::Goal
    } else if source.contains("constitution") {
        Icon::Shield
    } else if source.contains("reasoning") {
        Icon::Spark
    } else {
        pieces::tool_icon(source, None)
    }
}

fn extract_note_lead(node: &Node) -> Option<(&str, Option<TreeTone>)> {
    match node {
        Node::Rich { text } | Node::Text { text } => {
            Some((text.as_str(), None))
        }
        Node::Toned { text, tone, .. } => Some((text.as_str(), Some(*tone))),
        _ => None,
    }
}

fn note_subject_color(tone: Option<TreeTone>, t: &Theme) -> rune::Color {
    match tone {
        Some(TreeTone::Bad) => t.red,
        Some(TreeTone::Warn) => t.change,
        Some(TreeTone::Good) => t.green,
        Some(TreeTone::Info) => t.blue,
        Some(TreeTone::Neutral) | None => t.text_soft,
    }
}

fn render_transcript_anchor(
    s: &RuneShellState,
    at_anchor: &AtAnchor,
    by: Option<&str>,
    thread_w: f32,
    is_phone: bool,
    t: &Theme,
) -> Vec<El> {
    let origin = Origin::at(at_anchor);
    let hang = if is_phone { Hang::Phone } else { Hang::Feed };
    let body_w = (thread_w - hang.left()).max(160.0);

    contributions_by(s, points::TRANSCRIPT, at_anchor)
        .into_iter()
        .enumerate()
        .map(|(n, (plugin, node))| {
            let source = by.unwrap_or(plugin);
            let tree_id = format!(
                "{plugin}-{}-{}-{}-{n}",
                points::TRANSCRIPT.name,
                at_anchor.index,
                at_anchor.key
            );
            let row_key =
                format!("anchor-{}-{}-{n}", at_anchor.index, at_anchor.key);

            match &node {
                Node::Step {
                    tool,
                    kind,
                    subject,
                    receipt,
                    state,
                    icon: icon_name,
                } => {
                    let glyph = match state {
                        StepState::Running => {
                            pieces::status_icon(State::Working, t)
                        }
                        StepState::Failed => {
                            pieces::status_icon(State::Failing, t)
                        }
                        StepState::Waits => pieces::status_icon(State::Asks, t),
                        StepState::Stopped => pieces::feed_icon(Icon::Stop, t),
                        StepState::Done => {
                            let ic = icon_name
                                .as_deref()
                                .and_then(Icon::named)
                                .unwrap_or_else(|| {
                                    kind.map_or_else(
                                        || anchor_icon(tool),
                                        |k| pieces::tool_icon(tool, Some(k)),
                                    )
                                });
                            pieces::feed_icon(ic, t)
                        }
                    };
                    let receipt_el = (!receipt.is_empty()).then(|| {
                        text(receipt)
                            .font(text_style(Type::CAPTION))
                            .color(t.dim)
                            .truncate()
                    });
                    let row_el = pieces::feed_row(
                        glyph,
                        anchor_source_label(tool),
                        subject,
                        false,
                        receipt_el,
                        t,
                    );
                    col()
                        .key(row_key)
                        .w_full()
                        .min_w(0.0)
                        .child(pieces::feed_line(true, t))
                        .child(row_el)
                }
                Node::Section {
                    id,
                    title,
                    open,
                    small: true,
                    lead,
                    children,
                } if title.is_empty()
                    && lead.len() == 1
                    && extract_note_lead(&lead[0]).is_some() =>
                {
                    let (subject, tone) =
                        extract_note_lead(&lead[0]).unwrap_or(("", None));
                    let state_key = open_key(id);
                    let is_open = s
                        .with_workspace(|ws| {
                            ws.synced
                                .ui_state
                                .of(plugin)
                                .get(&state_key)
                                .and_then(serde_json::Value::as_bool)
                        })
                        .unwrap_or(*open);
                    let glyph = if matches!(tone, Some(TreeTone::Bad)) {
                        pieces::status_icon(State::Failing, t)
                    } else {
                        pieces::feed_icon(anchor_icon(source), t)
                    };
                    let subject_el = text(subject)
                        .font(text_style(Type::BASE))
                        .color(note_subject_color(tone, t))
                        .truncate()
                        .shrink();
                    let chevron = icon(
                        if is_open { Icon::Up } else { Icon::Down },
                        IconSize::BASE,
                        t.dim,
                    );
                    let origin_click = origin.clone();
                    let key_click = state_key;
                    let head_row = pieces::feed_row_saying(
                        glyph,
                        anchor_source_label(source),
                        subject_el,
                        Some(chevron),
                        t,
                    )
                    .key(format!("{tree_id}:section"))
                    .label(subject)
                    .cursor(Cursor::Pointer)
                    .on_press(
                        move |state: &mut RuneShellState| {
                            handle_plugin_act(
                                state,
                                plugin,
                                &origin_click,
                                heiko_ui_tree_rune::Act::Ui {
                                    key: key_click.clone(),
                                    value: Some(serde_json::Value::Bool(
                                        !is_open,
                                    )),
                                },
                            );
                        },
                    );

                    let mut out = col()
                        .key(row_key)
                        .w_full()
                        .min_w(0.0)
                        .child(pieces::feed_line(true, t))
                        .child(head_row);
                    if is_open && !children.is_empty() {
                        let body_node = Node::Stack {
                            children: children.clone(),
                        };
                        out = out.child(
                            pieces::feed_under(hang)
                                .pt(sp(1.0))
                                .pb(sp(1.5))
                                .child(plugin_tree(
                                    s,
                                    plugin,
                                    &format!("{tree_id}:body"),
                                    &body_node,
                                    origin.clone(),
                                    body_w,
                                )),
                        );
                    }
                    out
                }
                Node::Row { children }
                    if children
                        .first()
                        .and_then(extract_note_lead)
                        .is_some() =>
                {
                    let (subject, tone) = children
                        .first()
                        .and_then(extract_note_lead)
                        .unwrap_or(("", None));
                    let (actions_end, receipt_text) = match children.as_slice()
                    {
                        [.., Node::Spacer, Node::Num { text }]
                            if children.len() >= 3 =>
                        {
                            (children.len() - 2, Some(text.as_str()))
                        }
                        _ => (children.len(), None),
                    };
                    let glyph = if matches!(tone, Some(TreeTone::Bad)) {
                        pieces::status_icon(State::Failing, t)
                    } else {
                        pieces::feed_icon(anchor_icon(source), t)
                    };
                    let subject_el = text(subject)
                        .font(text_style(Type::BASE))
                        .color(note_subject_color(tone, t))
                        .truncate()
                        .shrink();
                    let actions = &children[1..actions_end];
                    let right_el = match (actions.is_empty(), receipt_text) {
                        (true, None) => None,
                        (true, Some(receipt)) => Some(
                            text(receipt)
                                .font(text_style(Type::CAPTION))
                                .color(t.dim)
                                .truncate(),
                        ),
                        (false, receipt) => {
                            let actions_node = Node::Row {
                                children: actions.to_vec(),
                            };
                            let mut r = row().center_y().gap(sp(2.0)).child(
                                plugin_tree(
                                    s,
                                    plugin,
                                    &format!("{tree_id}:actions"),
                                    &actions_node,
                                    origin.clone(),
                                    (body_w * 0.5).max(120.0),
                                ),
                            );
                            if let Some(receipt) = receipt {
                                r = r.child(
                                    text(receipt)
                                        .font(text_style(Type::CAPTION))
                                        .color(t.dim)
                                        .truncate(),
                                );
                            }
                            Some(r)
                        }
                    };
                    let row_el = pieces::feed_row_saying(
                        glyph,
                        anchor_source_label(source),
                        subject_el,
                        right_el,
                        t,
                    );
                    col()
                        .key(row_key)
                        .w_full()
                        .min_w(0.0)
                        .child(pieces::feed_line(true, t))
                        .child(row_el)
                }
                _ => col()
                    .key(row_key)
                    .w_full()
                    .min_w(0.0)
                    .py(sp(1.0))
                    .child(pieces::feed_line(true, t))
                    .child(pieces::feed_under(hang).child(plugin_tree(
                        s,
                        plugin,
                        &tree_id,
                        &node,
                        origin.clone(),
                        body_w,
                    ))),
            }
        })
        .collect()
}

fn models_screen(s: &RuneShellState, layout: ShellLayout, t: &Theme) -> El {
    let mut rows = col().w_full().min_w(0.0).gap(sp(3.0));

    let width = content_width(s, layout);
    for panel in drawn_point(s, points::MODELS, &AtApp, width) {
        rows = rows.child(panel);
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

    let refresh_btn = row()
        .key("models-refresh")
        .role("button")
        .label("Refresh models")
        .focusable(true)
        .h(size::BUTTON_SMALL)
        .px(sp(3.0))
        .center_y()
        .radius(radius::CONTROL)
        .fill(t.card)
        .border(size::LINE, t.border)
        .cursor(Cursor::Pointer)
        .on_press(|state: &mut RuneShellState| {
            state
                .pending_workspace_events
                .push(heiko_ui_state::WorkspaceEvent::RefreshModels);
        })
        .child(text("Refresh").font(text_style(Type::LABEL)).color(t.text));

    page_shell_with_action(
        layout,
        "Models and accounts",
        Some(refresh_btn),
        rows,
        t,
    )
}

fn plugin_page_screen(
    s: &RuneShellState,
    plugin_name: &str,
    page: &str,
    params: &std::collections::BTreeMap<String, String>,
    layout: ShellLayout,
    t: &Theme,
    mount_modal: &dyn Fn(El),
) -> El {
    if let Some(page) = s.draw_client_page(plugin_name, page, layout.is_phone())
    {
        return page;
    }
    if s.declares_client_page(plugin_name, page) {
        return page_shell(
            layout,
            plugin_name,
            text("This project page is unavailable."),
            t,
        );
    }
    if s.remote_legacy_pages.is_some() {
        return remote_plugin_page(s, plugin_name, page, params, layout, t);
    }
    let Some((name, title, drawn)) =
        local_plugin_page(s, plugin_name, page, params)
    else {
        return page_shell(
            layout,
            plugin_name,
            text(format!("Plugin '{plugin_name}' is not installed."))
                .font(text_style(Type::BODY))
                .color(t.muted),
            t,
        );
    };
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
    let width = plugin_page_width(s, layout, framed);
    let tree_el = crate::plugins::plugin_tree_with_modals(
        s,
        name,
        &format!("{name}-page-{page}"),
        &node,
        origin,
        width,
        Some(mount_modal),
    );
    plugin_page_frame(layout, &title, tree_el, framed, t)
}

pub(crate) fn local_plugin_page(
    s: &RuneShellState,
    plugin: &str,
    page: &str,
    params: &std::collections::BTreeMap<String, String>,
) -> Option<(&'static str, String, Option<(Node, bool)>)> {
    let erased = registry().get(plugin)?;
    let (drawn, _) = with_plugin(s, erased.as_ref(), None, params, |p, env| {
        p.draw_page(page, env)
    });
    let (title, _) = with_plugin(s, erased.as_ref(), None, params, |p, env| {
        p.page_title(page, env)
    });
    Some((
        erased.name(),
        title.unwrap_or_else(|| page.to_owned()),
        drawn,
    ))
}

fn remote_plugin_page(
    s: &RuneShellState,
    plugin: &str,
    page: &str,
    params: &std::collections::BTreeMap<String, String>,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let (title, framed, body) =
        remote_plugin_page_body(s, plugin, page, params, layout, t);
    plugin_page_frame(layout, &title, body, framed, t)
}

pub(crate) fn remote_plugin_page_body(
    s: &RuneShellState,
    plugin: &str,
    page: &str,
    params: &std::collections::BTreeMap<String, String>,
    layout: ShellLayout,
    theme: &Theme,
) -> (String, bool, El) {
    use heiko_ui_plugin::wire::{Built, Layout};

    let [body, title] = crate::legacy_pages::keys(
        plugin,
        page,
        params,
        Layout::of(layout.is_phone(), s.screen_width()),
    );
    s.with_workspace(|workspace| {
        let title = match workspace.views.get(&title) {
            Some(Built::Title { title }) => title.as_str(),
            _ => page,
        }
        .to_owned();
        let (base, tree, framed) = match workspace.views.get(&body) {
            Some(base @ Built::Page { tree, framed }) => (base, tree, *framed),
            answer => {
                let message = match answer {
                    Some(_) => "This page is unavailable on the phone.",
                    None => "Waiting for the page from your computer.",
                };
                return (
                    title,
                    true,
                    text(message)
                        .font(text_style(Type::BODY))
                        .color(theme.muted),
                );
            }
        };
        use heiko_ui_plugin::{tree::Act, wire::legacy_page::HANDLE_ACTION};
        let draw = heiko_ui_tree_rune::Draw::<RuneShellState>::new(
            &heiko_ui_data::theme::Palette::HEIKO,
            format!("remote-page-{plugin}-{page}"),
        )
        .width(plugin_page_width(s, layout, framed))
        .compact(layout.is_phone());
        let rendered = if let Some((capture, private)) =
            s.legacy_bound_tree(&body, base)
        {
            let tree = private.clone().with_bound_phone_controls(
                &mut |action, args| {
                    if action == HANDLE_ACTION {
                        args.as_str().map(str::to_owned)
                    } else {
                        None
                    }
                },
            );
            draw.on_act(std::rc::Rc::new(move |state, act| {
                if let Act::Plugin { action, args } = act
                    && action == HANDLE_ACTION
                    && let Some(handle) = args.as_str()
                {
                    state.activate_legacy_page(
                        &body,
                        capture,
                        handle.to_owned(),
                    );
                }
            }))
            .draw(&tree)
        } else {
            draw.draw(&tree.clone().into_read_only())
        };
        (title, framed, rendered)
    })
}

pub(crate) fn plugin_page_width(
    s: &RuneShellState,
    layout: ShellLayout,
    framed: bool,
) -> f32 {
    if framed {
        content_width(s, layout)
    } else if layout.is_phone() {
        s.screen_width()
    } else {
        (s.screen_width() - size::SIDEBAR).max(320.0)
    }
}

fn plugin_page_frame(
    layout: ShellLayout,
    title: &str,
    body: El,
    framed: bool,
    t: &Theme,
) -> El {
    if framed {
        page_shell(layout, title, body, t)
    } else {
        col()
            .label(title)
            .w_full()
            .h_full()
            .min_w(0.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(body)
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
    let nav_items: [(&str, &str, Route); 6] = [
        ("more-active", "Active work", Route::Active),
        ("more-workspace", "Workspace", Route::Workspace),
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

/// Renders the embedded right-hand inspector panel (Desktop only, inside the rounded content panel).
pub fn inspector_panel(s: &RuneShellState) -> El {
    let t = Theme::heiko();
    let mut upper = col()
        .key("inspector-details-scroll")
        .w_full()
        .min_w(0.0)
        .grow(1.0)
        .min_h(0.0)
        .padding(sp(4.5))
        .gap(sp(1.0))
        .scroll(ScrollSpec {
            stick_bottom: false,
        });

    if let Some(run) = s.active_run() {
        let st = run_state(run);
        let turns = run
            .transcript
            .iter()
            .filter(|i| matches!(i, TranscriptItem::Assistant { .. }))
            .count();
        let live_run = s.with_workspace(|ws| {
            ws.synced
                .runs
                .iter()
                .find(|r| r.id.0.as_ref() == run.id)
                .cloned()
        });
        let agent_name = live_run
            .as_ref()
            .map(|r| r.agent.as_str())
            .filter(|a| !a.is_empty())
            .unwrap_or("coder");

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
                text(agent_name)
                    .font(text_style_weighted(Type::CONTROL, Weight::SEMIBOLD))
                    .color(t.text),
                &t,
            ));

        if let Some(live) = live_run.as_ref() {
            let terminal_error = match &live.status {
                ViewRunStatus::Finished(
                    heiko_agent::event::StopReason::Error(err),
                ) if !err.trim().is_empty() => Some(err.as_str()),
                _ => live.items.iter().rev().find_map(|item| match item {
                    Item::Stop {
                        stop: heiko_agent::event::StopReason::Error(err),
                        ..
                    } if !err.trim().is_empty() => Some(err.as_str()),
                    _ => None,
                }),
            };
            if let Some(err) = terminal_error {
                upper = upper.child(
                    col()
                        .key("inspector-error-detail")
                        .w_full()
                        .min_w(0.0)
                        .mt(sp(2.5))
                        .pl(sp(2.5))
                        .py(sp(1.0))
                        .gap(sp(1.0))
                        .border_sides([0.0, 0.0, 0.0, 2.0], t.red)
                        .child(
                            text("Error")
                                .font(text_style_weighted(
                                    Type::CAPTION,
                                    Weight::SEMIBOLD,
                                ))
                                .color(t.red),
                        )
                        .child(
                            text(err)
                                .font(text_style(Type::CAPTION))
                                .color(t.text_soft)
                                .wrap_anywhere()
                                .selectable(true)
                                .shrink(),
                        ),
                );
            }

            let at_run = AtRun { run: live.info() };
            let insp_w = (size::PROPS - sp(9.0)).max(160.0);
            for panel in drawn_point(s, points::INSPECTOR, &at_run, insp_w) {
                upper = upper
                    .child(col().w_full().min_w(0.0).mt(sp(3.0)).child(panel));
            }
        }

        // Repositories section
        let mut repos_col =
            col().w_full().min_w(0.0).mt(sp(4.5)).gap(sp(2.0)).child(
                text("Repositories")
                    .font(text_style(Type::BASE))
                    .color(t.dim),
            );
        let run_repos: Vec<String> = if let Some(live) = live_run.as_ref() {
            s.with_workspace(|ws| {
                resolve_run_repository_names(
                    &live.repos,
                    &ws.synced.catalog.repos,
                )
            })
        } else if !run.repository.is_empty() {
            vec![run.repository.clone()]
        } else {
            Vec::new()
        };
        if run_repos.is_empty() {
            repos_col = repos_col.child(
                text("None")
                    .key("inspector-repos-empty")
                    .font(text_style(Type::CAPTION))
                    .color(t.dim),
            );
        } else {
            for (idx, repo_name) in run_repos.iter().enumerate() {
                repos_col = repos_col.child(
                    row()
                        .key(format!("inspector-repo-{idx}"))
                        .center_y()
                        .gap(sp(2.0))
                        .child(icon(Icon::Branch, IconSize::BASE, t.text_soft))
                        .child(
                            text(repo_name)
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

    let mut footer = col().w_full().min_w(0.0);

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
                    TranscriptItem::Notice { label, detail, .. } => {
                        match detail.as_deref().filter(|d| !d.trim().is_empty())
                        {
                            Some(d) => format!("{label}: {d}"),
                            None => label.clone(),
                        }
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

    col()
        .key("shell-inspector")
        .w(size::PROPS)
        .h_full()
        .shrink_by(0.0)
        .min_h(0.0)
        .fill(t.bg)
        .border_sides([0.0, 0.0, 0.0, size::LINE], t.hairline)
        .child(upper)
        .child(footer)
}
