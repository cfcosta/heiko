//! The inbox (ADR 0075): what waits on the person in the open project,
//! as a list, with what the selected item is about beside it and its
//! answers under that. A phone shows the list alone, and an item opens
//! to its answer.

use gpui::{AnyElement, Context, Div, SharedString, div, prelude::*};
use heiko_ui_plugin::{ProjectId, points::InboxItem};

use crate::{
    assets::Icon,
    inbox::{About, Done, Item, Mark, ready_issues},
    push::PushState,
    route::Route,
    theme::{Design as _, IconSize, Theme, Type, size, sp, weight},
    ui::{
        self,
        BtnKind,
        BtnSize,
        Hang,
        ItemLook,
        badge,
        btn,
        btn_with,
        change_row,
        end_card,
        feed_card,
        icon,
        item_row,
        kbd,
        list_pane,
        phone_back,
        phone_tabs,
        phone_top_bar,
        pill,
        status_icon,
        status_icon_in,
        tab_with,
        top_bar,
    },
    workspace::Workspace,
};

/// What the list says when nothing waits, and when nothing was
/// answered yet.
pub const NOTHING_WAITS: &str = "Nothing waits on you.";
pub const NOTHING_DONE: &str = "Nothing answered yet.";

/// A mark as an item's row draws it: a state's icon in its own color,
/// any other in the quiet one. `answered` draws both in the color of
/// something done.
fn mark(mark: Mark, answered: bool, t: &Theme) -> AnyElement {
    match mark {
        Mark::State(state) if answered => {
            status_icon_in(state, t.dim).into_any_element()
        }
        Mark::State(state) => status_icon(state, t).into_any_element(),
        Mark::Icon(glyph) => icon(
            glyph,
            IconSize::BASE,
            if answered { t.dim } else { t.text_soft },
        )
        .into_any_element(),
    }
}

/// The inbox's two tabs: Waiting, with how many wait, and Done.
pub fn tabs(
    ws: &Workspace,
    touch: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let on_done = matches!(ws.route, Route::Inbox { done: true, .. });
    let waits = ws.inbox_count();
    let count = (waits > 0)
        .then(|| badge(waits.to_string(), true, t).into_any_element());
    vec![
        div()
            .id("inbox-waiting")
            .flex_shrink_0()
            .cursor_pointer()
            .child(tab_with(None, "Waiting", count, !on_done, touch, t))
            .on_click(cx.listener(|ws, _, _, cx| ws.show_inbox_tab(false, cx)))
            .into_any_element(),
        div()
            .id("inbox-done")
            .flex_shrink_0()
            .cursor_pointer()
            .child(tab_with(None, "Done", None, on_done, touch, t))
            .on_click(cx.listener(|ws, _, _, cx| ws.show_inbox_tab(true, cx)))
            .into_any_element(),
    ]
}

/// The rows of the tab on screen, each selecting itself; or the one
/// calm line of an empty tab.
pub fn rows(
    ws: &Workspace,
    touch: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let selected = ws.inbox_selected();
    let on_done = matches!(ws.route, Route::Inbox { done: true, .. });
    let time = |time: &str| (!time.is_empty()).then(|| time.to_owned().into());
    let rows: Vec<(String, Div)> = if on_done {
        ws.inbox_done()
            .into_iter()
            .enumerate()
            .map(|(at, done)| {
                let look = ItemLook {
                    selected: selected == Some(at),
                    answered: true,
                    touch,
                    tall: at % 2 == 0,
                    ..ItemLook::default()
                };
                let row = item_row(
                    mark(done.mark(), true, t),
                    done.title.clone(),
                    None,
                    done.line.clone(),
                    look,
                    t,
                );
                (done.id, row)
            })
            .collect()
    } else {
        ws.inbox_waiting()
            .into_iter()
            .enumerate()
            .map(|(at, item)| {
                let look = ItemLook {
                    selected: selected == Some(at),
                    touch,
                    tall: at % 2 == 0,
                    ..ItemLook::default()
                };
                let row = item_row(
                    mark(item.mark, false, t),
                    item.title.clone(),
                    time(&item.time),
                    item.line.clone(),
                    look,
                    t,
                );
                (item.id, row)
            })
            .collect()
    };
    if rows.is_empty() {
        return vec![
            ui::empty(if on_done { NOTHING_DONE } else { NOTHING_WAITS }, t)
                .debug_selector(|| "inbox-empty".to_owned())
                .into_any_element(),
        ];
    }
    rows.into_iter()
        .enumerate()
        .map(|(at, (id, row))| {
            let selector = format!("inbox-item:{id}");
            div()
                .id(SharedString::from(format!("inbox-row-{at}")))
                .debug_selector(move || selector.clone())
                .flex_shrink_0()
                .child(row)
                .on_click(
                    cx.listener(move |ws, _, _, cx| ws.select_inbox(at, cx)),
                )
                .into_any_element()
        })
        .collect()
}

