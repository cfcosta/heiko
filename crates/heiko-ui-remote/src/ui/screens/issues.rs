//! The open project's issues (ADR 0075): the board, one column of cards
//! for each of the book's columns; the list, the same issues one row
//! each, grouped by column; and the views the plugin that keeps them
//! has of them, its own pages under the same bar. A phone shows one
//! column at a time, chosen from a row of them.

use std::collections::BTreeSet;

use gpui::{AnyElement, Context, Div, SharedString, div, prelude::*};
use heiko_ui_kit::assets::{Icon, State};
use heiko_ui_plugin::points::{IssueBook, IssueHead, IssueMaker, IssuePr};

use crate::{
    route::{IssuesView, Route},
    theme::{Design as _, IconSize, Theme, Type, size, sp, weight},
    ui::{self, BtnKind, BtnSize},
    view::RunView,
    workspace::{Workspace, issues::shows},
};

/// The columns' shares of the list's width past their padding, as the
/// board's table gives them at 1440 px: the issue's id, its title, its
/// runs, its priority, who made it.
const WEIGHTS: [f32; 5] = [82., 519., 284., 99., 62.];

/// What the open screen shows of the issues, when it is theirs.
fn shown(
    ws: &Workspace,
) -> Option<(IssuesView, Option<&str>, &BTreeSet<String>)> {
    match ws.route() {
        Route::Issues {
            view,
            column,
            filters,
        } => Some((*view, column.as_deref(), filters)),
        _ => None,
    }
}

impl Workspace {
    /// Shows the issues another way, or other issues of them: the
    /// screen stays the one to go back from.
    pub fn show_issues(
        &mut self,
        view: IssuesView,
        column: Option<String>,
        filters: BTreeSet<String>,
        cx: &mut Context<Self>,
    ) {
        let route = Route::Issues {
            view,
            column,
            filters,
        };
        if matches!(self.route, Route::Issues { .. }) {
            self.route = route;
            self.entered(cx);
        } else {
            self.navigate(route, cx);
        }
    }

    /// The column of `book` a phone shows: the one the screen names
    /// while the book has it, else the first with an issue `filters`
    /// show, else the first.
    pub fn board_column(
        &self,
        book: &IssueBook,
        column: Option<&str>,
        filters: &BTreeSet<String>,
    ) -> usize {
        column
            .and_then(|id| book.columns.iter().position(|col| col.id == id))
            .or_else(|| {
                book.columns.iter().position(|col| {
                    book.in_column(&col.id).any(|issue| shows(issue, filters))
                })
            })
            .unwrap_or(0)
    }

    /// The views of the open project's issues, as tabs in the top bar:
    /// Board, List, then the plugin's own. None off the issues screen.
    pub(crate) fn issues_tabs(
        &self,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let (open, column, filters) = shown(self)?;
        let (_, book) = self.issue_book()?;
        let views = [
            ("Board".to_owned(), IssuesView::Board),
            ("List".to_owned(), IssuesView::List),
        ]
        .into_iter()
        .chain(
            book.views
                .iter()
                .enumerate()
                .map(|(n, view)| (view.label.clone(), IssuesView::Page(n))),
        );
        let tabs = views.enumerate().map(|(n, (label, view))| {
            let selector = format!("issues-view:{label}");
            let (column, filters) =
                (column.map(str::to_owned), filters.clone());
            div()
                .id(("issues-view", n))
                .debug_selector(move || selector.clone())
                .flex_shrink_0()
                .child(ui::tab(label, view == open, t))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.show_issues(view, column.clone(), filters.clone(), cx)
                }))
        });
        Some(div().flex().flex_shrink_0().gap(sp(0.5)).children(tabs))
    }

    /// What narrows the issues, at the top bar's right: the book's
    /// filters while the board or list is open, each pressed one lit,
    /// then New issue.
    pub(crate) fn issues_actions(
        &self,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some((view, column, filters)) = shown(self) else {
            return Vec::new();
        };
        let Some((_, book)) = self.issue_book() else {
            return Vec::new();
        };
        let mut actions = if matches!(view, IssuesView::Page(_)) {
            Vec::new()
        } else {
            filter_pills(view, column, filters, &book, t, cx)
        };
        let spaced = !actions.is_empty();
        actions.push(
            div()
                .id("new-issue")
                .flex_shrink_0()
                .when(spaced, |btn| btn.ml(sp(2.)))
                .child(ui::btn_with(
                    Some(
                        ui::icon(Icon::Plus, IconSize::BASE, t.text)
                            .into_any_element(),
                    ),
                    "New issue",
                    None,
                    BtnKind::Plain,
                    BtnSize::Base,
                    t,
                ))
                .on_click(cx.listener(|ws, _, window, cx| {
                    ws.pick_new_run_issue(None, cx);
                    ws.start_new_run(window, cx)
                }))
                .into_any_element(),
        );
        actions
    }
}

