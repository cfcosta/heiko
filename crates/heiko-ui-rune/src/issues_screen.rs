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
    Request,
    points::{self, AtProject, IssueHead, MoveAnswer, ProposedMove},
};
use heiko_ui_state::{
    launch::LaunchState,
    plugins::Origin,
    route::{IssuesView, Route},
};
use rune::{
    Color,
    Cursor,
    El,
    ScrollSpec,
    TextEdit,
    col,
    edit_access,
    hairline,
    row,
    text,
    text_input,
};
use serde_json::{Value, json};

use crate::{
    plugins::{apply_plugin_request, contributions_by, dispatch_plugin_action},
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
            state.navigate_workspace(Route::Issues {
                view: target_view,
                column: None,
                filters: Default::default(),
            });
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

pub(crate) fn proposed_moves_view(
    plugin: &'static str,
    proj_id: &str,
    moves: &[ProposedMove],
    t: &Theme,
) -> El {
    let mut moves_col = col().w_full().min_w(0.0).gap(sp(2.0));
    for proposed in moves {
        moves_col =
            moves_col.child(proposed_move_card(plugin, proj_id, proposed, t));
    }
    moves_col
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
    let mut keeper: Option<(&'static str, Option<String>)> = None;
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
                keeper = Some((plugin, book.edit.clone()));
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
                    state.update_workspace(|ws| ((), ws.return_to_issues()));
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
    // The priority shows in the triage bar, where it is changed; with no
    // plugin to change it, it shows here.
    if !found_priority.is_empty() && keeper.is_none() {
        left_meta = left_meta.child(pieces::mono_pill(&found_priority, t));
    }

    let launch_state = s.with_workspace(|ws| {
        ws.issue_launch(issue_id).map(|launch| launch.state.clone())
    });
    let start_btn = match &launch_state {
        Some(LaunchState::Pending) => pieces::btn_disabled(
            "Starting…",
            BtnKind::Primary,
            BtnSize::Base,
            t,
        ),
        _ => {
            let label = if launch_state.is_some() {
                "Retry start"
            } else {
                "Start run"
            };
            let start_issue_id = issue_id.to_owned();
            let start_prompt = found_title.clone();
            pieces::btn(label, BtnKind::Primary, BtnSize::Base, t).on_press(
                move |state: &mut RuneShellState| {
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
                    let now = heiko_ui_state::class_a::now_nanos();
                    state.update_workspace(|ws| {
                        (
                            (),
                            ws.launch_issue(
                                start_issue_id.clone(),
                                start_prompt.clone(),
                                model,
                                now,
                            ),
                        )
                    });
                },
            )
        }
    }
    .key("issue-start-run");

    let top_bar = row()
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .justify_between()
        .gap(sp(2.5))
        .child(left_meta)
        .child(start_btn);

    let editing = match (&keeper, &found_issue) {
        (Some((plugin, Some(_))), Some(_)) => is_editing(s, plugin, issue_id),
        _ => false,
    };

    let mut content = col()
        .w_full()
        .max_w(780.0)
        .min_w(0.0)
        .gap(sp(4.0))
        .child(top_bar);
    if let Some(LaunchState::Failed(error)) = launch_state {
        content = content.child(
            text(error)
                .key("issue-launch-error")
                .font(text_style(Type::CAPTION))
                .color(t.red)
                .wrap(),
        );
    }

    if let (Some((plugin, Some(edit_action))), Some(issue), Some(pid)) =
        (&keeper, &found_issue, proj_id.as_deref())
        && editing
    {
        content = content.child(issue_edit_form(
            s,
            plugin,
            edit_action,
            pid,
            issue,
            t,
        ));
    } else {
        content = content.child(
            text(&found_title)
                .font(text_style_weighted(Type::HEADING, Weight::SEMIBOLD))
                .color(t.bright)
                .wrap(),
        );
        if let (Some((plugin, edit_action)), Some(issue), Some(pid)) =
            (&keeper, &found_issue, proj_id.as_deref())
        {
            content = content.child(issue_triage_bar(
                plugin,
                edit_action.as_deref(),
                pid,
                issue,
                t,
            ));
        }
    }
    content = content.child(hairline(t.hairline).w_full());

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
    if !editing {
        content = content.child(desc_card);
    }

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

// ── Editing and triage with no run (ADR 0079) ────────────────────────────────

/// The synced UI key that says `issue` is being edited, under the plugin
/// that keeps the issues: every device of the person shows the same form.
fn editing_key(issue: &str) -> String {
    format!("issue-edit.{issue}")
}

/// The synced draft of `field` (`title`, `description`) of `issue`'s
/// edit form.
fn draft_key(issue: &str, field: &str) -> String {
    format!("issue-edit.{issue}.{field}.draft")
}

/// Whether `issue`'s edit form is open.
pub(crate) fn is_editing(
    s: &RuneShellState,
    plugin: &str,
    issue: &str,
) -> bool {
    s.with_workspace(|ws| {
        ws.synced.ui_state.get(plugin, &editing_key(issue))
            == Some(&Value::Bool(true))
    })
}

/// What the form's `field` holds: the live edit, else its synced draft,
/// else `fallback`.
fn draft_text(
    s: &RuneShellState,
    plugin: &str,
    issue: &str,
    field: &str,
    fallback: &str,
) -> String {
    let key = draft_key(issue, field);
    if let Some(edit) = s.plugin_inputs.get(&format!("{plugin}:{key}")) {
        return edit.text.clone();
    }
    s.with_workspace(|ws| {
        ws.synced
            .ui_state
            .get(plugin, &key)
            .and_then(Value::as_str)
            .map(str::to_owned)
    })
    .unwrap_or_else(|| fallback.to_owned())
}

/// Opens `issue`'s edit form, its fields seeded from the issue as it is.
pub(crate) fn open_issue_edit(
    state: &mut RuneShellState,
    plugin: &'static str,
    issue: &IssueHead,
) {
    for (field, value) in
        [("title", &issue.title), ("description", &issue.description)]
    {
        let key = draft_key(&issue.id, field);
        let input = format!("{plugin}:{key}");
        state
            .plugin_inputs
            .insert(input.clone(), TextEdit::new(value.clone()));
        state
            .synced_plugin_inputs
            .insert(input, (plugin.to_owned(), key.clone()));
        state.sync_plugin_input_to_workspace(plugin, &key);
    }
    apply_plugin_request(
        state,
        plugin,
        Request::Ui {
            key: editing_key(&issue.id),
            value: Some(Value::Bool(true)),
        },
    );
}

/// Closes `issue`'s edit form and forgets its drafts.
pub(crate) fn close_issue_edit(
    state: &mut RuneShellState,
    plugin: &'static str,
    issue: &str,
) {
    for field in ["title", "description"] {
        let key = draft_key(issue, field);
        let input = format!("{plugin}:{key}");
        state.plugin_inputs.remove(&input);
        state.synced_plugin_inputs.remove(&input);
        state.clear_plugin_input_draft_in_workspace(plugin, &key);
    }
    apply_plugin_request(
        state,
        plugin,
        Request::Ui {
            key: editing_key(issue),
            value: None,
        },
    );
}

/// Carries out one of the issue plugin's actions in the project `project`.
fn issue_action(
    state: &mut RuneShellState,
    plugin: &'static str,
    project: &str,
    action: &str,
    args: &Value,
) {
    if action.is_empty() {
        return;
    }
    let mut origin = Origin::default();
    origin
        .params
        .insert("project".to_owned(), project.to_owned());
    dispatch_plugin_action(state, plugin, action, args, &origin);
}

/// The bar under an issue's title: its priority, the moves the person
/// may make by hand, and Edit, all with no run.
pub(crate) fn issue_triage_bar(
    plugin: &'static str,
    edit_action: Option<&str>,
    project: &str,
    issue: &IssueHead,
    t: &Theme,
) -> El {
    let mut priorities = row()
        .key("issue-priority")
        .min_w(0.0)
        .center_y()
        .gap(sp(1.0));
    for level in ["P0", "P1", "P2", "P3", "P4"] {
        let active = issue.priority == level;
        let mut chip = row()
            .key(format!("issue-priority-{level}"))
            .role("button")
            .label(format!("Priority {level}"))
            .center_y()
            .h(size::TAB)
            .px(sp(2.0))
            .radius(radius::CONTROL)
            .border(
                size::LINE,
                if active {
                    t.border_strong
                } else {
                    Color::TRANSPARENT
                },
            )
            .fill(if active { t.card } else { Color::TRANSPARENT })
            .child(
                text(level)
                    .font(text_style(Type::LABEL.mono()))
                    .color(if active { t.text } else { t.dim }),
            );
        if let Some(action) = edit_action.filter(|_| !active) {
            let action = action.to_owned();
            let project = project.to_owned();
            let id = issue.id.clone();
            chip = chip
                .focusable(true)
                .hover_fill(t.card)
                .cursor(Cursor::Pointer)
                .on_press(move |state: &mut RuneShellState| {
                    issue_action(
                        state,
                        plugin,
                        &project,
                        &action,
                        &json!({ "issue": id, "priority": level }),
                    );
                });
        }
        priorities = priorities.child(chip);
    }

    let mut actions = row().min_w(0.0).flex_wrap().center_y().gap(sp(1.5));
    for answer in &issue.triage {
        actions =
            actions.child(triage_button(plugin, project, &issue.id, answer, t));
    }
    if edit_action.is_some() {
        let head = issue.clone();
        let project = project.to_owned();
        let bundled_editor = plugin == "heiko-luau-plugins"
            && edit_action == Some("luau-project/heiko-issues/edit");
        actions = actions.child(
            pieces::btn("Edit", BtnKind::Secondary, BtnSize::Small, t)
                .key("issue-edit")
                .focusable(true)
                .on_press(move |state: &mut RuneShellState| {
                    if bundled_editor
                        && state.open_client_issue_form(&project, &head.id)
                    {
                        return;
                    }
                    open_issue_edit(state, plugin, &head);
                }),
        );
    }

    row()
        .key("issue-triage-bar")
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .justify_between()
        .gap(sp(2.5))
        .child(priorities)
        .child(actions)
}

fn triage_button(
    plugin: &'static str,
    project: &str,
    issue: &str,
    answer: &MoveAnswer,
    t: &Theme,
) -> El {
    let to = answer
        .args
        .get("to")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let kind = if to == "done" {
        BtnKind::Secondary
    } else {
        BtnKind::Ghost
    };
    let action = answer.action.clone();
    let args = answer.args.clone();
    let project = project.to_owned();
    pieces::btn(answer.label.clone(), kind, BtnSize::Small, t)
        .key(format!("issue-triage-{issue}-{to}"))
        .focusable(true)
        .on_press(move |state: &mut RuneShellState| {
            issue_action(state, plugin, &project, &action, &args);
        })
}

/// One field of the edit form, its text kept as a synced draft.
fn edit_field(
    s: &RuneShellState,
    plugin: &'static str,
    issue: &IssueHead,
    field: &'static str,
    multiline: bool,
    t: &Theme,
) -> El {
    let fallback = if field == "title" {
        &issue.title
    } else {
        &issue.description
    };
    let key = draft_key(&issue.id, field);
    let input = format!("{plugin}:{key}");
    let seed = draft_text(s, plugin, &issue.id, field, fallback);
    let fallback_edit = TextEdit::new(seed.clone());
    let edit_ref = s.plugin_inputs.get(&input).unwrap_or(&fallback_edit);
    let style = if field == "title" {
        text_style_weighted(Type::ENTRY, Weight::SEMIBOLD)
    } else {
        text_style(Type::BODY)
    };
    let on_edit_key = key.clone();
    let mut field_input = text_input(edit_ref, style)
        .key(format!("issue-edit-{field}"))
        .color(t.text)
        .placeholder(
            if field == "title" {
                "Title"
            } else {
                "What it is, and how to tell it is done"
            },
            t.dim,
        )
        .w_full()
        .min_w(0.0)
        .on_edit(edit_access(move |st: &mut RuneShellState| {
            st.synced_plugin_inputs
                .entry(input.clone())
                .or_insert_with(|| (plugin.to_owned(), on_edit_key.clone()));
            st.plugin_inputs
                .entry(input.clone())
                .or_insert_with(|| TextEdit::new(seed.clone()))
        }))
        .on_input_change(move |st: &mut RuneShellState, _tx| {
            st.sync_plugin_input_to_workspace(plugin, &key);
        });
    if !multiline {
        field_input = field_input.single_line();
    }
    col()
        .w_full()
        .min_w(0.0)
        .min_h(if multiline { 120.0 } else { size::BUTTON })
        .px(sp(3.0))
        .py(sp(2.0))
        .radius(radius::CONTROL)
        .fill(t.bg)
        .border(size::LINE, t.border_strong)
        .child(field_input)
}

#[derive(Clone)]
pub(crate) struct PendingIssueEdit {
    request: Option<String>,
    title: String,
    description: String,
    error: Option<String>,
}

fn save_issue_edit(
    state: &mut RuneShellState,
    plugin: &'static str,
    project: &str,
    action: &str,
    issue: &IssueHead,
) {
    let key = (plugin, project.to_owned(), issue.id.clone());
    if state
        .issue_edits
        .get(&key)
        .is_some_and(|edit| edit.request.is_some())
    {
        return;
    }
    let title = draft_text(state, plugin, &issue.id, "title", &issue.title);
    if title.trim().is_empty() {
        return;
    }
    let description =
        draft_text(state, plugin, &issue.id, "description", &issue.description);
    let mut origin = Origin::default();
    origin
        .params
        .insert("project".to_owned(), project.to_owned());
    let request = crate::plugins::dispatch_tracked_plugin_action(
        state,
        plugin,
        action,
        &json!({
            "issue": issue.id,
            "title": title.trim(),
            "description": description.trim(),
        }),
        &origin,
        heiko_ui_client::operation::OperationId::new(),
    )
    .ok()
    .map(|id| id.to_string());
    let error = request
        .is_none()
        .then(|| "The issue save request was not sent.".to_owned());
    state.issue_edits.insert(
        key,
        PendingIssueEdit {
            request,
            title,
            description,
            error,
        },
    );
}

pub(crate) fn finish_issue_edit(
    state: &mut RuneShellState,
    plugin: &str,
    request: &str,
    error: Option<&str>,
) {
    let Some(key) = state.issue_edits.iter().find_map(|(key, edit)| {
        (key.0 == plugin && edit.request.as_deref() == Some(request))
            .then(|| key.clone())
    }) else {
        return;
    };
    if let Some(error) = error {
        let edit = state
            .issue_edits
            .get_mut(&key)
            .expect("matching issue edit");
        edit.request = None;
        edit.error = Some(error.to_owned());
        return;
    }
    let edit = state.issue_edits.remove(&key).expect("matching issue edit");
    let (plugin, _, issue) = key;
    if draft_text(state, plugin, &issue, "title", "") == edit.title
        && draft_text(state, plugin, &issue, "description", "")
            == edit.description
    {
        close_issue_edit(state, plugin, &issue);
    }
}

/// The form that edits an issue's title and description with no run.
fn issue_edit_form(
    s: &RuneShellState,
    plugin: &'static str,
    edit_action: &str,
    project: &str,
    issue: &IssueHead,
    t: &Theme,
) -> El {
    let title = draft_text(s, plugin, &issue.id, "title", &issue.title);
    let key = (plugin, project.to_owned(), issue.id.clone());
    let pending = s.issue_edits.get(&key);
    let saving = pending.is_some_and(|edit| edit.request.is_some());
    let error = pending.and_then(|edit| edit.error.as_deref());
    let save_label = if saving {
        "Saving…"
    } else if error.is_some() {
        "Retry save"
    } else {
        "Save"
    };
    let save = if saving || title.trim().is_empty() {
        pieces::btn_disabled(save_label, BtnKind::Primary, BtnSize::Small, t)
            .key("issue-edit-save")
    } else {
        let action = edit_action.to_owned();
        let project = project.to_owned();
        let head = issue.clone();
        pieces::btn(save_label, BtnKind::Primary, BtnSize::Small, t)
            .key("issue-edit-save")
            .focusable(true)
            .on_press(move |state: &mut RuneShellState| {
                save_issue_edit(state, plugin, &project, &action, &head);
            })
    };
    let cancel = if saving {
        pieces::btn_disabled("Cancel", BtnKind::Ghost, BtnSize::Small, t)
            .key("issue-edit-cancel")
    } else {
        pieces::btn("Cancel", BtnKind::Ghost, BtnSize::Small, t)
            .key("issue-edit-cancel")
            .focusable(true)
            .on_press(move |state: &mut RuneShellState| {
                close_issue_edit(state, plugin, &key.2);
                state.issue_edits.remove(&key);
            })
    };
    let error = error.map(|error| {
        text(error)
            .key("issue-save-error")
            .font(text_style(Type::CAPTION))
            .color(t.red)
            .wrap()
    });
    col()
        .key("issue-edit-form")
        .w_full()
        .min_w(0.0)
        .gap(sp(2.5))
        .child(edit_field(s, plugin, issue, "title", false, t))
        .child(edit_field(s, plugin, issue, "description", true, t))
        .children(error)
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .center_y()
                .justify_end()
                .gap(sp(2.0))
                .child(cancel)
                .child(save),
        )
}