/// The list's own bar on a desktop: the tabs, and New run.
fn list_bar(ws: &Workspace, t: &Theme, cx: &mut Context<Workspace>) -> Div {
    let new_run = div()
        .id("inbox-new-run")
        .cursor_pointer()
        .child(btn_with(
            Some(
                icon(Icon::Plus, IconSize::SMALL, t.text_soft)
                    .into_any_element(),
            ),
            "New run",
            None,
            BtnKind::Plain,
            BtnSize::Small,
            t,
        ))
        .on_click(cx.listener(|ws, _, window, cx| ws.start_new_run(window, cx)));
    top_bar(t)
        .pl(sp(4.))
        .child(
            div()
                .flex()
                .gap(sp(0.5))
                .ml(sp(-1.5))
                .children(tabs(ws, false, t, cx)),
        )
        .child(ui::bar_actions(vec![new_run.into_any_element()]))
}

/// The inbox on a desktop: the list at the left, and at the right what
/// the selected item is about.
pub fn render(
    ws: &Workspace,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let list = list_pane(t)
        .debug_selector(|| "inbox-list".to_owned())
        .child(list_bar(ws, t, cx))
        .child(
            div()
                .id("inbox-rows")
                .flex_1()
                .min_h(size::NONE)
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .children(rows(ws, false, t, cx)),
        );
    // Where the panel has no room for both, the detail goes under the
    // list, as the boards' row wraps.
    let rem = ws.rem();
    let stacked = ws.screen_width()
        < size::LIST.to_pixels(rem) + size::INBOX_DETAIL.to_pixels(rem);
    let detail = div()
        .debug_selector(|| "inbox-detail".to_owned())
        // The list keeps its width; the detail takes the rest.
        .flex_grow(999.)
        .flex_shrink_1()
        .flex_basis(size::INBOX_DETAIL)
        .min_w(size::NONE)
        .min_h(size::NONE)
        .flex()
        .flex_col()
        .children(detail(ws, false, t, cx));
    if stacked {
        return div()
            .flex_1()
            .min_h(size::NONE)
            .flex()
            .flex_col()
            .child(
                list.flex_none()
                    .max_w_full()
                    .max_h(gpui::relative(0.4))
                    .border_r_0()
                    .border_b_1(),
            )
            .child(detail)
            .into_any_element();
    }
    div()
        .flex_1()
        .min_h(size::NONE)
        .flex()
        .child(list)
        .child(detail)
        .into_any_element()
}

/// The list alone, as a phone shows it under its tabs.
pub fn phone_list(
    ws: &Workspace,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    div()
        .flex_1()
        .min_h(size::NONE)
        .flex()
        .flex_col()
        .child(phone_tabs("inbox-tabs", tabs(ws, true, t, cx), t))
        .child(
            div()
                .id("inbox-rows")
                .flex_1()
                .min_h(size::NONE)
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .children(rows(ws, true, t, cx)),
        )
}

/// What a detail's bar leads to, at its right.
struct Way {
    label: String,
    /// The key that does the same.
    key: bool,
}

/// What the selected item is about, as its bar says it: its mark, its
/// name, and the way to the rest.
struct Head {
    mark: AnyElement,
    name: String,
    way: Option<Way>,
}