fn filter_pills(
    view: IssuesView,
    column: Option<&str>,
    filters: &BTreeSet<String>,
    book: &IssueBook,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    book.filters
        .iter()
        .enumerate()
        .map(|(n, kept)| {
            let on = filters.contains(&kept.id);
            let selector = format!("issue-filter:{}", kept.id);
            let mut next = filters.clone();
            if on {
                next.remove(&kept.id);
            } else {
                next.insert(kept.id.clone());
            }
            let column = column.map(str::to_owned);
            div()
                .id(("issue-filter", n))
                .debug_selector(move || selector.clone())
                .flex_shrink_0()
                .cursor_pointer()
                .child(ui::pill(kept.label.clone(), t).when(on, |pill| {
                    pill.bg(t.raised)
                        .border_color(t.accent_text)
                        .text_color(t.text)
                }))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.show_issues(view, column.clone(), next.clone(), cx)
                }))
                .into_any_element()
        })
        .collect()
}

/// The issues screen under its bar.
pub fn render(
    ws: &Workspace,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let Some((view, column, filters)) = shown(ws) else {
        return div().into_any_element();
    };
    let Some((plugin, book)) = ws.issue_book() else {
        return ui::screen(
            "issues",
            compact,
            ui::empty("Issues aren't enabled for this project.", t),
        )
        .into_any_element();
    };
    match view {
        IssuesView::Board if compact => {
            phone_board(ws, &book, column, filters, t, cx)
        }
        IssuesView::Board => board(ws, &book, filters, t, cx),
        IssuesView::List => list(ws, &book, filters, compact, t, cx),
        IssuesView::Page(n) => book
            .views
            .get(n)
            .and_then(|view| {
                ws.link_route(&view.link.clone().from(plugin), None)
            })
            .and_then(|route| match route {
                Route::Plugin {
                    plugin,
                    page,
                    params,
                } => ws.plugin_page(&plugin, &page, &params, cx),
                _ => None,
            })
            .unwrap_or_else(|| {
                ui::screen(
                    "issues",
                    compact,
                    ui::empty("This view's page is not here.", t),
                )
                .into_any_element()
            }),
    }
}

/// The issues of `column` that `filters` show, in the book's order.
fn column_issues<'a>(
    book: &'a IssueBook,
    column: &'a str,
    filters: &'a BTreeSet<String>,
) -> impl Iterator<Item = &'a IssueHead> + 'a {
    book.in_column(column)
        .filter(move |issue| shows(issue, filters))
}

/// Who made an issue, as the small square on its card: the person's
/// initial, as the catalog has it, or the agent's spark.
pub(crate) fn maker(ws: &Workspace, issue: &IssueHead, t: &Theme) -> Div {
    let (maker, who) = match issue.maker {
        IssueMaker::Person => {
            let letter = ws.catalog.person_initial();
            (ui::Maker::You(letter.clone().into()), letter)
        }
        IssueMaker::Agent => (ui::Maker::Agent, "agent".to_owned()),
    };
    let selector = format!("issue-maker:{}:{who}", issue.id);
    ui::maker_mark(maker, t).debug_selector(move || selector.clone())
}

/// What an issue's card or row ends with.
enum Foot<'a> {
    /// The runs that work on it.
    Runs(Vec<&'a RunView>),
    /// Nothing works on it and it is ready: the way to start a run.
    Start,
    /// It waits on other issues.
    Waits,
    Nothing,
}

fn foot<'a>(
    ws: &'a Workspace,
    book: &IssueBook,
    issue: &IssueHead,
) -> Foot<'a> {
    let runs = ws.runs_on(issue);
    let ready = book
        .columns
        .first()
        .is_some_and(|first| first.id == issue.column);
    if !runs.is_empty() {
        Foot::Runs(runs)
    } else if ready {
        Foot::Start
    } else if !issue.waits_on.is_empty() {
        Foot::Waits
    } else {
        Foot::Nothing
    }
}

