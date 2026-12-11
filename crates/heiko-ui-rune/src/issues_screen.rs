//! Issues board/list and Issue detail screens.

use std::collections::HashMap;

use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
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
use heiko_ui_plugin::{
    ProjectId,
    points::{self, AtProject, IssueHead, ProposedMove},
};
use heiko_ui_state::{
    plugins::Origin,
    route::{IssuesView, Route},
    workspace::WorkspaceEvent,
};
use rune::{Color, Cursor, El, ScrollSpec, col, hairline, row, text};

use crate::{
    plugins::{contributions_by, dispatch_plugin_action},
    screens::page_shell,
    state::{RuneShellState, ShellAction, ShellLayout, ShellRoute},
};

pub(crate) fn issues_screen(
    s: &RuneShellState,
    view: IssuesView,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let title = match view {
        IssuesView::Board | IssuesView::List | IssuesView::Page(_) => "Issues",
    };

    let is_list = matches!(view, IssuesView::List);
    let is_board = !is_list;

    let view_bar = row()
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .gap(sp(1.5))
        .child(view_toggle_btn(
            "issues-view-board",
            "Board",
            is_board,
            IssuesView::Board,
            t,
        ))
        .child(view_toggle_btn(
            "issues-view-list",
            "List",
            is_list,
            IssuesView::List,
            t,
        ));

    let mut body = col().w_full().min_w(0.0).gap(sp(3.5)).child(view_bar);

    if let Some(proj_id) = s.selected_project.clone() {
        let at = AtProject {
            project: proj_id.clone().into(),
        };
        let books = contributions_by(s, points::ISSUES, &at);
        if books.is_empty() {
            body = body.child(
                text("No issues in this project.")
                    .font(text_style(Type::BODY))
                    .color(t.muted),
            );
        } else {
            for (plugin, book) in books {
                if !book.moves.is_empty() {
                    let mut moves_col = col().w_full().min_w(0.0).gap(sp(2.0));
                    for proposed in &book.moves {
                        moves_col = moves_col.child(proposed_move_card(
                            plugin, &proj_id, proposed, t,
                        ));
                    }
                    body = body.child(moves_col);
                }

                let col_titles: HashMap<&str, &str> = book
                    .columns
                    .iter()
                    .map(|c| {
                        let label = if c.title.is_empty() {
                            c.id.as_str()
                        } else {
                            c.title.as_str()
                        };
                        (c.id.as_str(), label)
                    })
                    .collect();

                if book.issues.is_empty() {
                    body = body.child(
                        text("No issues in this project.")
                            .font(text_style(Type::BODY))
                            .color(t.muted),
                    );
                    continue;
                }

                match view {
                    IssuesView::List => {
                        let mut list = col().w_full().min_w(0.0).gap(sp(2.0));
                        for issue in &book.issues {
                            let col_label = col_titles
                                .get(issue.column.as_str())
                                .copied()
                                .unwrap_or(issue.column.as_str());
                            list = list.child(issue_list_row(
                                issue,
                                Some(col_label),
                                t,
                            ));
                        }
                        body = body.child(list);
                    }
                    IssuesView::Board | IssuesView::Page(_) => {
                        if book.columns.is_empty() {
                            let mut list =
                                col().w_full().min_w(0.0).gap(sp(2.0));
                            for issue in &book.issues {
                                list =
                                    list.child(issue_list_row(issue, None, t));
                            }
                            body = body.child(list);
                        } else if layout.is_phone() {
                            let mut board =
                                col().w_full().min_w(0.0).gap(sp(3.5));
                            for column in &book.columns {
                                let col_label = if column.title.is_empty() {
                                    column.id.as_str()
                                } else {
                                    column.title.as_str()
                                };
                                let col_issues: Vec<&IssueHead> =
                                    book.in_column(&column.id).collect();
                                board = board.child(board_column_section(
                                    col_label,
                                    &col_issues,
                                    t,
                                ));
                            }
                            let ungrouped: Vec<&IssueHead> = book
                                .issues
                                .iter()
                                .filter(|i| {
                                    !col_titles.contains_key(i.column.as_str())
                                })
                                .collect();
                            if !ungrouped.is_empty() {
                                board = board.child(board_column_section(
                                    "Other", &ungrouped, t,
                                ));
                            }
                            body = body.child(board);
                        } else {
                            let mut board = row()
                                .key("issues-kanban-board")
                                .w_full()
                                .min_w(0.0)
                                .flex_wrap()
                                .gap(sp(3.0))
                                .items_stretch();
                            for column in &book.columns {
                                let col_label = if column.title.is_empty() {
                                    column.id.as_str()
                                } else {
                                    column.title.as_str()
                                };
                                let col_issues: Vec<&IssueHead> =
                                    book.in_column(&column.id).collect();
                                board = board.child(
                                    board_column_section(
                                        col_label,
                                        &col_issues,
                                        t,
                                    )
                                    .grow(1.0)
                                    .min_w(210.0)
                                    .padding(sp(3.0))
                                    .radius(radius::LARGE)
                                    .fill(t.well)
                                    .border(size::LINE, t.hairline),
                                );
                            }
                            let ungrouped: Vec<&IssueHead> = book
                                .issues
                                .iter()
                                .filter(|i| {
                                    !col_titles.contains_key(i.column.as_str())
                                })
                                .collect();
                            if !ungrouped.is_empty() {
                                board = board.child(
                                    board_column_section(
                                        "Other", &ungrouped, t,
                                    )
                                    .grow(1.0)
                                    .min_w(210.0)
                                    .padding(sp(3.0))
                                    .radius(radius::LARGE)
                                    .fill(t.well)
                                    .border(size::LINE, t.hairline),
                                );
                            }
                            body = body.child(board);
                        }
                    }
                }
            }
        }
    }

    page_shell(layout, title, body, t)
}