fn head(ws: &Workspace, t: &Theme) -> Option<Head> {
    if let Some(done) = ws.inbox_done_item() {
        let run = done.run.as_ref().and_then(|run| ws.run(run));
        return Some(Head {
            // A run is as it stands now.
            mark: match run {
                Some(run) => status_icon(ws.run_state(run), t).into_any_element(),
                None => mark(done.mark(), true, t),
            },
            name: done.title.clone(),
            way: run
                .map(|_| "Open the run")
                .or(done.issue.as_ref().map(|_| "Open the issue"))
                .map(|label| Way {
                    label: label.to_owned(),
                    key: true,
                }),
        });
    }
    let item = ws.inbox_item()?;
    let way = match &item.about {
        About::Run(_) => Some(("Open the run".to_owned(), true)),
        About::Move { .. } => Some(("Open the issue".to_owned(), true)),
        About::Push { .. } => Some(("Repositories".to_owned(), false)),
        About::Issues => Some(("All issues".to_owned(), false)),
        // A plugin's own way to the rest of it, when it gives one.
        About::Plugin { item: of, .. } => match &of.open {
            Some(open) => Some((open.label.clone(), false)),
            None if of.run.is_some() => Some(("Open the run".to_owned(), true)),
            None if of.issue.is_some() => {
                Some(("Open the issue".to_owned(), true))
            }
            None => None,
        },
        About::Left { run, agent, .. } => Some(match run {
            Some(_) => ("Open the run".to_owned(), true),
            None => (format!("Open {agent}"), true),
        }),
    };
    Some(Head {
        mark: mark(item.mark, false, t),
        // A move's item is its run's; what it is about is the issue.
        name: match (&item.about, &item.issue) {
            (About::Move { .. }, Some(issue)) => issue.clone(),
            _ => item.title.clone(),
        },
        way: way.map(|(label, key)| Way { label, key }),
    })
}

/// The button a detail's bar ends with: the way to the rest of what
/// the item is about, which Enter takes too.
fn way_button(way: Way, t: &Theme, cx: &mut Context<Workspace>) -> AnyElement {
    div()
        .id("inbox-open")
        .cursor_pointer()
        .child(btn_with(
            None,
            way.label,
            way.key.then(|| kbd("\u{21b5}", t).into_any_element()),
            BtnKind::Ghost,
            BtnSize::Base,
            t,
        ))
        .on_click(cx.listener(|ws, _, _, cx| {
            ws.open_inbox_way(cx);
        }))
        .into_any_element()
}

/// The selected item's own bar on a desktop, and what it is about under
/// it. Nothing for an empty tab.
pub fn detail(
    ws: &Workspace,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let Some(head) = head(ws, t) else {
        return Vec::new();
    };
    let mut parts: Vec<AnyElement> = Vec::new();
    if !compact {
        parts.push(
            top_bar(t)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(sp(2.))
                        .min_w(size::NONE)
                        .child(head.mark)
                        .child(
                            div()
                                .min_w(size::NONE)
                                .truncate()
                                .typeset(Type::CONTROL)
                                .font_weight(weight::EMPHASIS)
                                .text_color(t.text)
                                .child(head.name),
                        ),
                )
                .child(ui::bar_actions(
                    head.way
                        .map(|way| way_button(way, t, cx))
                        .into_iter()
                        .collect(),
                ))
                .into_any_element(),
        );
    }
    parts.extend(body(ws, compact, t, cx));
    parts
}

/// The phone's top bar over an opened item: back to the list, the
/// item's mark and name, and the way to the rest.
pub fn phone_bar(
    ws: &Workspace,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    let back = div()
        .id("phone-back")
        .flex_shrink_0()
        .child(phone_back("Inbox", t))
        .on_click(cx.listener(|ws, _, _, cx| ws.back(cx)));
    let head = head(ws, t);
    let open = head.as_ref().and_then(|head| head.way.as_ref()).map(|_| {
        ui::touch_icon_button("phone-inbox-open", Icon::Runs, t)
            .on_click(cx.listener(|ws, _, _, cx| {
                ws.open_inbox_item(cx);
            }))
            .into_any_element()
    });
    let title = head.map(|head| {
        div()
            .flex()
            .items_center()
            .min_w(size::NONE)
            .gap(sp(2.))
            .child(head.mark)
            .child(div().min_w(size::NONE).truncate().child(head.name))
            .into_any_element()
    });
    phone_top_bar(back, title, open.into_iter().collect(), t)
}