/// A run of an issue: its status icon and its name, opening it.
fn run_link(
    ws: &Workspace,
    issue: &IssueHead,
    run: &RunView,
    gap: f32,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let selector = format!("issue-run:{}:{}", issue.id, run.id);
    let route = Route::Run(run.id.clone());
    div()
        .id(SharedString::from(format!(
            "issue-run-{}-{}",
            issue.id, run.id
        )))
        .debug_selector(move || selector.clone())
        .min_w(size::NONE)
        .cursor_pointer()
        .child(
            ui::issue_run(
                ui::status_icon(ws.run_state(run), t),
                run.title.clone(),
            )
            .gap(sp(gap)),
        )
        .on_click(cx.listener(move |ws, _, _, cx| {
            cx.stop_propagation();
            ws.navigate(route.clone(), cx)
        }))
        .into_any_element()
}

/// "Start a run", on an issue that is ready and has none: it opens the
/// issue on the new run's composer.
fn start_button(
    issue: &IssueHead,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let selector = format!("issue-start:{}", issue.id);
    let id = issue.id.clone();
    div()
        .id(SharedString::from(format!("issue-start-{}", issue.id)))
        .debug_selector(move || selector.clone())
        .flex_shrink_0()
        .child(ui::btn("Start a run", BtnKind::Plain, BtnSize::Small, t))
        .on_click(cx.listener(move |ws, _, window, cx| {
            cx.stop_propagation();
            ws.start_a_run(&id, window, cx)
        }))
        .into_any_element()
}

/// "Waits on" and the issues it waits on, each a link to its page.
fn waits_on(
    issue: &IssueHead,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let links = issue.waits_on.iter().map(|on| {
        let selector = format!("issue-waits:{}:{}", issue.id, on.id);
        let id = on.id.clone();
        div()
            .id(SharedString::from(format!(
                "issue-waits-{}-{}",
                issue.id, on.id
            )))
            .debug_selector(move || selector.clone())
            .flex_shrink_0()
            .cursor_pointer()
            .child(ui::num(on.id.clone(), t).underline())
            .on_click(cx.listener(move |ws, _, _, cx| {
                cx.stop_propagation();
                ws.open_issue(&id, cx)
            }))
    });
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .min_w(size::NONE)
        .gap(sp(2.))
        .text_color(t.text_soft)
        .child("Waits on")
        .children(links)
        .into_any_element()
}

pub(crate) fn issue_pr_state(pr: &IssuePr) -> State {
    if pr.state == "merged" {
        State::Met
    } else if pr.state == "closed" {
        State::Idle
    } else if pr.checks == "failed" || pr.review == "changes_requested" {
        State::Failing
    } else if pr.checks == "running" {
        State::Working
    } else if pr.review == "approved" && pr.checks == "passed" {
        State::Met
    } else if pr.state == "draft" {
        State::Idle
    } else {
        State::ReadyToLand
    }
}

pub(crate) fn short_pr_slug(pr: &IssuePr) -> String {
    let short = pr.repo.rsplit('/').next().unwrap_or(&pr.repo);
    format!("{short}#{}", pr.number)
}

fn pr_links(issue: &IssueHead, t: &Theme) -> Option<AnyElement> {
    if issue.prs.is_empty() {
        return None;
    }
    let badges = issue.prs.iter().enumerate().map(|(n, pr)| {
        let selector =
            format!("issue-pr:{}:{}#{}", issue.id, pr.repo, pr.number);
        let url = pr.url.clone();
        div()
            .id(SharedString::from(format!("issue-pr-{}-{n}", issue.id)))
            .debug_selector(move || selector.clone())
            .min_w(size::NONE)
            .cursor_pointer()
            .child(
                ui::issue_run(
                    ui::status_icon(issue_pr_state(pr), t),
                    short_pr_slug(pr),
                )
                .gap(sp(1.5)),
            )
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                if !url.is_empty() {
                    cx.open_url(&url);
                }
            })
    });
    Some(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .min_w(size::NONE)
            .gap(sp(2.5))
            .children(badges)
            .into_any_element(),
    )
}

/// An issue's card: it opens the issue.
pub(crate) fn card(
    ws: &Workspace,
    book: &IssueBook,
    issue: &IssueHead,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let (mut runs, action) = match foot(ws, book, issue) {
        Foot::Runs(runs) => (
            runs.into_iter()
                .map(|run| run_link(ws, issue, run, 2., t, cx))
                .collect(),
            None,
        ),
        Foot::Start => (Vec::new(), Some(start_button(issue, t, cx))),
        Foot::Waits => (vec![waits_on(issue, t, cx)], None),
        Foot::Nothing => (Vec::new(), None),
    };
    runs.extend(pr_links(issue, t));
    let selector = format!("issue-card:{}", issue.id);
    let id = issue.id.clone();
    div()
        .id(SharedString::from(format!("issue-card-{}", issue.id)))
        .debug_selector(move || selector.clone())
        .min_w(size::NONE)
        .cursor_pointer()
        .child(ui::issue_card(
            issue.id.clone(),
            maker(ws, issue, t),
            issue.priority.clone(),
            issue.title.clone(),
            runs,
            action,
            t,
        ))
        .on_click(cx.listener(move |ws, _, _, cx| ws.open_issue(&id, cx)))
        .into_any_element()
}

