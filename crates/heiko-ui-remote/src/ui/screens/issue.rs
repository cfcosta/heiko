//! An issue's page (ADR 0075): its id, title and description, then its
//! runs as tabs over the open one's chat, and its properties beside
//! them. An issue with no run shows the new run's composer under its
//! head. A move of the issue that waits for the person is a card with
//! its two answers.

use gpui::{AnyElement, Context, Div, SharedString, div, prelude::*};
use heiko_ui_plugin::points::{
    IssueBook,
    IssueHead,
    IssueMaker,
    ProposedMove,
};

use crate::{
    route::Route,
    theme::{Design as _, Theme, Type, size, sp, weight},
    ui::{self, BtnKind, BtnSize, Hang},
    view::RunView,
    workspace::{Workspace, issues::created_label},
};

/// An issue's id, title and description (`.name`, `.title`, `.desc`).
/// A phone shows the title alone. An issue its run has not titled yet
/// says so in its title's place.
fn title(head: &IssueHead, compact: bool, t: &Theme) -> Div {
    let selector = format!("issue-head:{}", head.id);
    let shown = head.title.clone();
    let block = ui::title_block(
        (!compact).then(|| head.id.clone().into()),
        shown.clone(),
        (!compact && !head.description.is_empty())
            .then(|| head.description.clone().into()),
        compact,
        t,
    );
    heiko_ui_kit::probe::attach(
        div().child(block),
        format!("issue-title:{}", head.id),
        "issue-title",
        shown,
    )
    .debug_selector(move || selector.clone())
}

/// The runs of an issue as tabs, the open one lit: each its status icon
/// and its name, opening it.
fn tabs(
    ws: &Workspace,
    head: &IssueHead,
    open: &RunView,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    let project = ws.project_of(open).clone();
    let tabs = ws
        .issue_runs(&project, &head.id, &head.runs)
        .into_iter()
        .map(|run| {
            let selector = format!("issue-tab:{}", run.id);
            let route = Route::Run(run.id.clone());
            div()
                .id(SharedString::from(format!("issue-tab-{}", run.id)))
                .debug_selector(move || selector.clone())
                .min_w(size::NONE)
                .child(ui::tab_with(
                    Some(
                        ui::status_icon(ws.run_state(run), t)
                            .into_any_element(),
                    ),
                    run.title.clone(),
                    None,
                    run.id == open.id,
                    compact,
                    t,
                ))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.navigate(route.clone(), cx)
                }))
                .into_any_element()
        })
        .collect();
    ui::run_tabs(tabs, t)
}

/// The head of a run's page: its issue's, with the issue's runs as
/// tabs, when a plugin keeps the issue; else none, and the run draws
/// its own.
pub fn run_head(
    ws: &Workspace,
    run: &RunView,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<Div> {
    let (_, book) = ws.book_of_run(run)?;
    let head = book.issue(run.issue.as_deref()?)?;
    Some(
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(sp(if compact { 4. } else { 5. }))
            .child(title(head, compact, t))
            .child(tabs(ws, head, run, compact, t, cx)),
    )
}

fn row(
    name: impl Into<SharedString>,
    value: impl IntoElement,
    t: &Theme,
) -> AnyElement {
    ui::prop_row(name, value, t).into_any_element()
}

/// What the panel says of an issue first: its column, its priority,
/// who made it, and the run it was made in when an agent made it, else
/// when.
pub fn standing(
    ws: &Workspace,
    book: &IssueBook,
    head: &IssueHead,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let column = book
        .columns
        .iter()
        .find(|column| column.id == head.column)
        .map_or_else(|| head.column.clone(), |column| column.title.clone());
    let mut rows = Vec::new();
    if !column.is_empty() {
        rows.push(row("Column", ui::pill(column, t), t));
    }
    if !head.priority.is_empty() {
        rows.push(row("Priority", ui::mono_pill(head.priority.clone(), t), t));
    }
    let by = div().flex().items_center().min_w(size::NONE).gap(sp(1.75));
    rows.push(row(
        "Created by",
        match head.maker {
            IssueMaker::Person => {
                let letter = ws.catalog.person_initial();
                let selector = format!("issue-made-by:{letter}");
                by.child(
                    ui::avatar(letter, t)
                        .debug_selector(move || selector.clone()),
                )
                .child("You")
            }
            IssueMaker::Agent => by
                .child(ui::maker_mark(ui::Maker::Agent, t))
                .child("The agent"),
        },
        t,
    ));
    let made_in = head
        .made_in
        .as_ref()
        .filter(|_| head.maker == IssueMaker::Agent)
        .and_then(|id| ws.run(id));
    match (made_in, head.created) {
        (Some(run), _) => {
            let selector = format!("issue-made-in:{}", run.id);
            let route = Route::Run(run.id.clone());
            rows.push(row(
                "Created in",
                div()
                    .id("issue-made-in")
                    .debug_selector(move || selector.clone())
                    .flex()
                    .items_center()
                    .min_w(size::NONE)
                    .gap(sp(2.))
                    .cursor_pointer()
                    .child(ui::status_icon(ws.run_state(run), t))
                    .child(
                        div()
                            .min_w(size::NONE)
                            .truncate()
                            .child(run.title.clone()),
                    )
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.navigate(route.clone(), cx)
                    })),
                t,
            ));
        }
        (None, Some(created)) => rows.push(row(
            "Created",
            created_label(created, ws.now_secs()),
            t,
        )),
        (None, None) => {}
    }
    ui::prop_group(None, rows, t).into_any_element()
}

