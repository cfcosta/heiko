//! Native plugin-row and preview slots backing the Inbox list and preview pane.

use heiko_ui_client::route::InboxSelection;
use heiko_ui_data::theme::ToolKind;
use heiko_ui_kit_rune::{
    assets::{Icon, State},
    pieces::{self, BtnKind, BtnSize, Hang},
    theme::{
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
use heiko_ui_plugin::points::InboxItem as PluginItem;
use heiko_ui_state::{
    route::Route,
    view::{Item, ToolCard, ToolState},
};
use rune::{El, ScrollSpec, col, el, row, text};

use crate::{
    RuneShellState,
    format::{format_retry_label, format_stop_notice},
    shell::luau_root::{
        ContentFrame,
        inbox::{
            InboxPreview,
            PluginRows,
            Target,
            apply_choice,
            choices,
            origin,
        },
        plugin_helpers::{ScopedSlotSpec, draw_scoped_plugin_node},
        scoped_plugin,
    },
    state::ShellAction,
};

pub(crate) const PLUGIN_ROWS: &str = "native/inbox-plugin-rows";
pub(crate) const BODY: &str = "native/inbox-preview-body";
pub(crate) const FETCH_PREFIX: &str = "heiko-inbox-preview/";

impl PluginRows {
    pub(crate) fn draw_plugins(&self, installation: u64, theme: &Theme) -> El {
        let mut group = col()
            .key("inbox-plugin-rows")
            .w_full()
            .min_h(0.0)
            .my(sp(1.0))
            .fill(theme.card)
            .border(size::LINE, theme.border)
            .radius(radius::BOX)
            .clip_rounded(radius::BOX)
            .scroll(Default::default())
            .children(self.plugins.items.iter().map(|(owner, item)| {
                inbox_plugin_row(owner, item, self, installation, theme)
            }));
        if self.has_run_rows {
            group = group.max_h(if self.compact { 192.0 } else { 260.0 });
        } else {
            group = group.grow(1.0);
        }
        group
    }
}

impl InboxPreview {
    pub(crate) fn mount_spec(&self) -> Option<ScopedSlotSpec<'_>> {
        match &self.target {
            Target::Plugin { provider, .. } => Some(ScopedSlotSpec {
                scope: &self.scope,
                provider,
                fetch_prefix: FETCH_PREFIX,
            }),
            _ => None,
        }
    }

    pub(crate) fn draw_body(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        plugin: Option<&scoped_plugin::Mounted>,
    ) -> Option<El> {
        match &self.target {
            Target::Waiting(_) | Target::Done(_) => {
                Some(self.transcript(state, frame))
            }
            Target::Plugin { provider, item } => {
                let mounted = plugin?;
                let origin = origin(self.scope.owner, item);
                let width = if frame.layout.is_phone() {
                    frame.viewport.0 - 32.0
                } else {
                    frame.viewport.0 - 570.0
                };
                Some(
                    col()
                        .w_full()
                        .grow(1.0)
                        .min_h(0.0)
                        .scroll(Default::default())
                        .child(draw_scoped_plugin_node(
                            state,
                            origin,
                            provider,
                            mounted.key(),
                            &item.detail,
                            width.max(160.0),
                            mounted,
                        )),
                )
            }
        }
    }
}

fn inbox_plugin_row(
    plugin: &'static str,
    pitem: &PluginItem,
    rows: &PluginRows,
    installation: u64,
    t: &Theme,
) -> El {
    let key = format!("inbox-plugin-{plugin}-{}", pitem.id);
    let scope = &rows.scope;
    let current = {
        let scope = scope.clone();
        let id = pitem.id.clone();
        let run = pitem.run.clone();
        let issue = pitem.issue.clone();
        move |state: &RuneShellState| {
            if !scope.accepts(state, installation) {
                return None;
            }
            let inbox = state.plugin_inbox();
            let review =
                inbox.reviews.contains(&InboxSelection::notice(plugin, &id));
            inbox.items.into_iter().find_map(|(by, item)| {
                (by == plugin
                    && item.id == id
                    && item.run == run
                    && item.issue == issue)
                    .then_some((item, review))
            })
        }
    };
    let resolve = current.clone();
    let selected = InboxSelection::notice(plugin, &pitem.id);
    let review = rows.plugins.reviews.contains(&selected);
    let label = pieces::btn(&pitem.title, BtnKind::Ghost, BtnSize::Small, t)
        .key(format!("inbox-plugin-preview-{plugin}-{}", pitem.id))
        .on_press(move |state: &mut RuneShellState| {
            if resolve(state).is_some() {
                state.apply(ShellAction::SelectInboxItem(selected.clone()));
            }
        });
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
    if !pitem.actions.is_empty() || pitem.open.is_some() {
        let mut btns = row().w_full().min_w(0.0).gap(sp(1.5)).flex_wrap();
        for (id, act) in choices(scope.owner, plugin, pitem) {
            let resolve = current.clone();
            btns = btns.child(
                pieces::btn(
                    act.label(),
                    if act.primary() {
                        BtnKind::Primary
                    } else {
                        BtnKind::Secondary
                    },
                    BtnSize::Small,
                    t,
                )
                .key(format!("inbox-plugin-act-{id}"))
                .focusable(true)
                .on_press(move |state: &mut RuneShellState| {
                    if let Some((item, _)) = resolve(state) {
                        apply_choice(state, plugin, &item, &id);
                    }
                }),
            );
        }
        if review {
            btns = btns.child(
                pieces::btn("Review", BtnKind::Secondary, BtnSize::Small, t)
                    .key(format!("inbox-review-{plugin}-{}", pitem.id))
                    .focusable(true)
                    .on_press(move |state: &mut RuneShellState| {
                        if let Some((item, true)) = current(state)
                            && let Some(run) = item.run
                        {
                            state.navigate_workspace(Route::PullRequest(run));
                        }
                    }),
            );
        }
        card = card.child(btns);
    }
    card
}

impl InboxPreview {
    fn transcript(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
    ) -> El {
        let t = frame.theme;
        let mut detail =
            col().w_full().max_w(size::THREAD).min_w(0.0).gap(sp(2.5));
        if let Target::Done(entry) = &self.target {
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
        }
        let detail = state.with_workspace(|ws| {
            let Some(run) = self.open_run().and_then(|id| ws.owned_run(id))
            else {
                return detail;
            };
            detail.children(run.items.iter().enumerate().filter_map(
                |(idx, item)| {
                    render_run_item(idx, item, frame.layout.is_phone(), t)
                },
            ))
        });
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
        Item::Events(card) => Some(render_transcript_notice(
            &format!("delivery-{idx}"),
            &heiko_ui_data::format::counted(card.count(), "event"),
            Some(&card.span),
            false,
            is_phone,
            t,
        )),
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
