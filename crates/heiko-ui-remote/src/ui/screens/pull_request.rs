//! A pull request from a finished run (ADR 0075's look): the draft to
//! check and send, its commits and options in the properties at the
//! side, then the opened pull request.

use gpui::{AnyElement, Context, Div, SharedString, div, prelude::*, rems};
use heiko_agent::tool::RunId;

use crate::{
    pull_request::{Checks, PrState, PullRequest},
    route::Route,
    theme::{Design as _, Theme, Type, radius, size, sp, weight},
    ui::{
        self,
        BtnKind,
        BtnSize,
        State,
        components::{checkbox, phone_bar, phone_body},
        prose,
        text,
    },
    workspace::Workspace,
};

pub fn render(
    ws: &Workspace,
    run: &RunId,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let pr = ws.pull_request(run);
    let body = match pr {
        None => div()
            .flex_1()
            .flex()
            .justify_center()
            .items_center()
            .gap(sp(2.))
            .pt(sp(20.))
            .text_color(t.text_soft)
            .child(ui::status_icon(State::Working, t))
            .child("Writing the pull request from the run")
            .into_any_element(),
        Some(pr) if pr.is_open() => opened(ws, run, pr, compact, t, cx),
        Some(pr) if compact => phone_draft(run, pr, t, cx),
        Some(pr) => draft(ws, run, pr, t, cx),
    };
    if compact {
        let body = if pr.is_some_and(|pr| !pr.is_open()) {
            // The draft lays out its own column, with the button at the
            // bottom.
            body
        } else {
            phone_body("pr-body").child(body).into_any_element()
        };
        return div()
            .size_full()
            .flex()
            .flex_col()
            .child(phone_bar(ws, "Pull request", t, cx))
            .child(body)
            .into_any_element();
    }
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(body)
        .into_any_element()
}

/// The screen's head: its title, and under it the run it comes from,
/// which goes back to it, its turns and its tests.
fn head(
    ws: &Workspace,
    run: &RunId,
    heading: &'static str,
    tests: Option<&str>,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    let back = run.clone();
    let from = ws.run(run).map(|view| {
        let turns = match view.turn {
            1 => "1 turn".to_owned(),
            n => format!("{n} turns"),
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(sp(2.))
            .typeset(Type::SMALL)
            .text_color(t.dim)
            .child(
                div()
                    .id("pr-run")
                    .cursor_pointer()
                    .child(ui::name_tag(view.title.clone(), t))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.navigate(Route::Run(back.clone()), cx)
                    })),
            )
            .child(ui::num(turns, t))
            .children(tests.map(|tests| ui::num(tests.to_owned(), t)))
    });
    div()
        .flex()
        .flex_col()
        .gap(sp(2.5))
        .child(ui::page_title(heading, false, t))
        .children(from)
}

/// A branch, as the words of a sentence: the head into its base.
fn branches(pr: &PullRequest, t: &Theme) -> Div {
    ui::with_sentence(
        [
            ui::Phrase::Word(ui::name_tag(pr.head.clone(), t).into_any_element()),
            ui::Phrase::Said("into".into()),
            ui::Phrase::Word(ui::name_tag(pr.base.clone(), t).into_any_element()),
        ],
        t,
    )
}

/// A field's name, over it.
fn field_label(name: &'static str, t: &Theme) -> Div {
    ui::sub_heading(name, t)
}

/// A commit over a line: its title and line counts.
fn commit_row(title: &str, added: u32, removed: u32, t: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(sp(2.5))
        .min_h(size::PROP_ROW)
        .py(sp(1.5))
        .border_b_1()
        .border_color(t.border)
        .child(
            div()
                .flex_1()
                .min_w(rems(0.))
                .text_color(t.text)
                .child(title.to_owned()),
        )
        .child(ui::change_counts(added as usize, removed as usize, t))
}

/// Whether the head merges into `base`: its icon and words.
fn merge(pr: &PullRequest, t: &Theme) -> Div {
    let (state, words) = if pr.mergeable {
        (State::Met, format!("No conflicts with {}", pr.base))
    } else {
        (State::Failing, format!("Conflicts with {}", pr.base))
    };
    div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .gap(sp(2.))
        .child(ui::status_icon(state, t))
        .child(text(words, Type::SMALL, t.text_soft))
}

fn create_label(pr: &PullRequest) -> &'static str {
    match pr.state {
        PrState::Creating => "Creating",
        _ => "Create pull request",
    }
}

