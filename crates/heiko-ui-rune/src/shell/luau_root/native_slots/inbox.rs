//! Native plugin-row and preview slots backing the Inbox list and preview pane.

use std::{collections::BTreeSet, rc::Rc};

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
    plugins::Origin,
    route::Route,
    view::{Item, ToolCard, ToolState},
};
use rune::{El, ScrollSpec, col, el, row, text};

use crate::{
    RuneShellState,
    format::{format_retry_label, format_stop_notice},
    shell::luau_root::{
        ActiveRoot,
        ContentFrame,
        plugin_helpers::{ScopedSlotSpec, draw_scoped_plugin_node},
        scoped_plugin,
        ui_dispatch::nav::apply_inbox_plugin_answer,
    },
    state::{
        ResolvedInboxItem,
        ShellAction,
        ShellLayout,
        WaitingInboxRun,
        inbox_plugin_resolution_id,
    },
};

pub(crate) const PLUGIN_ROWS: &str = "native/inbox-plugin-rows";
pub(crate) const BODY: &str = "native/inbox-preview-body";
pub(crate) const REPLY: &str = "native/inbox-preview-reply";
pub(crate) const FETCH_PREFIX: &str = "heiko-inbox-preview/";

#[derive(PartialEq)]
pub(crate) struct InboxList {
    pub(crate) has_plugin_rows: bool,
    has_run_rows: bool,
    project: String,
    compact: bool,
    plugin_rows: Vec<(&'static str, PluginItem)>,
}

impl InboxList {
    pub(crate) fn capture(
        state: &RuneShellState,
        compact: bool,
    ) -> Option<Self> {
        let (done, project) = state.with_workspace(|workspace| {
            let Route::Inbox { done, .. } = workspace.route() else {
                return None;
            };
            Some((*done, workspace.active_project_id()))
        })?;
        let project = project.map(|id| id.0).unwrap_or_default();
        let plugin_rows = if done {
            Vec::new()
        } else {
            let plugins = state.plugin_inbox_items();
            let mut seen_plugin_ids = BTreeSet::new();
            let mut ambiguous = BTreeSet::new();
            for (owner, item) in &plugins {
                if !seen_plugin_ids.insert((*owner, item.id.as_str())) {
                    ambiguous.insert((*owner, item.id.as_str()));
                }
            }
            plugins
                .iter()
                .filter(|(owner, item)| {
                    *owner != "heiko-direnv"
                        && !ambiguous.contains(&(*owner, item.id.as_str()))
                })
                .cloned()
                .collect()
        };
        let has_run_rows = !done
            && state.with_workspace(|ws| {
                ws.synced.runs.iter().any(|run| ws.run_in_inbox(run))
            });
        Some(Self {
            has_plugin_rows: !plugin_rows.is_empty(),
            has_run_rows,
            project,
            compact,
            plugin_rows,
        })
    }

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
            .children(self.plugin_rows.iter().map(|(owner, item)| {
                inbox_plugin_row(
                    owner,
                    item,
                    &self.project,
                    Some(installation),
                    theme,
                )
            }));
        if self.has_run_rows {
            group = group.max_h(if self.compact { 192.0 } else { 260.0 });
        } else {
            group = group.grow(1.0);
        }
        group
    }
}

#[derive(PartialEq)]
pub(crate) struct InboxPreview {
    pub(crate) has_reply: bool,
    scope: scoped_plugin::Scope,
    project: Option<String>,
    target: Target,
    open_run: Option<String>,
}

#[derive(PartialEq)]
enum Target {
    Waiting(WaitingInboxRun),
    Done(ResolvedInboxItem),
    Plugin {
        owner: &'static str,
        item: Box<PluginItem>,
    },
}

