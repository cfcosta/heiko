//! A pull request from a finished run (ADR 0075's look): the draft to
//! check and send, its commits and options in the properties at the
//! side, then the opened pull request.

use gpui::{AnyElement, Context, Div, SharedString, div, prelude::*, rems};
use heiko_agent::tool::RunId;

use crate::{
    pull_request::{Checks, PrState, PullRequest, RepoPullRequest, Review},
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
fn branches_of(repo: &str, head: &str, base: &str, t: &Theme) -> Div {
    let mut parts = Vec::new();
    if !repo.is_empty() {
        parts.push(ui::Phrase::Word(
            ui::name_tag(repo.to_owned(), t).into_any_element(),
        ));
        parts.push(ui::Phrase::Said("\u{b7}".into()));
    }
    parts.push(ui::Phrase::Word(
        ui::name_tag(head.to_owned(), t).into_any_element(),
    ));
    parts.push(ui::Phrase::Said("into".into()));
    parts.push(ui::Phrase::Word(
        ui::name_tag(base.to_owned(), t).into_any_element(),
    ));
    ui::with_sentence(parts, t)
}

fn branches(pr: &PullRequest, t: &Theme) -> Div {
    let show_repo = if !pr.siblings.is_empty() || !pr.local_bookmarks.is_empty()
    {
        pr.repo.as_str()
    } else {
        ""
    };
    branches_of(show_repo, &pr.head, &pr.base, t)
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
fn merge_of(mergeable: bool, base: &str, t: &Theme) -> Div {
    let (state, words) = if mergeable {
        (State::Met, format!("No conflicts with {base}"))
    } else {
        (State::Failing, format!("Conflicts with {base}"))
    };
    div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .gap(sp(2.))
        .child(ui::status_icon(state, t))
        .child(text(words, Type::SMALL, t.text_soft))
}

fn merge(pr: &PullRequest, t: &Theme) -> Div {
    merge_of(pr.mergeable, &pr.base, t)
}

fn create_label(pr: &PullRequest) -> String {
    if matches!(pr.state, PrState::Creating) {
        return "Creating\u{2026}".to_owned();
    }
    match pr.total_prs() {
        0 => "Ship local bookmarks".to_owned(),
        1 => "Create pull request".to_owned(),
        n => format!("Open {n} pull requests"),
    }
}

fn draft_heading(pr: &PullRequest) -> &'static str {
    match pr.total_prs() {
        0 => "Ship local bookmarks",
        1 => "Open a pull request",
        _ => "Open pull requests",
    }
}

fn sibling_draft_card(sibling: &RepoPullRequest, t: &Theme) -> Div {
    div()
        .debug_selector({
            let repo = sibling.repo.clone();
            move || format!("pr-sibling-draft:{repo}")
        })
        .flex()
        .flex_col()
        .gap(sp(3.))
        .px(sp(4.))
        .py(sp(3.5))
        .bg(t.card)
        .border_1()
        .border_color(t.border)
        .rounded(radius::CARD)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(sp(2.5))
                .child(branches_of(
                    &sibling.repo,
                    &sibling.head,
                    &sibling.base,
                    t,
                ))
                .child(merge_of(sibling.mergeable, &sibling.base, t)),
        )
        .child(
            div()
                .typeset(Type::TITLE)
                .font_weight(weight::EMPHASIS)
                .text_color(t.text)
                .child(sibling.title.clone()),
        )
        .children(sibling.commits.iter().map(|commit| {
            commit_row(&commit.title, commit.added, commit.removed, t)
        }))
        .when(!sibling.body.trim().is_empty(), |card| {
            card.child(
                div()
                    .typeset(Type::CODE.leading(1.55))
                    .text_color(t.text_soft)
                    .child(sibling.body.clone()),
            )
        })
}