/// The cards of a column, or the dashed outline of an empty one.
fn cards(
    ws: &Workspace,
    book: &IssueBook,
    column: &str,
    filters: &BTreeSet<String>,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let cards: Vec<AnyElement> = column_issues(book, column, filters)
        .map(|issue| card(ws, book, issue, t, cx))
        .collect();
    if cards.is_empty() {
        vec![ui::empty_column(t).into_any_element()]
    } else {
        cards
    }
}

/// The board: every column side by side, each with its count.
fn board(
    ws: &Workspace,
    book: &IssueBook,
    filters: &BTreeSet<String>,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let columns = book
        .columns
        .iter()
        .map(|column| {
            let count = column_issues(book, &column.id, filters).count();
            let selector = format!("issue-column:{}", column.id);
            ui::board_column(
                column.title.clone(),
                count.to_string(),
                cards(ws, book, &column.id, filters, t, cx),
                t,
            )
            .debug_selector(move || selector.clone())
            .into_any_element()
        })
        .collect();
    div()
        .id("issues-board")
        .flex_1()
        .min_h(size::NONE)
        .overflow_y_scroll()
        .child(ui::board_columns(columns, false))
        .into_any_element()
}

/// The board on a phone: the columns as a row of tabs, each with its
/// count, any filter pills under them, over the cards of the open one.
fn phone_board(
    ws: &Workspace,
    book: &IssueBook,
    column: Option<&str>,
    filters: &BTreeSet<String>,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let open = ws.board_column(book, column, filters);
    // A column opened is brought into view once: on the frame after
    // the row is first laid out, when it was not yet.
    if ws.revealed_column.get() != Some(open) {
        if ui::reveal_tab(&ws.column_tabs, open, ws.rem()) {
            ws.revealed_column.set(Some(open));
        } else {
            let this = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = this.update(cx, |_, cx| cx.notify());
            });
        }
    }
    let tabs = book
        .columns
        .iter()
        .enumerate()
        .map(|(n, column)| {
            let count = column_issues(book, &column.id, filters).count();
            let selector = format!("issue-column:{}", column.id);
            let (to, filters) = (column.id.clone(), filters.clone());
            div()
                .id(("issue-column", n))
                .debug_selector(move || selector.clone())
                .flex_shrink_0()
                .child(ui::tab_with(
                    None,
                    column.title.clone(),
                    Some(
                        ui::badge(count.to_string(), false, t)
                            .into_any_element(),
                    ),
                    n == open,
                    true,
                    t,
                ))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.show_issues(
                        IssuesView::Board,
                        Some(to.clone()),
                        filters.clone(),
                        cx,
                    )
                }))
                .into_any_element()
        })
        .collect();
    let pills = (!book.filters.is_empty()).then(|| {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(sp(1.5))
            .px(sp(4.))
            .py(sp(2.))
            .border_b_1()
            .border_color(t.border)
            .children(filter_pills(
                IssuesView::Board,
                column,
                filters,
                book,
                t,
                cx,
            ))
    });
    let cards = book
        .columns
        .get(open)
        .map(|column| cards(ws, book, &column.id, filters, t, cx))
        .unwrap_or_default();
    div()
        .flex_1()
        .min_h(size::NONE)
        .flex()
        .flex_col()
        // Five columns are more than a phone is wide: the row scrolls
        // sideways, and brings the open one into view once opened.
        .child(ui::phone_tabs_scrolled(
            "issue-columns",
            tabs,
            &ws.column_tabs,
            t,
        ))
        .children(pills)
        .child(
            div()
                .id("issues-board")
                .flex_1()
                .min_h(size::NONE)
                .overflow_y_scroll()
                .child(ui::board_columns(cards, true)),
        )
        .into_any_element()
}