/// Why creating it failed, if it did.
fn failure(pr: &PullRequest) -> Option<String> {
    match &pr.state {
        PrState::Failed(error) => Some(error.clone()),
        _ => None,
    }
}

fn draft(
    ws: &Workspace,
    run: &RunId,
    pr: &PullRequest,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let left = ui::page_column()
        .gap(sp(6.))
        .child(head(
            ws,
            run,
            "Open a pull request",
            pr.tests.as_deref(),
            t,
            cx,
        ))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(sp(3.))
                .child(branches(pr, t))
                .child(merge(pr, t)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(sp(2.))
                .child(field_label("Title", t))
                .child(
                    ui::search_box(ws.pr_title.clone(), t)
                        .w_full()
                        .h(size::BUTTON_TOUCH)
                        .typeset(Type::TITLE),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(sp(2.))
                .child(field_label("Description, written from the run", t))
                .child(
                    div()
                        .id("pr-description")
                        .min_h(rems(13.75))
                        .overflow_y_scroll()
                        .px(sp(4.))
                        .py(sp(3.5))
                        .bg(t.card)
                        .border_1()
                        .border_color(t.border)
                        .rounded(radius::CARD)
                        .typeset(Type::CODE.leading(1.6))
                        .text_color(t.text_soft)
                        .child(pr.body.clone()),
                ),
        );

    let options = [
        (true, pr.draft, "Open as a draft"),
        (
            false,
            pr.keep_pushing,
            "Keep pushing new turns to this branch",
        ),
    ]
    .into_iter()
    .map(|(is_draft, checked, words)| {
        let run = run.clone();
        div()
            .id(if is_draft {
                "pr-draft"
            } else {
                "pr-keep-pushing"
            })
            .flex()
            .items_center()
            .gap(sp(2.5))
            .min_h(size::PROP_ROW)
            .cursor_pointer()
            .text_color(t.text)
            .child(checkbox(checked, false, t))
            .child(words)
            .on_click(cx.listener(move |ws, _, _, cx| {
                ws.toggle_pr_option(&run, is_draft, cx)
            }))
            .into_any_element()
    })
    .collect();
    let create = run.clone();
    let commits = pr
        .commits
        .iter()
        .map(|commit| {
            commit_row(&commit.title, commit.added, commit.removed, t)
                .into_any_element()
        })
        .collect();
    let send = div()
        .flex()
        .flex_col()
        .gap(sp(3.))
        .children(failure(pr).map(|error| ui::error_line(error, t)))
        .child(
            div()
                .id("create-pr")
                .flex()
                .flex_col()
                .child(
                    ui::btn(
                        create_label(pr),
                        BtnKind::Primary,
                        BtnSize::Medium,
                        t,
                    )
                    .justify_center(),
                )
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.create_pull_request(&create, cx)
                })),
        );
    let right = ui::prop_panel(
        vec![
            ui::prop_group(
                Some(SharedString::from(format!(
                    "Commits \u{b7} {}",
                    pr.commits.len()
                ))),
                commits,
                t,
            )
            .into_any_element(),
            ui::prop_group(Some("Options".into()), options, t)
                .into_any_element(),
            ui::prop_group(
                Some("Reviewers".into()),
                vec![
                    ui::search_box(ws.reviewers.clone(), t)
                        .w_full()
                        .into_any_element(),
                ],
                t,
            )
            .into_any_element(),
            send.into_any_element(),
        ],
        t,
    );
    div()
        .flex_1()
        .min_h(rems(0.))
        .flex()
        .child(
            div()
                .id("pr-draft-page")
                .flex_1()
                .min_w(rems(0.))
                .overflow_y_scroll()
                .child(left),
        )
        .child(right)
        .into_any_element()
}

