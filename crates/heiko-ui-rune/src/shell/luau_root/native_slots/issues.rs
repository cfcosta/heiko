//! Native proposed-moves and triage slots for Issues board and issue detail.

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
use heiko_ui_plugin::points::{
    self,
    AtProject,
    IssueHead,
    MoveAnswer,
    ProposedMove,
};
use heiko_ui_state::{plugins::Origin, route::Route};
use rune::{Color, Cursor, El, col, row, text};
use serde_json::{Value, json};

use crate::{
    RuneShellState,
    plugins::{contributions_by, dispatch_plugin_action},
    shell::luau_root::ui_dispatch::issues::open_issue_edit,
};

pub(crate) const MOVES_SLOT: &str = "native/issues-proposed-moves";
pub(crate) const TRIAGE_SLOT: &str = "native/issue-detail-triage";

#[derive(PartialEq)]
pub(crate) struct IssuesBoard {
    project: String,
    moves: Option<(&'static str, Vec<ProposedMove>)>,
}

impl IssuesBoard {
    pub(crate) fn capture(state: &RuneShellState) -> Option<Self> {
        let project = state.with_workspace(|workspace| {
            let Route::Issues { .. } = workspace.route() else {
                return None;
            };
            Some(
                workspace
                    .active_project_id()
                    .map(|id| id.0)
                    .unwrap_or_default(),
            )
        })?;

        let book_entry = (!project.is_empty()).then(|| {
            let at = AtProject::new(project.clone());
            contributions_by(state, points::ISSUES, &at)
                .into_iter()
                .next()
        })?;

        let moves = book_entry.and_then(|(book_plugin, book)| {
            (!book.moves.is_empty()).then_some((book_plugin, book.moves))
        });

        Some(Self { project, moves })
    }

    pub(crate) fn has_moves(&self) -> bool {
        self.moves.is_some()
    }

    pub(crate) fn draw_moves(&self, theme: &Theme) -> Option<El> {
        let (plugin, moves) = self.moves.as_ref()?;
        Some(proposed_moves_view(plugin, &self.project, moves, theme))
    }
}

#[derive(PartialEq)]
pub(crate) struct IssueDetail {
    project: String,
    keeper: Option<(&'static str, Option<String>)>,
    found_issue: Option<IssueHead>,
    matching_moves: Vec<(&'static str, ProposedMove)>,
}

impl IssueDetail {
    pub(crate) fn capture(state: &RuneShellState) -> Option<Self> {
        let (issue_id, project) = state.with_workspace(|workspace| {
            let Route::Issue { issue } = workspace.route() else {
                return None;
            };
            Some((
                issue.clone(),
                workspace
                    .active_project_id()
                    .map(|id| id.0)
                    .unwrap_or_default(),
            ))
        })?;

        let mut found_issue: Option<IssueHead> = None;
        let mut matching_moves: Vec<(&'static str, ProposedMove)> = Vec::new();
        let mut keeper: Option<(&'static str, Option<String>)> = None;

        if !project.is_empty() {
            let at = AtProject::new(project.clone());
            for (plugin, book) in contributions_by(state, points::ISSUES, &at) {
                if let Some(issue) = book.issue(&issue_id) {
                    for proposed in &book.moves {
                        if proposed.issue == issue_id {
                            matching_moves.push((plugin, proposed.clone()));
                        }
                    }
                    found_issue = Some(issue.clone());
                    keeper = Some((plugin, book.edit.clone()));
                    break;
                }
            }
        }

        Some(Self {
            project,
            keeper,
            found_issue,
            matching_moves,
        })
    }

    pub(crate) fn has_triage_slot(&self) -> bool {
        !self.project.is_empty()
            && ((self.found_issue.is_some() && self.keeper.is_some())
                || !self.matching_moves.is_empty())
    }

    pub(crate) fn draw_triage(&self, theme: &Theme) -> Option<El> {
        if self.project.is_empty() {
            return None;
        }
        let mut stack = col().w_full().min_w(0.0).gap(sp(2.5));
        let mut has_any = false;
        if let (Some((plugin, edit_action)), Some(issue)) =
            (&self.keeper, &self.found_issue)
        {
            stack = stack.child(issue_triage_bar(
                plugin,
                edit_action.as_deref(),
                &self.project,
                issue,
                theme,
            ));
            has_any = true;
        }
        for (plugin, proposed) in &self.matching_moves {
            stack = stack.child(proposed_moves_view(
                plugin,
                &self.project,
                std::slice::from_ref(proposed),
                theme,
            ));
            has_any = true;
        }
        has_any.then_some(stack)
    }
}

fn proposed_moves_view(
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
                    issue_action(
                        state,
                        plugin,
                        &confirm_proj,
                        &confirm_action,
                        &confirm_args,
                    );
                }),
        )
        .child(
            pieces::btn(refuse_label, BtnKind::Secondary, BtnSize::Small, t)
                .key(format!("move-refuse-{}", proposed.id))
                .focusable(true)
                .on_press(move |state: &mut RuneShellState| {
                    issue_action(
                        state,
                        plugin,
                        &refuse_proj,
                        &refuse_action,
                        &refuse_args,
                    );
                }),
        );

    card.child(actions)
}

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

fn issue_triage_bar(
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
        actions = actions.child(
            pieces::btn("Edit", BtnKind::Secondary, BtnSize::Small, t)
                .key("issue-edit")
                .focusable(true)
                .on_press(move |state: &mut RuneShellState| {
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