/// The issues `head` blocks, each a link to its page: its id in a tag
/// and its title. None when it blocks nothing.
fn blocks(
    head: &IssueHead,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<AnyElement> {
    if head.blocks.is_empty() {
        return None;
    }
    let rows = head
        .blocks
        .iter()
        .map(|blocked| {
            let selector = format!("issue-blocks:{}", blocked.id);
            let id = blocked.id.clone();
            div()
                .id(SharedString::from(format!("issue-blocks-{}", blocked.id)))
                .debug_selector(move || selector.clone())
                .flex()
                .items_center()
                .gap(sp(2.))
                .min_h(size::REPO_ROW)
                .font_weight(weight::EMPHASIS)
                .text_color(t.text)
                .cursor_pointer()
                .child(ui::name_tag(blocked.id.clone(), t))
                .child(
                    div()
                        .flex_1()
                        .min_w(size::NONE)
                        .child(blocked.title.clone()),
                )
                .on_click(
                    cx.listener(move |ws, _, _, cx| ws.open_issue(&id, cx)),
                )
                .into_any_element()
        })
        .collect();
    Some(ui::prop_group(Some("Blocks".into()), rows, t).into_any_element())
}

fn pr_standing_word(pr: &heiko_ui_plugin::points::IssuePr) -> &'static str {
    if pr.state == "merged" {
        "Merged"
    } else if pr.state == "closed" {
        "Closed"
    } else if pr.checks == "failed" {
        "Checks failed"
    } else if pr.review == "changes_requested" {
        "Changes requested"
    } else if pr.checks == "running" {
        "Checks running"
    } else if pr.review == "approved" {
        "Approved"
    } else if pr.state == "draft" {
        "Draft"
    } else {
        "Open"
    }
}

/// Multi-repo pull requests tracked on `head` (ADR 0077).
pub fn pull_requests(head: &IssueHead, t: &Theme) -> Option<AnyElement> {
    if head.prs.is_empty() {
        return None;
    }
    let rows = head
        .prs
        .iter()
        .enumerate()
        .map(|(n, pr)| {
            let selector =
                format!("issue-pr-row:{}:{}#{}", head.id, pr.repo, pr.number);
            let url = pr.url.clone();
            div()
                .id(SharedString::from(format!(
                    "issue-pr-row-{}-{n}",
                    head.id
                )))
                .debug_selector(move || selector.clone())
                .flex()
                .items_center()
                .gap(sp(2.))
                .min_h(size::REPO_ROW)
                .cursor_pointer()
                .child(ui::status_icon(super::issues::issue_pr_state(pr), t))
                .child(
                    div()
                        .flex_1()
                        .min_w(size::NONE)
                        .truncate()
                        .font_weight(weight::EMPHASIS)
                        .text_color(t.text)
                        .child(super::issues::short_pr_slug(pr)),
                )
                .child(ui::pill(pr_standing_word(pr), t))
                .on_click(move |_, _, cx| {
                    if !url.is_empty() {
                        cx.open_url(&url);
                    }
                })
                .into_any_element()
        })
        .collect();
    Some(
        ui::prop_group(Some("Pull requests".into()), rows, t).into_any_element(),
    )
}