/// What the selected item is about, under its bar.
fn body(
    ws: &Workspace,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    // What was answered: the run as it went on, or how it was said.
    if let Some(done) = ws.inbox_done_item() {
        return match done.run.as_ref().and_then(|run| ws.run(run)) {
            Some(_) => run_body(ws, false, compact, t, cx),
            None => vec![page(vec![answered(&done, t)], compact)],
        };
    }
    let Some(item) = ws.inbox_item() else {
        return Vec::new();
    };
    let Some(project) = ws.open_project() else {
        return Vec::new();
    };
    match &item.about {
        About::Run(_) => run_body(ws, true, compact, t, cx),
        About::Move { id, .. } => vec![page(
            ui::screens::issue::move_detail(ws, id, compact, t, cx)
                .map(IntoElement::into_any_element)
                .into_iter()
                .collect(),
            compact,
        )],
        About::Push { repo } => {
            vec![page(push(ws, repo, compact, t, cx), compact)]
        }
        About::Issues => vec![page(issues(ws, t, cx), compact)],
        About::Plugin { plugin, item: of } => vec![page(
            plugin_item(ws, &project, &item, plugin, of, compact, t, cx),
            compact,
        )],
        About::Left { body, .. } => vec![page(
            vec![
                ui::feed_prose(body, compact, t).into_any_element(),
            ],
            compact,
        )],
    }
}

/// A detail that is no chat (`.thread` and `.col`): its parts one
/// under the other, scrolling when they are taller than the panel.
fn page(parts: Vec<AnyElement>, compact: bool) -> AnyElement {
    div()
        .id("inbox-page")
        .flex_1()
        .min_h(size::NONE)
        .overflow_y_scroll()
        .child(
            ui::thread_row(
                div().w_full().flex().flex_col().gap(sp(5.)).children(parts),
                compact,
            )
            .py(sp(if compact { 4. } else { 7. })),
        )
        .into_any_element()
}

/// How an item was answered, where there is no run to show.
fn answered(done: &Done, t: &Theme) -> AnyElement {
    div()
        .debug_selector(|| "inbox-answered".to_owned())
        .typeset(Type::LEAD)
        .text_color(t.text_soft)
        .child(done.line.clone())
        .into_any_element()
}

/// A run's item: the end of its chat, and under it what the person
/// writes to it in.
fn run_body(
    ws: &Workspace,
    from_start: bool,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let Some(run) = ws.shown_run() else {
        return Vec::new();
    };
    let at = heiko_ui_plugin::points::AtRun { run: run.info() };
    let tail = ui::transcript::tail(ws, run, from_start, t, compact, cx);
    vec![
        div()
            .id("inbox-thread")
            .flex_1()
            .min_h(size::NONE)
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .pt(sp(if compact { 4. } else { 7. }))
            .children(tail)
            .into_any_element(),
        ws.run_composer(Some(&at), compact, t, cx),
    ]
}

/// A repository's changes the forge lacks: their titles, then Push.
fn push(
    ws: &Workspace,
    repo: &str,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let mut parts = Vec::new();
    let titles = ws
        .catalog
        .repo(repo)
        .map(|repo| repo.ahead.clone())
        .unwrap_or_default();
    if !titles.is_empty() {
        parts.push(
            feed_card(false, Hang::Flush, t)
                .children(titles.into_iter().enumerate().map(|(n, title)| {
                    change_row("", title, None, n == 0, true, false, t)
                }))
                .into_any_element(),
        );
    }
    let Some((ahead, branch)) = ws.unpushed(repo) else {
        return parts;
    };
    let forge = ws.catalog.forge_name().to_owned();
    let (name, fetch) = (repo.to_owned(), repo.to_owned());
    let card = match ws.push_state(repo) {
        Some(PushState::Moved { branch, ahead }) => end_card(
            format!("{forge}'s {branch} moved since the last fetch"),
            vec![
                div()
                    .id("fetch-and-push")
                    .child(btn(
                        "Fetch and push",
                        BtnKind::Primary,
                        ui::screens::issue::touch(compact),
                        t,
                    ))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.push(&fetch, true, cx)
                    }))
                    .into_any_element(),
            ],
            vec![
                format!(
                    "{} not pushed",
                    crate::attention::count(*ahead as usize, "change")
                )
                .into(),
            ],
            true,
            Hang::Flush,
            t,
        ),
        state => {
            let pushing = matches!(state, Some(PushState::Pushing { .. }));
            end_card(
                format!(
                    "{branch} is {} ahead of {forge}",
                    crate::attention::count(ahead as usize, "change")
                ),
                vec![
                    div()
                        .id("inbox-push")
                        .child(btn(
                            if pushing { "Pushing\u{2026}" } else { "Push" },
                            BtnKind::Primary,
                            ui::screens::issue::touch(compact),
                            t,
                        ))
                        .when(pushing, |button| button.opacity(0.6))
                        .when(!pushing, |button| {
                            button.on_click(cx.listener(move |ws, _, _, cx| {
                                ws.push(&name, false, cx)
                            }))
                        })
                        .into_any_element(),
                ],
                Vec::new(),
                false,
                Hang::Flush,
                t,
            )
        }
    };
    // Under what it is about, as the boards' `.endc` stands off.
    parts.push(card.mt(sp(2.)).into_any_element());
    parts
}