fn local_bookmarks_card(pr: &PullRequest, t: &Theme) -> Option<Div> {
    if pr.local_bookmarks.is_empty() {
        return None;
    }
    Some(
        div()
            .debug_selector(|| "pr-local-bookmarks".to_owned())
            .flex()
            .flex_col()
            .gap(sp(2.))
            .child(field_label("Local bookmarks (main untouched)", t))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .px(sp(4.))
                    .py(sp(2.))
                    .bg(t.card)
                    .border_1()
                    .border_color(t.border)
                    .rounded(radius::CARD)
                    .children(pr.local_bookmarks.iter().map(|bm| {
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(sp(2.5))
                            .min_h(size::PROP_ROW)
                            .child(ui::name_tag(bm.repo.clone(), t))
                            .child(
                                ui::num(bm.bookmark.clone(), t)
                                    .text_color(t.text_soft),
                            )
                    })),
            ),
    )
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
    let mut left = ui::page_column().gap(sp(6.)).child(head(
        ws,
        run,
        draft_heading(pr),
        pr.tests.as_deref(),
        t,
        cx,
    ));
    if !pr.repo.is_empty() {
        left = left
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
    }
    if !pr.siblings.is_empty() {
        left = left.child(
            div()
                .flex()
                .flex_col()
                .gap(sp(3.))
                .child(field_label("Sibling repositories", t))
                .children(
                    pr.siblings
                        .iter()
                        .map(|sibling| sibling_draft_card(sibling, t)),
                ),
        );
    }
    if let Some(local) = local_bookmarks_card(pr, t) {
        left = left.child(local);
    }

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
    let mut all_commits: Vec<AnyElement> = pr
        .commits
        .iter()
        .map(|commit| {
            commit_row(&commit.title, commit.added, commit.removed, t)
                .into_any_element()
        })
        .collect();
    for sibling in &pr.siblings {
        for commit in &sibling.commits {
            let label = format!("{}: {}", sibling.repo_name, commit.title);
            all_commits.push(
                commit_row(&label, commit.added, commit.removed, t)
                    .into_any_element(),
            );
        }
    }
    let commit_count = all_commits.len();
    let commits = all_commits;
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
                    "Commits \u{b7} {commit_count}"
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
        .children(
            pr.siblings
                .iter()
                .map(|sibling| sibling_draft_card(sibling, t)),
        )
        .children(local_bookmarks_card(pr, t))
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

#[allow(clippy::too_many_arguments)]
fn opened_repo_row(
    repo: &str,
    head_branch: &str,
    base_branch: &str,
    title: &str,
    state: &PrState,
    draft_flag: bool,
    forge: &str,
    t: &Theme,
) -> Div {
    let (icon_state, status_words, number_opt, url_opt) = match state {
        PrState::Opened {
            number,
            url,
            checks,
            review,
            mergeable,
        } => {
            let mut words = Vec::new();
            let icon_state = if !*mergeable {
                words.push(format!("Conflicts with {base_branch}"));
                State::Failing
            } else if *checks == Checks::Failed {
                words.push(format!("Checks failed on {forge}"));
                State::Failing
            } else if *review == Review::ChangesRequested {
                words.push("Changes requested".into());
                State::Failing
            } else if *checks == Checks::Running {
                words.push(format!("Checks running on {forge}"));
                State::Working
            } else {
                match checks {
                    Checks::Passed => {
                        words.push(format!("Checks passed on {forge}"))
                    }
                    Checks::None => words.push("No checks configured".into()),
                    _ => {}
                }
                match review {
                    Review::Approved => words.push("Approved".into()),
                    Review::Pending => words.push("Review pending".into()),
                    _ => {}
                }
                State::Met
            };
            (
                icon_state,
                words.join(" \u{b7} "),
                Some(*number),
                Some(url.clone()),
            )
        }
        PrState::Merging { number, url } => (
            State::Working,
            "Merging\u{2026}".into(),
            Some(*number),
            Some(url.clone()),
        ),
        PrState::Merged { number, url } => (
            State::Met,
            "Merged".into(),
            Some(*number),
            Some(url.clone()),
        ),
        PrState::Closed { number, url } => (
            State::Idle,
            "Closed".into(),
            Some(*number),
            Some(url.clone()),
        ),
        PrState::Failed(err) => (State::Failing, err.clone(), None, None),
        PrState::Draft | PrState::Creating => {
            (State::Working, "Opening\u{2026}".into(), None, None)
        }
    };
    let slug = match number_opt {
        Some(n) => format!("{repo}#{n}"),
        None => repo.to_owned(),
    };
    let selector = format!("opened-pr:{repo}");
    div()
        .debug_selector(move || selector.clone())
        .flex()
        .flex_col()
        .gap(sp(2.5))
        .px(sp(4.))
        .py(sp(3.5))
        .bg(t.card)
        .border_1()
        .border_color(t.border)
        .rounded(radius::CARD)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(sp(2.5))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(sp(2.5))
                        .min_w(rems(0.))
                        .child(
                            div()
                                .min_w(rems(0.))
                                .typeset(Type::TITLE)
                                .font_weight(weight::EMPHASIS)
                                .text_color(t.text)
                                .child(title.to_owned()),
                        )
                        .when(draft_flag, |row| {
                            row.child(ui::pill("Draft", t))
                        }),
                )
                .children(url_opt.map(|url| {
                    let id = SharedString::from(format!("view-pr-{repo}"));
                    div()
                        .id(id)
                        .cursor_pointer()
                        .child(ui::btn(
                            format!("View on {forge}"),
                            BtnKind::Plain,
                            BtnSize::Small,
                            t,
                        ))
                        .on_click(move |_, _, cx| cx.open_url(&url))
                })),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(sp(2.))
                .child(ui::num(slug, t).text_color(t.text_soft))
                .child(branches_of("", head_branch, base_branch, t)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(sp(2.))
                .pt(sp(1.5))
                .border_t_1()
                .border_color(t.border)
                .child(ui::status_icon(icon_state, t))
                .child(text(status_words, Type::SMALL, t.text_soft)),
        )
}