/// External GitHub issues (`owner/repo#N`) linked onto `head` (ADR 0077).
pub fn github_issues(
    ws: &Workspace,
    book: &IssueBook,
    head: &IssueHead,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<AnyElement> {
    let can_link = book.link_github.is_some() && !ws.draws_remote_views();
    if head.github_issues.is_empty() && !can_link {
        return None;
    }
    let mut rows: Vec<AnyElement> = head
        .github_issues
        .iter()
        .enumerate()
        .map(|(n, gh)| {
            let selector = format!(
                "github-issue:{}:{}#{}",
                head.id, gh.repo, gh.number
            );
            let url = gh.url.clone();
            let slug = format!("{}#{}", gh.repo, gh.number);
            let unlink = book.link_github.is_some().then(|| {
                let (issue_id, repo, num) =
                    (head.id.clone(), gh.repo.clone(), gh.number);
                let unlink_sel =
                    format!("unlink-github:{}:{repo}#{num}", head.id);
                div()
                    .id(SharedString::from(format!(
                        "unlink-gh-{}-{n}",
                        head.id
                    )))
                    .debug_selector(move || unlink_sel.clone())
                    .flex_shrink_0()
                    .cursor_pointer()
                    .child(ui::btn("Unlink", BtnKind::Ghost, BtnSize::Small, t))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        cx.stop_propagation();
                        ws.unlink_github_issue(&issue_id, &repo, num, cx)
                    }))
            });
            div()
                .id(SharedString::from(format!("gh-issue-{}-{n}", head.id)))
                .debug_selector(move || selector.clone())
                .flex()
                .flex_col()
                .gap(sp(1.))
                .py(sp(0.5))
                .when(!url.is_empty(), |el| el.cursor_pointer())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(sp(2.))
                        .min_h(size::REPO_ROW)
                        .child(ui::name_tag(slug, t))
                        .children(unlink),
                )
                .when(!gh.title.trim().is_empty(), |el| {
                    el.child(
                        div()
                            .w_full()
                            .min_w(size::NONE)
                            .truncate()
                            .typeset(Type::SMALL)
                            .text_color(t.text_soft)
                            .child(gh.title.clone()),
                    )
                })
                .on_click(move |_, _, cx| {
                    if !url.is_empty() {
                        cx.open_url(&url);
                    }
                })
                .into_any_element()
        })
        .collect();
    if can_link {
        let issue_id = head.id.clone();
        let selector = format!("link-github:{}", head.id);
        rows.push(
            div()
                .flex()
                .items_center()
                .gap(sp(2.))
                .pt(sp(1.))
                .child(
                    ui::search_box(ws.github_issue_ref.clone(), t)
                        .flex_1()
                        .min_w(size::NONE),
                )
                .child(
                    div()
                        .id("link-github-issue")
                        .debug_selector(move || selector.clone())
                        .flex_shrink_0()
                        .cursor_pointer()
                        .child(ui::btn(
                            "Link",
                            BtnKind::Plain,
                            BtnSize::Small,
                            t,
                        ))
                        .on_click(cx.listener(move |ws, _, _, cx| {
                            ws.link_github_issue(&issue_id, cx)
                        })),
                )
                .into_any_element(),
        );
    }
    Some(
        ui::prop_group(Some("GitHub issues".into()), rows, t).into_any_element(),
    )
}

/// A move of an issue that waits for the person (`.endc`): what the
/// run says happened, the answer that moves the issue and the one that
/// leaves it where it is.
pub fn move_card(
    plugin: &'static str,
    proposed: &ProposedMove,
    hang: Hang,
    size: BtnSize,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    let answer = |which: &'static str,
                  answer: &heiko_ui_plugin::points::MoveAnswer,
                  kind: BtnKind,
                  cx: &mut Context<Workspace>| {
        let selector = format!("move-{which}:{}", proposed.id);
        let carried = answer.clone();
        div()
            .id(SharedString::from(format!("move-{which}-{}", proposed.id)))
            .debug_selector(move || selector.clone())
            .child(ui::btn(answer.label.clone(), kind, size, t))
            .on_click(cx.listener(move |ws, _, _, cx| {
                ws.answer_move(plugin, &carried, cx)
            }))
            .into_any_element()
    };
    let line = if proposed.title.is_empty() {
        proposed.line.clone()
    } else {
        proposed.title.clone()
    };
    let selector = format!("move:{}", proposed.id);
    ui::end_card(
        line,
        vec![
            answer("confirm", &proposed.confirm, BtnKind::Primary, cx),
            answer("refuse", &proposed.refuse, BtnKind::Plain, cx),
        ],
        Vec::new(),
        false,
        hang,
        t,
    )
    .debug_selector(move || selector.clone())
}