/// The issues that are ready to pick up: a row each, with its id, its
/// title, its priority and "Start a run".
fn issues(
    ws: &Workspace,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let Some((_, book)) = ws.issue_book() else {
        return Vec::new();
    };
    let rows = ready_issues(&book).into_iter().enumerate().map(|(n, issue)| {
        let id = issue.id.clone();
        let selector = format!("inbox-start:{id}");
        let start = div()
            .id(SharedString::from(format!("inbox-start-{n}")))
            .debug_selector(move || selector.clone())
            .cursor_pointer()
            .child(btn("Start a run", BtnKind::Plain, BtnSize::Small, t))
            .on_click(cx.listener(move |ws, _, window, cx| {
                ws.start_a_run(&id, window, cx)
            }));
        let trailing = div()
            .flex()
            .items_center()
            .gap(sp(3.))
            .children(
                (!issue.priority.is_empty())
                    .then(|| pill(issue.priority.clone(), t)),
            )
            .child(start);
        change_row(
            issue.id.clone(),
            issue.shown_title().to_owned(),
            Some(trailing.into_any_element()),
            n == 0,
            false,
            false,
            t,
        )
    });
    vec![
        feed_card(false, Hang::Flush, t)
            .children(rows)
            .into_any_element(),
    ]
}

/// A plugin's item: what it is about, as the plugin draws it, then the
/// card of its answers.
#[allow(clippy::too_many_arguments)]
fn plugin_item(
    ws: &Workspace,
    project: &ProjectId,
    item: &Item,
    plugin: &str,
    of: &InboxItem,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let mut parts = Vec::new();
    let known = crate::plugins::registry()
        .plugins()
        .map(|plugin| plugin.name())
        .find(|name| *name == plugin);
    if let Some(known) = known
        && of.detail != heiko_ui_plugin::tree::Node::Spacer
    {
        let origin = crate::plugins::Origin {
            run: None,
            params: [(
                crate::route::PROJECT_PARAM.to_owned(),
                project.0.clone(),
            )]
            .into(),
        };
        // Each piece of the detail is a part of the column, as far
        // from the next as the card of answers is from the last.
        let pieces = match &of.detail {
            heiko_ui_plugin::tree::Node::Stack { children } => {
                children.iter().collect()
            }
            whole => vec![whole],
        };
        for (n, piece) in pieces.into_iter().enumerate() {
            parts.push(ws.plugin_tree(
                known,
                &format!("inbox-{}-{n}", item.id),
                piece,
                origin.clone(),
                cx,
            ));
        }
    }
    if of.prompt.is_empty() && of.actions.is_empty() {
        return parts;
    }
    let size = ui::screens::issue::touch(compact);
    let actions = of
        .actions
        .iter()
        .enumerate()
        .map(|(n, action)| {
            let (project, id, plugin, carried) = (
                project.clone(),
                item.id.clone(),
                plugin.to_owned(),
                action.clone(),
            );
            let selector = format!("inbox-answer:{}", action.label);
            div()
                .id(SharedString::from(format!("inbox-answer-{n}")))
                .debug_selector(move || selector.clone())
                .cursor_pointer()
                .child(btn(
                    action.label.clone(),
                    if action.primary {
                        BtnKind::Primary
                    } else {
                        BtnKind::Plain
                    },
                    size,
                    t,
                ))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.answer_inbox_item(&project, &id, &plugin, &carried, cx)
                }))
                .into_any_element()
        })
        .collect();
    parts.push(
        end_card(
            if of.prompt.is_empty() {
                of.line.clone()
            } else {
                of.prompt.clone()
            },
            actions,
            Vec::new(),
            false,
            Hang::Flush,
            t,
        )
        .mt(sp(2.))
        .into_any_element(),
    );
    parts
}