fn view_toggle_btn(
    key: &'static str,
    label: &'static str,
    active: bool,
    target_view: IssuesView,
    t: &Theme,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .center_y()
        .h(size::TAB)
        .px(sp(2.5))
        .radius(radius::CONTROL)
        .border(size::LINE, if active { t.border_strong } else { t.border })
        .fill(if active { t.card } else { Color::TRANSPARENT })
        .hover_fill(t.card)
        .cursor(Cursor::Pointer)
        .on_press(move |state: &mut RuneShellState| {
            if state.workspace_backed {
                state.navigate_workspace(Route::Issues {
                    view: target_view,
                    column: None,
                    filters: Default::default(),
                });
            } else {
                state.apply(ShellAction::Navigate(ShellRoute::Issues));
            }
        })
        .child(
            text(label)
                .font(text_style_weighted(
                    Type::CONTROL,
                    if active {
                        Weight::SEMIBOLD
                    } else {
                        Weight::NORMAL
                    },
                ))
                .color(if active { t.text } else { t.dim }),
        )
}

fn proposed_move_card(
    plugin: &'static str,
    proj_id: &str,
    proposed: &ProposedMove,
    t: &Theme,
) -> El {
    let confirm_label = if proposed.confirm.label.is_empty() {
        "Confirm".to_owned()
    } else {
        proposed.confirm.label.clone()
    };
    let refuse_label = if proposed.refuse.label.is_empty() {
        "Refuse".to_owned()
    } else {
        proposed.refuse.label.clone()
    };

    let confirm_action = proposed.confirm.action.clone();
    let confirm_args = proposed.confirm.args.clone();
    let confirm_proj = proj_id.to_owned();

    let refuse_action = proposed.refuse.action.clone();
    let refuse_args = proposed.refuse.args.clone();
    let refuse_proj = proj_id.to_owned();

    let mut card = col()
        .key(format!("move-card-{}", proposed.id))
        .w_full()
        .min_w(0.0)
        .px(sp(3.5))
        .py(sp(3.0))
        .gap(sp(2.0))
        .radius(radius::CARD)
        .fill(t.card)
        .border(size::LINE, t.accent_border);

    if !proposed.title.is_empty() {
        card = card.child(
            text(&proposed.title)
                .font(text_style_weighted(Type::ENTRY, Weight::SEMIBOLD))
                .color(t.text)
                .wrap(),
        );
    }
    if !proposed.line.is_empty() {
        card = card.child(
            text(&proposed.line)
                .font(text_style(Type::BODY))
                .color(t.text_soft)
                .wrap(),
        );
    }

    let actions = row()
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .gap(sp(2.0))
        .child(
            pieces::btn(confirm_label, BtnKind::Primary, BtnSize::Small, t)
                .key(format!("move-confirm-{}", proposed.id))
                .focusable(true)
                .on_press(move |state: &mut RuneShellState| {
                    if !confirm_action.is_empty() {
                        let mut origin = Origin::default();
                        origin
                            .params
                            .insert("project".to_owned(), confirm_proj.clone());
                        dispatch_plugin_action(
                            state,
                            plugin,
                            &confirm_action,
                            &confirm_args,
                            &origin,
                        );
                    }
                }),
        )
        .child(
            pieces::btn(refuse_label, BtnKind::Secondary, BtnSize::Small, t)
                .key(format!("move-refuse-{}", proposed.id))
                .focusable(true)
                .on_press(move |state: &mut RuneShellState| {
                    if !refuse_action.is_empty() {
                        let mut origin = Origin::default();
                        origin
                            .params
                            .insert("project".to_owned(), refuse_proj.clone());
                        dispatch_plugin_action(
                            state,
                            plugin,
                            &refuse_action,
                            &refuse_args,
                            &origin,
                        );
                    }
                }),
        );

    card.child(actions)
}