/// The moves of `run`'s issue that wait for the person, at the end of
/// its chat.
pub fn move_cards(
    ws: &Workspace,
    run: &RunView,
    hang: Hang,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<Div> {
    ws.moves_at(run)
        .into_iter()
        .map(|(plugin, proposed)| {
            move_card(plugin, &proposed, hang, hang.button(), t, cx)
        })
        .collect()
}

/// What a proposed move is about, as the inbox shows it beside its
/// item: the issue's card, over the move's card with its two answers.
/// None for a move the book does not hold, or to where the issue is.
pub fn move_detail(
    ws: &Workspace,
    id: &str,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<Div> {
    let (plugin, book) = ws.issue_book()?;
    let proposed = book.moves.iter().find(|proposed| proposed.id == id)?;
    let head = book
        .issue(&proposed.issue)
        .filter(|head| head.column != proposed.to)?;
    Some(
        div()
            .flex()
            .flex_col()
            .gap(sp(5.))
            .child(
                div()
                    .w_full()
                    .max_w(size::MOVE_CARD)
                    .child(super::issues::card(ws, &book, head, t, cx)),
            )
            .child(
                move_card(plugin, proposed, Hang::Flush, touch(compact), t, cx)
                    .mt(sp(2.)),
            ),
    )
}

/// The page of an issue with no run: its head, then the new run's
/// composer with the issue named in its sentence, and its properties
/// beside them, or under them where there is no room beside.
pub fn empty_page(
    ws: &Workspace,
    issue: &str,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let book = ws.issue_book();
    let Some((plugin, book, head)) = book.as_ref().and_then(|(plugin, book)| {
        Some((*plugin, book, book.issue(issue)?))
    }) else {
        return ui::screen(
            "issue",
            compact,
            ui::empty("This issue is not here.", t),
        )
        .into_any_element();
    };
    // Moves of an issue no run works on wait here.
    let moves: Vec<Div> = book
        .moves_of(&head.id)
        .filter(|proposed| proposed.to != head.column)
        .map(|proposed| {
            move_card(plugin, proposed, Hang::Flush, touch(compact), t, cx)
        })
        .collect();
    let column = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(sp(5.))
        .pb(sp(if compact { 4. } else { 7. }))
        .child(title(head, compact, t))
        .child(ws.new_run_composer(Some(head), t, cx))
        .children(moves);
    let mut groups = vec![standing(ws, book, head, t, cx)];
    groups.extend(pull_requests(head, t));
    groups.extend(github_issues(ws, book, head, t, cx));
    groups.extend(blocks(head, t, cx));
    let beside = !compact && ws.wide();
    let panel = ui::prop_panel(groups, t)
        .when(beside, |panel| panel.flex_none().w(size::PROPS))
        .when(!beside, |panel| {
            panel
                .flex_none()
                .max_w_full()
                .border_l_0()
                .border_t_1()
                .border_color(t.border)
        });
    let thread = ui::thread_row(column, compact)
        .pt(sp(if compact { 4. } else { 7. }));
    if beside {
        return div()
            .flex_1()
            .min_h(size::NONE)
            .flex()
            .child(
                div()
                    .id("issue")
                    .flex_1()
                    .min_w(size::NONE)
                    .overflow_y_scroll()
                    .child(thread),
            )
            .child(
                div()
                    .id("issue-panel")
                    .flex_shrink_0()
                    .overflow_y_scroll()
                    .border_l_1()
                    .border_color(t.border)
                    .child(panel.border_l_0()),
            )
            .into_any_element();
    }
    div()
        .id("issue")
        .flex_1()
        .min_h(size::NONE)
        .overflow_y_scroll()
        .child(thread)
        .child(panel)
        .into_any_element()
}

/// A card's buttons on a page that is no feed: a phone's for a finger.
pub fn touch(compact: bool) -> BtnSize {
    if compact { BtnSize::Touch } else { BtnSize::Medium }
}