impl InboxPreview {
    pub(crate) fn capture(
        state: &RuneShellState,
        compact: bool,
    ) -> Option<Self> {
        let (route, project) = state.with_workspace(|workspace| {
            (workspace.route().clone(), workspace.active_project_id())
        });
        let Route::Inbox { done, item } = &route else {
            return None;
        };
        if compact && item.is_none() {
            return None;
        }
        let project = project.map(|id| id.0);
        let scope =
            scoped_plugin::Scope::new(state, route.clone(), project.as_deref());
        let target = if *done {
            Target::Done(state.done_preview_item()?)
        } else if let Some(selected) =
            item.as_ref().filter(|id| id.starts_with("inbox-plugin/"))
        {
            let (owner, item) = state.plugin_inbox_items().into_iter().find(
                |(owner, item)| {
                    inbox_plugin_resolution_id(owner, &item.id) == *selected
                },
            )?;
            Target::Plugin {
                owner,
                item: Box::new(item),
            }
        } else {
            Target::Waiting(state.inbox_preview_run_entry()?)
        };
        let run = match &target {
            Target::Waiting(item) => Some(item.run_id.as_str()),
            Target::Done(item) => item.run_id.as_deref(),
            Target::Plugin { item, .. } => {
                item.run.as_ref().map(|id| id.0.as_ref())
            }
        };
        let (open_run, has_reply) = state.with_workspace(|workspace| {
            let target_run = run.and_then(|id| {
                workspace.synced.runs.iter().find(|entry| {
                    entry.id.0.as_ref() == id
                        && workspace.run_in_active_project(entry)
                })
            });
            let reply = matches!(target, Target::Waiting(_))
                && target_run.is_some_and(|run| {
                    run.ending.is_none()
                        && workspace.composer_target_run().as_ref()
                            == Some(&run.id)
                });
            (target_run.map(|run| run.id.0.to_string()), reply)
        });
        Some(Self {
            has_reply,
            scope,
            project,
            target,
            open_run,
        })
    }

    pub(crate) fn mount_spec(&self) -> Option<ScopedSlotSpec<'_>> {
        match &self.target {
            Target::Plugin { owner, .. } => Some(ScopedSlotSpec {
                scope: &self.scope,
                provider: owner,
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
            Target::Waiting(item) => Some(inbox_waiting_body(
                state,
                &item.run_id,
                &item.summary,
                frame.layout,
                frame.theme,
            )),
            Target::Done(item) => {
                Some(inbox_done_body(state, item, frame.layout, frame.theme))
            }
            Target::Plugin { owner, item } => {
                let mounted = plugin?;
                let mut origin = Origin {
                    run: item.run.clone(),
                    params: Default::default(),
                };
                if let Some(project) = &self.project {
                    origin.params.insert("project".into(), project.clone());
                }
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
                            owner,
                            mounted.key(),
                            &item.detail,
                            width.max(160.0),
                            mounted,
                        )),
                )
            }
        }
    }

    pub(crate) fn reply_authority(
        &self,
        installation: u64,
    ) -> Option<crate::composer::ComposerAuthority> {
        if !self.has_reply {
            return None;
        }
        let run = self.open_run.clone()?;
        let scope = self.scope.clone();
        Some(Rc::new(move |state| {
            matches!(&state.window_root, ActiveRoot::Installed { installation: active, .. } if *active == installation)
                && scope.active(state)
                && state.with_workspace(|workspace| {
                    workspace
                        .composer_target_run()
                        .is_some_and(|id| id.0.as_ref() == run)
                        && workspace.synced.runs.iter().any(|entry| {
                            entry.id.0.as_ref() == run && entry.ending.is_none()
                        })
                })
        }))
    }
}

fn inbox_plugin_row(
    plugin: &'static str,
    pitem: &PluginItem,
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
        let selected = inbox_plugin_resolution_id(plugin, &id);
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
        ActiveRoot::Installed { installation, .. } if *installation == expected
    )) && state.with_workspace(|workspace| matches!(workspace.route(), Route::Inbox { done: false, .. }))
        && state.active_workspace_project_id().as_ref().is_some_and(|active| active.as_str() == project)
}

fn inbox_done_body(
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

fn inbox_waiting_body(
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