fn opened(
    ws: &Workspace,
    run: &RunId,
    pr: &PullRequest,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let forge = ws.catalog.forge_name().to_owned();
    let heading = if pr.all_merged() {
        if pr.total_prs() > 1 {
            "Pull requests merged"
        } else {
            "Pull request merged"
        }
    } else if pr.total_prs() > 1 {
        "Pull requests opened"
    } else {
        "Pull request opened"
    };
    let rows: Vec<Div> = pr
        .all_states()
        .map(|(repo, _, head_branch, base_branch, title, state)| {
            opened_repo_row(
                repo,
                head_branch,
                base_branch,
                title,
                state,
                pr.draft,
                &forge,
                t,
            )
        })
        .collect();
    let back = run.clone();
    let merge_run = run.clone();
    let run_open = ws.run(run).is_some_and(|view| view.ending.is_none());
    let merging = pr
        .all_states()
        .any(|(_, _, _, _, _, state)| matches!(state, PrState::Merging { .. }));
    let can_merge = run_open && (pr.ready_to_merge() || merging);
    let mut actions: Vec<AnyElement> = Vec::new();
    if can_merge {
        let merge_label = if merging {
            "Merging\u{2026}".to_owned()
        } else if pr.total_prs() > 1 {
            format!("Merge {} pull requests", pr.total_prs())
        } else {
            "Merge pull request".to_owned()
        };
        actions.push(
            div()
                .id("merge-pr")
                .debug_selector(|| "merge-pr".to_owned())
                .when(merging, |el| el.opacity(0.6))
                .child(ui::btn(
                    merge_label,
                    BtnKind::Primary,
                    BtnSize::Medium,
                    t,
                ))
                .when(!merging, |el| {
                    el.on_click(cx.listener(move |ws, _, _, cx| {
                        ws.merge_pull_request(&merge_run, cx)
                    }))
                })
                .into_any_element(),
        );
    } else if pr.total_prs() == 1
        && let Some((_, url)) = pr.state.number_and_url()
    {
        let url = url.to_owned();
        actions.push(
            div()
                .id("view-pr")
                .child(ui::btn(
                    format!("View on {forge}"),
                    BtnKind::Primary,
                    BtnSize::Medium,
                    t,
                ))
                .on_click(move |_, _, cx| cx.open_url(&url))
                .into_any_element(),
        );
    }
    actions.push(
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
            }))
            .into_any_element(),
    );

    let content = div()
        .w_full()
        .when(!compact, |col| col.max_w(rems(42.)))
        .flex()
        .flex_col()
        .gap(sp(5.))
        .child(if compact {
            ui::page_title(heading, true, t)
        } else {
            head(ws, run, heading, pr.tests.as_deref(), t, cx)
        })
        .children(rows)
        .children(local_bookmarks_card(pr, t))
        .when(!pr.all_merged() && !pr.head.is_empty(), |col| {
            col.child(div().typeset(Type::SMALL).leading(1.55).child(prose(
                &if pr.keep_pushing {
                    format!(
                        "New turns and folded forks on this run are pushed \
                         to `{}` and update the pull request set.",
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
        })
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(sp(2.))
                .children(actions),
        );
    if compact {
        return content.into_any_element();
    }
    div()
        .id("pr-opened-page")
        .flex_1()
        .min_h(rems(0.))
        .flex()
        .justify_center()
        .items_start()
        .px(sp(6.))
        .pt(sp(8.))
        .overflow_y_scroll()
        .child(content)
        .into_any_element()
}