/// What an issue's row says of its runs.
fn row_runs(
    ws: &Workspace,
    book: &IssueBook,
    issue: &IssueHead,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let mut parts: Vec<AnyElement> = match foot(ws, book, issue) {
        Foot::Runs(runs) => runs
            .into_iter()
            .map(|run| run_link(ws, issue, run, 1.5, t, cx))
            .collect(),
        Foot::Start => vec![start_button(issue, t, cx)],
        Foot::Waits => vec![waits_on(issue, t, cx)],
        Foot::Nothing => Vec::new(),
    };
    parts.extend(pr_links(issue, t));
    if parts.is_empty() {
        return div().into_any_element();
    }
    ui::cell_row(parts).gap(sp(3.5)).into_any_element()
}

/// The list: the board's issues one row each, under the row of the
/// column they are in. A column with none has no row.
fn list(
    ws: &Workspace,
    book: &IssueBook,
    filters: &BTreeSet<String>,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    // A table needs room for its five columns.
    let narrow =
        compact || ws.screen_width() < size::THREAD.to_pixels(ws.rem());
    let mut rows: Vec<AnyElement> = Vec::new();
    if !narrow {
        rows.push(
            ui::table_head(
                ["Issue", "Title", "Runs", "Priority", "Created by"]
                    .into_iter()
                    .map(IntoElement::into_any_element)
                    .collect(),
                &[],
                &WEIGHTS,
                t,
            )
            .into_any_element(),
        );
    }
    for column in &book.columns {
        let issues: Vec<&IssueHead> =
            column_issues(book, &column.id, filters).collect();
        if issues.is_empty() {
            continue;
        }
        let selector = format!("issue-group:{}", column.id);
        rows.push(
            ui::table_group_row(
                column.title.clone(),
                Some(issues.len().to_string().into()),
                t,
            )
            .when(narrow, |row| row.px(sp(4.)))
            .debug_selector(move || selector.clone())
            .into_any_element(),
        );
        for issue in issues {
            let selector = format!("issue-row:{}", issue.id);
            let id = issue.id.clone();
            let row = if narrow {
                narrow_row(ws, book, issue, t, cx)
            } else {
                // A cell holds its content at its width: a button and
                // a pill keep their own in a row.
                let kept = |cell: AnyElement| {
                    div().flex().child(cell).into_any_element()
                };
                ui::table_row(
                    vec![
                        ui::num(issue.id.clone(), t).into_any_element(),
                        issue.title.clone().into_any_element(),
                        kept(row_runs(ws, book, issue, t, cx)),
                        kept(priority(issue, t)),
                        maker(ws, issue, t).into_any_element(),
                    ],
                    &[],
                    &WEIGHTS,
                    t,
                )
            };
            rows.push(
                div()
                    .id(SharedString::from(format!("issue-row-{}", issue.id)))
                    .debug_selector(move || selector.clone())
                    .w_full()
                    .cursor_pointer()
                    .hover(|row| row.bg(t.card))
                    .child(row)
                    .on_click(
                        cx.listener(move |ws, _, _, cx| ws.open_issue(&id, cx)),
                    )
                    .into_any_element(),
            );
        }
    }
    div()
        .id("issues-list")
        .flex_1()
        .min_h(size::NONE)
        .overflow_y_scroll()
        .children(rows)
        .into_any_element()
}

/// An issue's priority in a row, when it has one.
fn priority(issue: &IssueHead, t: &Theme) -> AnyElement {
    if issue.priority.is_empty() {
        return div().into_any_element();
    }
    ui::table_pill(issue.priority.clone(), t).into_any_element()
}

/// An issue's row where a table has no room, as its card on the board
/// reads: its id, priority and who made it, then its title, then its
/// runs or the action that starts one.
fn narrow_row(
    ws: &Workspace,
    book: &IssueBook,
    issue: &IssueHead,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(sp(2.))
        .px(sp(4.))
        .py(sp(3.))
        .border_b_1()
        .border_color(t.border)
        .child(
            div()
                .flex()
                .items_center()
                .gap(sp(2.))
                .child(
                    ui::num(issue.id.clone(), t)
                        .flex_1()
                        .min_w(size::NONE)
                        .truncate(),
                )
                .child(priority(issue, t))
                .child(maker(ws, issue, t)),
        )
        .child(
            div()
                .min_w(size::NONE)
                .typeset(Type::ENTRY)
                .text_color(t.text)
                .child(issue.title.clone()),
        )
        .child(
            // Its runs, or the button that starts one, at their own
            // width.
            div()
                .flex()
                .min_w(size::NONE)
                .font_weight(weight::EMPHASIS)
                .child(row_runs(ws, book, issue, t, cx)),
        )
}