fn phone_draft(
    run: &RunId,
    pr: &PullRequest,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let toggle = run.clone();
    let create = run.clone();
    phone_body("pr-body")
        .child(
            div()
                .flex()
                .flex_col()
                .gap(sp(1.5))
                .child(ui::page_title(pr.title.clone(), true, t))
                .child(branches(pr, t)),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(sp(2.))
                .child(merge(pr, t))
                .children(
                    pr.tests
                        .as_ref()
                        .filter(|_| pr.mergeable)
                        .map(|tests| ui::num(tests.clone(), t)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .child(
                    ui::cell_row(vec![
                        field_label("Commits", t).into_any_element(),
                        ui::badge(pr.commits.len().to_string(), false, t)
                            .into_any_element(),
                    ])
                    .pb(sp(1.5)),
                )
                .children(pr.commits.iter().map(|commit| {
                    commit_row(&commit.title, commit.added, commit.removed, t)
                })),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(sp(2.))
                .child(field_label("Description", t))
                .child(
                    div()
                        .px(sp(3.5))
                        .py(sp(3.))
                        .bg(t.card)
                        .border_1()
                        .border_color(t.border)
                        .rounded(radius::CARD)
                        .typeset(Type::SMALL)
                        .leading(1.55)
                        .child(prose(&pr.short_body(), t.text_soft, t)),
                ),
        )
        .child(
            div()
                .id("phone-pr-draft")
                .flex()
                .items_center()
                .gap(sp(3.))
                .min_h(size::BUTTON_TOUCH)
                .cursor_pointer()
                .text_color(t.text)
                .child(checkbox(pr.draft, true, t))
                .child("Open as a draft")
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.toggle_pr_option(&toggle, true, cx)
                })),
        )
        .child(div().flex_1())
        .children(failure(pr).map(|error| ui::error_line(error, t)))
        .child(
            div()
                .id("phone-create-pr")
                .flex()
                .flex_col()
                .child(
                    ui::btn(
                        create_label(pr),
                        BtnKind::Primary,
                        BtnSize::Touch,
                        t,
                    )
                    .justify_center(),
                )
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.create_pull_request(&create, cx)
                })),
        )
        .into_any_element()
}

fn opened(
    ws: &Workspace,
    run: &RunId,
    pr: &PullRequest,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let PrState::Opened {
        number,
        url,
        checks,
        ..
    } = &pr.state
    else {
        return div().into_any_element();
    };
    let forge = ws.catalog.forge_name().to_owned();
    let (state, checks_text) = match checks {
        Checks::Running => {
            (State::Working, format!("Checks on {forge}"))
        }
        Checks::Passed => (State::Met, format!("Checks on {forge}")),
        Checks::Failed => (State::Failing, format!("Checks on {forge}")),
        Checks::None => {
            (State::Idle, "No checks run on this repository".to_owned())
        }
    };
    let url = url.clone();
    let back = run.clone();
    let content = div()
        .w_full()
        .when(!compact, |col| col.max_w(rems(42.)))
        .flex()
        .flex_col()
        .gap(sp(5.))
        .child(if compact {
            ui::page_title("Pull request opened", true, t)
        } else {
            head(ws, run, "Pull request opened", pr.tests.as_deref(), t, cx)
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(sp(2.5))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(sp(3.))
                        .child(
                            div()
                                .min_w(rems(0.))
                                .typeset(Type::HEADING)
                                .font_weight(weight::EMPHASIS)
                                .text_color(t.text)
                                .child(pr.title.clone()),
                        )
                        .when(pr.draft, |row| row.child(ui::pill("Draft", t))),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(sp(2.))
                        .child(
                            ui::num(format!("{}#{number}", pr.repo), t)
                                .text_color(t.text_soft),
                        )
                        .child(branches(pr, t)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(sp(2.))
                        .min_h(size::PROP_ROW)
                        .border_y_1()
                        .border_color(t.border)
                        .child(ui::status_icon(state, t))
                        .child(text(checks_text, Type::SMALL, t.text_soft)),
                ),
        )
        .child(div().typeset(Type::SMALL).leading(1.55).child(prose(
            &if pr.keep_pushing {
                format!(
                    "New turns on this run are pushed to `{}` and update \
                         the pull request.",
                    pr.head
                )
            } else {
                format!(
                    "`{}` stays as it is: later turns on this run are \
                         not pushed.",
                    pr.head
                )
            },
            t.dim,
            t,
        )))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(sp(2.))
                .child(
                    div()
                        .id("view-pr")
                        .child(ui::btn(
                            format!("View on {forge}"),
                            BtnKind::Primary,
                            BtnSize::Medium,
                            t,
                        ))
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
                .child(
                    div()
                        .id("back-to-run")
                        .child(ui::btn(
                            "Back to the run",
                            BtnKind::Ghost,
                            BtnSize::Medium,
                            t,
                        ))
                        .on_click(cx.listener(move |ws, _, _, cx| {
                            ws.navigate(Route::Run(back.clone()), cx)
                        })),
                ),
        );
    if compact {
        return content.into_any_element();
    }
    div()
        .flex_1()
        .min_h(rems(0.))
        .flex()
        .justify_center()
        .items_start()
        .px(sp(6.))
        .pt(sp(8.))
        .child(content)
        .into_any_element()
}
