//! Native issue triage, edit-state, and proposed-move helpers for Luau issue slices.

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
    points::{IssueHead, MoveAnswer, ProposedMove},
};
use heiko_ui_state::plugins::Origin;
use rune::{Color, Cursor, El, TextEdit, col, row, text};
use serde_json::{Value, json};

use crate::{
    plugins::{apply_plugin_request, dispatch_plugin_action},
    state::RuneShellState,
};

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

fn editing_key(issue: &str) -> String {
    format!("issue-edit.{issue}")
}

fn draft_key(issue: &str, field: &str) -> String {
    format!("issue-edit.{issue}.{field}.draft")
}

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
fn close_issue_edit(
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

#[derive(Clone)]
pub(crate) struct PendingIssueEdit {
    request: Option<String>,
    title: String,
    description: String,
    error: Option<String>,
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
