//! Native inbox plugin row and transcript preview helpers for Luau inbox slices.

use heiko_ui_data::theme::ToolKind;
use heiko_ui_kit_rune::{
    assets::{Icon, State},
    pieces::{self, BtnKind, BtnSize, Hang},
    theme::{Theme, Type, Weight, size, sp, text_style, text_style_weighted},
};
use heiko_ui_state::{
    plugins::Origin,
    route::Route,
    view::{Item, ToolCard, ToolState},
};
use rune::{El, ScrollSpec, col, el, row, text};

use crate::{
    format::{format_retry_label, format_stop_notice},
    state::{ResolvedInboxItem, RuneShellState, ShellAction, ShellLayout},
};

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
        &state.window_root,
        crate::shell::root::ActiveRoot::Installed { installation, .. } if *installation == expected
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
    state.record_resolved_inbox(ResolvedInboxItem {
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

pub(crate) fn inbox_done_body(
    s: &RuneShellState,
    entry: &ResolvedInboxItem,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let items: Option<Vec<Item>> = entry.run_id.as_deref().and_then(|id| {
        s.with_workspace(|ws| {
            ws.synced
                .runs
                .iter()
                .find(|run| run.id.0.as_ref() == id)
                .map(|run| run.items.clone())
        })
    });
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
    if let Some(items) = &items {
        for (idx, item) in items.iter().enumerate() {
            if let Some(el) = render_run_item(idx, item, layout.is_phone(), t) {
                detail = detail.child(el);
            }
        }
    }

    col()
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
        .child(detail)
}

pub(crate) fn inbox_waiting_body(
    s: &RuneShellState,
    run_id: &str,
    summary: &str,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let items: Option<Vec<Item>> = s.with_workspace(|ws| {
        ws.synced
            .runs
            .iter()
            .find(|run| run.id.0.as_ref() == run_id)
            .map(|run| run.items.clone())
    });
    let mut feed_items: Vec<El> = Vec::new();
    if let Some(items) = &items {
        for (idx, entry) in items.iter().enumerate() {
            if let Some(el) = render_run_item(idx, entry, layout.is_phone(), t)
            {
                feed_items.push(el);
            }
        }
    } else {
        feed_items.push(pieces::you_message("C", summary, t));
    }

    col()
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
        )
}

fn transcript_user_row() -> El {
    col().w_full().min_w(0.0).py(sp(3.5))
}

fn render_run_item(
    idx: usize,
    item: &Item,
    is_phone: bool,
    t: &Theme,
) -> Option<El> {
    match item {
        Item::User(body) => {
            Some(transcript_user_row().child(pieces::you_message("C", body, t)))
        }
        Item::Heiko(body) | Item::Text(body) => {
            Some(render_assistant_body(body, is_phone, t))
        }
        Item::Plugin(note) => {
            Some(render_assistant_body(&note.text, is_phone, t))
        }
        Item::Tool(card) => Some(render_tool_card(card, is_phone, t)),
        Item::Retry {
            attempt,
            delay,
            error,
        } => {
            let key = format!("retry-{idx}");
            let label = format_retry_label(*attempt, *delay);
            let detail = (!error.trim().is_empty()).then_some(error.as_str());
            Some(render_transcript_notice(
                &key, &label, detail, false, is_phone, t,
            ))
        }
        Item::Stop { stop, .. } => {
            let (label, detail, is_error) = format_stop_notice(stop)?;
            let key = format!("stop-{idx}");
            Some(render_transcript_notice(
                &key,
                &label,
                detail.as_deref(),
                is_error,
                is_phone,
                t,
            ))
        }
        Item::Pictures(_)
        | Item::Thinking { .. }
        | Item::Anchor { .. }
        | Item::Landed(_)
        | Item::ForkReady { .. }
        | Item::Rewrite { .. }
        | Item::TurnEnd { .. } => None,
    }
}

fn render_assistant_body(body: &str, is_phone: bool, t: &Theme) -> El {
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
                    state.push_desktop_action(crate::DesktopAction::OpenUrl(
                        url.to_owned(),
                    ));
                },
            ),
            is_phone,
            t,
        ))
}

fn render_transcript_notice(
    key: &str,
    headline: &str,
    detail: Option<&str>,
    is_error: bool,
    is_phone: bool,
    t: &Theme,
) -> El {
    let glyph = if is_error {
        pieces::status_icon(State::Failing, t)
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

fn render_tool_card(card: &ToolCard, is_phone: bool, t: &Theme) -> El {
    let hang = if is_phone { Hang::Phone } else { Hang::Feed };
    let kind = ToolKind::of(&card.tool).unwrap_or(ToolKind::Run);
    let receipt = match &card.state {
        ToolState::Running => String::new(),
        ToolState::Done { summary } => summary.clone().unwrap_or_default(),
        ToolState::Failed(error) => error.clone(),
        ToolState::Blocked { reason, .. } => reason.clone(),
        ToolState::Flagged { plugin } => format!("flagged by {plugin}"),
    };
    let receipt_el = (!receipt.is_empty()).then(|| {
        text(&receipt)
            .font(text_style(Type::CAPTION))
            .color(t.dim)
            .truncate()
            .min_w(0.0)
    });

    if matches!(card.state, ToolState::Flagged { .. }) {
        let ask_row = pieces::feed_row_saying(
            pieces::status_icon(State::Asks, t),
            &card.tool,
            el().w(0.0).h(0.0),
            None,
            t,
        );
        let card = pieces::ask_card(
            &card.summary,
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

    let glyph = match &card.state {
        ToolState::Running => pieces::status_icon(State::Working, t),
        ToolState::Failed(_) | ToolState::Blocked { .. } => {
            pieces::status_icon(State::Failing, t)
        }
        ToolState::Done { .. } | ToolState::Flagged { .. } => {
            pieces::feed_icon(pieces::tool_icon(&card.tool, Some(kind)), t)
        }
    };

    let is_path = card.summary.contains('/') || card.summary.contains('.');
    let row_el = pieces::feed_row(
        glyph,
        &card.tool,
        &card.summary,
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