fn column_dot_color(col_label: &str, t: &Theme) -> Color {
    let lower = col_label.to_ascii_lowercase();
    if lower.contains("done") || lower.contains("closed") {
        t.green
    } else if lower.contains("block") {
        t.red
    } else if lower.contains("review") {
        t.accent
    } else if lower.contains("progress") || lower.contains("doing") {
        t.blue
    } else {
        t.dim
    }
}

fn board_column_section(
    col_label: &str,
    issues: &[&IssueHead],
    t: &Theme,
) -> El {
    let dot = rune::el()
        .w(7.0)
        .h(7.0)
        .radius(4.0)
        .fill(column_dot_color(col_label, t));

    let header = row()
        .w_full()
        .min_w(0.0)
        .center_y()
        .gap(sp(2.0))
        .pb(sp(2.0))
        .border_sides([0.0, 0.0, size::LINE, 0.0], t.hairline)
        .child(dot)
        .child(
            text(col_label)
                .font(text_style_weighted(Type::CONTROL, Weight::SEMIBOLD))
                .color(t.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(pieces::badge(issues.len().to_string(), false, t));

    let mut section = col().w_full().min_w(0.0).gap(sp(2.5)).child(header);
    if issues.is_empty() {
        section = section.child(
            col().w_full().min_h(72.0).center().child(
                text("No issues")
                    .font(text_style(Type::CAPTION))
                    .color(t.dim),
            ),
        );
    } else {
        for issue in issues {
            section = section.child(kanban_issue_card(issue, t));
        }
    }
    section
}

fn kanban_issue_card(issue: &IssueHead, t: &Theme) -> El {
    let issue_id = issue.id.clone();
    let mut meta_left = row().center_y().gap(sp(2.0)).min_w(0.0).child(
        text(&issue.id)
            .font(text_style(Type::LABEL.mono()))
            .color(t.dim),
    );
    if !issue.runs.is_empty() {
        let run_label = if issue.runs.len() == 1 {
            "1 run".to_owned()
        } else {
            format!("{} runs", issue.runs.len())
        };
        meta_left = meta_left.child(
            text(run_label)
                .font(text_style(Type::CAPTION))
                .color(t.muted),
        );
    }

    let mut footer = row()
        .w_full()
        .min_w(0.0)
        .center_y()
        .justify_between()
        .gap(sp(1.5))
        .child(meta_left);
    if !issue.priority.is_empty() {
        footer = footer.child(pieces::mono_pill(&issue.priority, t));
    }

    col()
        .key(format!("issue-{}", issue.id))
        .role("button")
        .label(issue.title.clone())
        .focusable(true)
        .w_full()
        .min_w(0.0)
        .px(sp(3.0))
        .py(sp(2.5))
        .gap(sp(2.0))
        .radius(radius::CARD)
        .fill(t.card)
        .hover_fill(t.raised)
        .border(size::LINE, t.border)
        .cursor(Cursor::Pointer)
        .on_press(move |state: &mut RuneShellState| {
            state.navigate_workspace(Route::issue(issue_id.clone()));
        })
        .child(
            text(&issue.title)
                .font(text_style_weighted(Type::ENTRY, Weight::MEDIUM))
                .color(t.text)
                .wrap(),
        )
        .child(footer)
}

fn issue_list_row(
    issue: &IssueHead,
    column_pill: Option<&str>,
    t: &Theme,
) -> El {
    let issue_id = issue.id.clone();
    let mut r = row()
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
        .hover_fill(t.raised)
        .border(size::LINE, t.border)
        .cursor(Cursor::Pointer)
        .on_press(move |state: &mut RuneShellState| {
            state.navigate_workspace(Route::issue(issue_id.clone()));
        })
        .child(
            text(&issue.title)
                .font(text_style(Type::ENTRY))
                .color(t.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        );

    if let Some(col_label) = column_pill
        && !col_label.is_empty()
    {
        r = r.child(pieces::pill(col_label, t));
    }
    r.child(pieces::mono_pill(&issue.id, t))
}

pub(crate) fn issue_screen(
    s: &RuneShellState,
    issue_id: &str,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let mut found_issue: Option<IssueHead> = None;
    let mut found_column = String::new();
    let mut matching_moves: Vec<(&'static str, ProposedMove)> = Vec::new();
    let proj_id = s.selected_project.clone();

    if let Some(pid) = proj_id.clone() {
        let at = AtProject {
            project: pid.into(),
        };
        for (plugin, book) in contributions_by(s, points::ISSUES, &at) {
            if let Some(issue) = book.issue(issue_id) {
                found_column = book
                    .columns
                    .iter()
                    .find(|c| c.id == issue.column)
                    .map(|c| {
                        if c.title.is_empty() {
                            c.id.clone()
                        } else {
                            c.title.clone()
                        }
                    })
                    .unwrap_or_else(|| issue.column.clone());
                for m in &book.moves {
                    if m.issue == issue_id {
                        matching_moves.push((plugin, m.clone()));
                    }
                }
                found_issue = Some(issue.clone());
                break;
            }
        }
    }

    let found_title = found_issue
        .as_ref()
        .map(|i| i.title.clone())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| issue_id.to_owned());
    let found_body = found_issue
        .as_ref()
        .map(|i| i.description.clone())
        .unwrap_or_default();
    let found_priority = found_issue
        .as_ref()
        .map(|i| i.priority.clone())
        .unwrap_or_default();

    let mut left_meta = row()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .gap(sp(2.0))
        .child(
            pieces::btn("← Issues", BtnKind::Secondary, BtnSize::Small, t)
                .key("issue-back-btn")
                .focusable(true)
                .on_press(|state: &mut RuneShellState| {
                    if state.workspace_backed {
                        state.navigate_workspace(Route::Issues {
                            view: IssuesView::Board,
                            column: None,
                            filters: Default::default(),
                        });
                    } else {
                        state.apply(ShellAction::Navigate(ShellRoute::Issues));
                    }
                }),
        )
        .child(
            text(issue_id)
                .font(text_style(Type::LABEL.mono()))
                .color(t.dim),
        );

    if !found_column.is_empty() {
        let dot = rune::el()
            .w(7.0)
            .h(7.0)
            .radius(4.0)
            .fill(column_dot_color(&found_column, t));
        left_meta = left_meta.child(
            row()
                .center_y()
                .gap(sp(1.5))
                .px(sp(2.5))
                .py(sp(1.0))
                .radius(radius::CONTROL)
                .fill(t.card)
                .border(size::LINE, t.border)
                .child(dot)
                .child(
                    text(&found_column)
                        .font(text_style_weighted(Type::LABEL, Weight::MEDIUM))
                        .color(t.text),
                ),
        );
    }
    if !found_priority.is_empty() {
        left_meta = left_meta.child(pieces::mono_pill(&found_priority, t));
    }

    let start_issue_id = issue_id.to_owned();
    let start_prompt = found_title.clone();
    let start_btn =
        pieces::btn("Start run", BtnKind::Primary, BtnSize::Base, t)
            .key("issue-start-run")
            .focusable(true)
            .on_press(move |state: &mut RuneShellState| {
                let mut model = state.with_workspace(|ws| {
                    let agent = if ws.synced.catalog.agent.is_empty() {
                        "coder"
                    } else {
                        ws.synced.catalog.agent.as_str()
                    };
                    let mut choice =
                        ws.synced.catalog.models.default_for(agent);
                    if choice.model.is_empty()
                        && let Some(first) =
                            ws.synced.catalog.models.options.first()
                    {
                        choice.model = first.id.clone();
                    }
                    choice
                });
                model.effort = state.selected_effort;
                model.speed = state.selected_speed;
                let project = state
                    .selected_project
                    .clone()
                    .map(ProjectId::from)
                    .or_else(|| state.with_workspace(|ws| ws.project.clone()))
                    .unwrap_or_default();
                state.pending_open_new_run = true;
                state.pending_workspace_events.push(WorkspaceEvent::NewRun {
                    prompt: start_prompt.clone(),
                    model,
                    project,
                    images: Vec::new(),
                    issue: Some(start_issue_id.clone()),
                });
            });

    let top_bar = row()
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .justify_between()
        .gap(sp(2.5))
        .child(left_meta)
        .child(start_btn);

    let mut content = col()
        .w_full()
        .max_w(780.0)
        .min_w(0.0)
        .gap(sp(4.0))
        .child(top_bar)
        .child(
            text(&found_title)
                .font(text_style_weighted(Type::HEADING, Weight::SEMIBOLD))
                .color(t.bright)
                .wrap(),
        )
        .child(hairline(t.hairline).w_full());

    if let Some(pid) = proj_id.as_deref() {
        for (plugin, proposed) in &matching_moves {
            content =
                content.child(proposed_move_card(plugin, pid, proposed, t));
        }
    }

    // Description reading card.
    let desc_card = col()
        .key("issue-description-card")
        .w_full()
        .min_w(0.0)
        .px(sp(4.5))
        .py(sp(4.0))
        .gap(sp(2.5))
        .radius(radius::LARGE)
        .fill(t.card)
        .border(size::LINE, t.border)
        .child(if found_body.is_empty() {
            text("No description provided.")
                .font(text_style(Type::BODY))
                .color(t.dim)
                .wrap()
        } else {
            heiko_ui_tree_rune::prose::draw_markdown_prose(
                &found_body,
                &heiko_ui_data::theme::Palette::HEIKO,
            )
        });
    content = content.child(desc_card);

    if let Some(issue) = &found_issue {
        // Linked tags (only when non-empty).
        if !issue.tags.is_empty() {
            let mut tag_row =
                row().w_full().min_w(0.0).flex_wrap().gap(sp(1.5));
            for tag in &issue.tags {
                tag_row = tag_row.child(pieces::pill(tag, t));
            }
            content = content.child(tag_row);
        }

        // Linked runs (`issue.runs` + `issue.made_in`).
        let mut run_ids: Vec<(String, &'static str)> = Vec::new();
        for rid in &issue.runs {
            run_ids.push((rid.0.to_string(), "working"));
        }
        if let Some(made_in) = &issue.made_in {
            let id_str = made_in.0.to_string();
            if !run_ids.iter().any(|(r, _)| r == &id_str) {
                run_ids.push((id_str, "created in"));
            }
        }
        if !run_ids.is_empty() {
            let mut runs_sec = col().w_full().min_w(0.0).gap(sp(2.0)).child(
                text("Runs")
                    .font(text_style_weighted(Type::CONTROL, Weight::SEMIBOLD))
                    .color(t.muted),
            );
            for (rid, kind) in run_ids {
                let run_title = s
                    .runs
                    .iter()
                    .find(|r| r.id == rid)
                    .map(|r| r.title.clone())
                    .unwrap_or_else(|| rid.clone());
                let nav_id = rid.clone();
                runs_sec = runs_sec.child(
                    row()
                        .key(format!("issue-run-{rid}"))
                        .role("button")
                        .label(run_title.clone())
                        .focusable(true)
                        .w_full()
                        .min_w(0.0)
                        .px(sp(3.5))
                        .py(sp(2.5))
                        .center_y()
                        .justify_between()
                        .gap(sp(2.0))
                        .radius(radius::CARD)
                        .fill(t.card)
                        .hover_fill(t.raised)
                        .border(size::LINE, t.border)
                        .cursor(Cursor::Pointer)
                        .on_press(move |state: &mut RuneShellState| {
                            state.apply(ShellAction::Navigate(
                                ShellRoute::Run(nav_id.clone()),
                            ));
                        })
                        .child(
                            text(run_title)
                                .font(text_style(Type::ENTRY))
                                .color(t.text)
                                .truncate()
                                .grow(1.0)
                                .min_w(0.0),
                        )
                        .child(
                            text(kind)
                                .font(text_style(Type::CAPTION))
                                .color(t.dim),
                        ),
                );
            }
            content = content.child(runs_sec);
        }

        // Dependencies (`waits_on` / `blocks`).
        if !issue.waits_on.is_empty() || !issue.blocks.is_empty() {
            let mut deps_sec = col().w_full().min_w(0.0).gap(sp(2.0)).child(
                text("Dependencies")
                    .font(text_style_weighted(Type::CONTROL, Weight::SEMIBOLD))
                    .color(t.muted),
            );
            for dep in &issue.waits_on {
                deps_sec = deps_sec.child(issue_dep_row("Blocked by", dep, t));
            }
            for dep in &issue.blocks {
                deps_sec = deps_sec.child(issue_dep_row("Blocks", dep, t));
            }
            content = content.child(deps_sec);
        }

        // Linked pull requests.
        if !issue.prs.is_empty() {
            let mut prs_sec = col().w_full().min_w(0.0).gap(sp(2.0)).child(
                text("Pull requests")
                    .font(text_style_weighted(Type::CONTROL, Weight::SEMIBOLD))
                    .color(t.muted),
            );
            for pr in &issue.prs {
                let mut pr_row = row()
                    .w_full()
                    .min_w(0.0)
                    .px(sp(3.5))
                    .py(sp(2.5))
                    .center_y()
                    .justify_between()
                    .gap(sp(2.0))
                    .radius(radius::CARD)
                    .fill(t.card)
                    .border(size::LINE, t.border)
                    .child(
                        text(format!("{} #{}", pr.repo, pr.number))
                            .font(text_style(Type::ENTRY))
                            .color(t.text)
                            .truncate()
                            .grow(1.0)
                            .min_w(0.0),
                    );
                if !pr.state.is_empty() {
                    pr_row = pr_row.child(pieces::pill(&pr.state, t));
                }
                prs_sec = prs_sec.child(pr_row);
            }
            content = content.child(prs_sec);
        }
    }

    let pad_x = if layout.is_phone() { sp(4.0) } else { sp(7.0) };
    let pad_y = if layout.is_phone() { sp(4.0) } else { sp(6.0) };
    col()
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(col().w_full().min_w(0.0).px(pad_x).py(pad_y).child(content))
}

fn issue_dep_row(
    relation: &'static str,
    dep: &heiko_ui_plugin::points::IssueRef,
    t: &Theme,
) -> El {
    let dep_id = dep.id.clone();
    let label = if dep.title.is_empty() {
        dep.id.clone()
    } else {
        dep.title.clone()
    };
    row()
        .key(format!("issue-dep-{}", dep.id))
        .role("button")
        .label(label.clone())
        .focusable(true)
        .w_full()
        .min_w(0.0)
        .px(sp(3.5))
        .py(sp(2.5))
        .center_y()
        .justify_between()
        .gap(sp(2.0))
        .radius(radius::CARD)
        .fill(t.card)
        .hover_fill(t.raised)
        .border(size::LINE, t.border)
        .cursor(Cursor::Pointer)
        .on_press(move |state: &mut RuneShellState| {
            state.navigate_workspace(Route::issue(dep_id.clone()));
        })
        .child(text(relation).font(text_style(Type::CAPTION)).color(t.dim))
        .child(
            text(label)
                .font(text_style(Type::ENTRY))
                .color(t.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(pieces::mono_pill(&dep.id, t))
}
