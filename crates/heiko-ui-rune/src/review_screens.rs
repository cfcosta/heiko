//! Review & ship, Plan, and Compare screens.

use heiko_agent::tool::RunId;
use heiko_ui_kit_rune::{
    components::left_rule_strip,
    diff::{ChangeKind, FileDiff, Hunk, HunkLine, file_diffs},
    pieces::{self, BtnKind, BtnSize},
    theme::{Theme, Type, radius, size, sp, text_style},
};
use heiko_ui_state::{
    models::ModelChoice,
    pull_request::{Checks, PrCommit, PrState, Review},
    route::Route,
    ship::{
        Freshness,
        STEPS,
        ShipIntent,
        Stage,
        Validation,
        ValidationKind,
        short,
    },
    view::{
        CodeState,
        DiffKind,
        FileChange,
        FileKind,
        FileStat,
        Item,
        RunStatus,
        RunView,
    },
    workspace::{WorkspaceEvent, replies},
};
use rune::{
    Color,
    El,
    TextEdit,
    col,
    edit_access,
    hairline,
    row,
    text,
    text_input,
};

use crate::{
    screens::page_shell,
    state::{DesktopAction, RuneShellState, ShellLayout},
};

fn active_model_choice(state: &RuneShellState) -> ModelChoice {
    state.active_model_choice()
}

fn button_size(layout: ShellLayout) -> BtnSize {
    if layout.is_phone() {
        BtnSize::Touch
    } else {
        BtnSize::Medium
    }
}

fn action_bar(layout: ShellLayout, buttons: Vec<El>) -> El {
    if layout.is_phone() {
        let mut stack = col().w_full().min_w(0.0).gap(sp(2.0));
        for btn in buttons {
            stack = stack.child(btn.w_full());
        }
        stack
    } else {
        let mut bar = row().w_full().min_w(0.0).gap(sp(2.0)).center_y();
        for btn in buttons {
            bar = bar.child(btn);
        }
        bar
    }
}

fn run_status_label(status: &RunStatus) -> &'static str {
    match status {
        RunStatus::Planning => "Planning",
        RunStatus::Running => "Running",
        RunStatus::Finished(_) => "Finished",
        RunStatus::Interrupted => "Interrupted",
    }
}

fn checks_display(checks: Checks, t: &Theme) -> (&'static str, Color) {
    match checks {
        Checks::Running => ("Checks: running", t.blue),
        Checks::Passed => ("Checks: passed", t.green),
        Checks::Failed => ("Checks: failed", t.red),
        Checks::None => ("Checks: none", t.muted),
    }
}

fn review_display(review: Review) -> &'static str {
    match review {
        Review::None => "Review: none",
        Review::Pending => "Review: pending",
        Review::Approved => "Review: approved",
        Review::ChangesRequested => "Review: changes requested",
    }
}

fn pr_state_badge(state: &PrState, t: &Theme) -> (String, Color) {
    match state {
        PrState::Draft => ("Draft".to_owned(), t.muted),
        PrState::Creating => ("Opening...".to_owned(), t.blue),
        PrState::Opened { number, .. } => (format!("Open #{number}"), t.green),
        PrState::Merging { number, .. } => {
            (format!("Merging #{number}"), t.blue)
        }
        PrState::Merged { number, .. } => {
            (format!("Merged #{number}"), t.accent_text)
        }
        PrState::Closed { number, .. } => (format!("Closed #{number}"), t.red),
        PrState::Failed(msg) => (format!("Failed: {msg}"), t.red),
    }
}

fn commit_row(commit: &PrCommit, t: &Theme) -> El {
    row()
        .w_full()
        .min_w(0.0)
        .center_y()
        .justify_between()
        .gap(sp(2.0))
        .child(
            text(&commit.title)
                .font(text_style(Type::BODY))
                .color(t.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            row()
                .center_y()
                .gap(sp(1.5))
                .child(
                    text(format!("+{}", commit.added))
                        .font(text_style(Type::COUNT))
                        .color(t.added_text),
                )
                .child(
                    text(format!("-{}", commit.removed))
                        .font(text_style(Type::COUNT))
                        .color(t.removed_text),
                ),
        )
}

fn branch_files_summary(files: &[FileStat]) -> String {
    if files.is_empty() {
        return "No file changes recorded.".to_owned();
    }
    let added: usize = files.iter().map(|f| f.added).sum();
    let removed: usize = files.iter().map(|f| f.removed).sum();
    let noun = if files.len() == 1 { "file" } else { "files" };
    format!("{} {noun} changed (+{added} -{removed})", files.len())
}

fn file_change_to_diff(change: &FileChange) -> FileDiff {
    let kind = match change.stat.kind {
        FileKind::Added => ChangeKind::Added,
        FileKind::Modified => ChangeKind::Modified,
        FileKind::Removed => ChangeKind::Removed,
    };
    let lines: Vec<HunkLine> = change
        .lines
        .iter()
        .enumerate()
        .map(|(idx, line)| {
            let num = change.numbers.get(idx).copied().filter(|&n| n > 0);
            let (old, new) = match line.kind {
                DiffKind::Removed => (num, None),
                DiffKind::Added => (None, num),
                DiffKind::Context => (num, num),
            };
            HunkLine {
                kind: line.kind,
                old,
                new,
                text: line.text.clone(),
            }
        })
        .collect();
    let hunks = if lines.is_empty() {
        Vec::new()
    } else {
        vec![Hunk {
            header: String::new(),
            lines,
        }]
    };
    FileDiff {
        path: change.stat.path.clone(),
        kind,
        hunks,
        added: change.stat.added,
        removed: change.stat.removed,
        binary: false,
        old_mode: None,
        new_mode: None,
        truncated: false,
    }
}

#[allow(clippy::too_many_arguments)]
fn compare_branch_card(
    label: &str,
    run_id: &RunId,
    run_view: Option<&RunView>,
    fallback_title: &str,
    fallback_model: &str,
    fallback_status: &str,
    diff_summary: String,
    t: &Theme,
) -> El {
    let title = run_view
        .map(|r| r.title.as_str())
        .filter(|title| !title.is_empty())
        .unwrap_or(fallback_title);
    let status = run_view
        .map(|r| run_status_label(&r.status))
        .unwrap_or(fallback_status);
    let model = run_view
        .map(|r| r.model.as_str())
        .filter(|m| !m.is_empty())
        .unwrap_or(fallback_model);
    let turn_summary = match run_view {
        Some(r) => {
            let reply_count = replies(r);
            let turn_noun = if r.turn == 1 { "turn" } else { "turns" };
            let reply_noun = if reply_count == 1 { "reply" } else { "replies" };
            format!("{} {turn_noun} · {reply_count} {reply_noun}", r.turn)
        }
        None => format!("Run {}", run_id.0),
    };

    let mut card = col()
        .w_full()
        .min_w(0.0)
        .padding(sp(3.5))
        .gap(sp(2.0))
        .radius(radius::CARD)
        .fill(t.card)
        .border(size::LINE, t.border)
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .center_y()
                .justify_between()
                .gap(sp(2.0))
                .child(text(label).font(text_style(Type::CAPTION)).color(t.dim))
                .child(pieces::pill(status, t)),
        )
        .child(
            text(title)
                .font(text_style(Type::ENTRY))
                .color(t.bright)
                .wrap(),
        );

    let mut meta = row().w_full().min_w(0.0).center_y().gap(sp(2.0));
    if !model.is_empty() {
        meta = meta.child(pieces::mono_pill(model, t));
    }
    meta = meta.child(
        text(turn_summary)
            .font(text_style(Type::CAPTION))
            .color(t.muted)
            .truncate()
            .grow(1.0)
            .min_w(0.0),
    );
    card = card.child(meta).child(
        text(diff_summary)
            .font(text_style(Type::BODY))
            .color(t.text_soft)
            .wrap(),
    );
    card
}

pub(crate) fn compare_screen(
    s: &RuneShellState,
    main_id: &RunId,
    fork_id: &RunId,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let (main_view, fork_view, code_state) = s.with_workspace(|ws| {
        let main = ws.synced.runs.iter().find(|r| &r.id == main_id).cloned();
        let fork = ws.synced.runs.iter().find(|r| &r.id == fork_id).cloned();
        let code = ws
            .synced
            .branch_code
            .get(&(main_id.clone(), fork_id.clone()))
            .cloned();
        (main, fork, code)
    });

    let main_summary = s.runs.iter().find(|r| r.id == main_id.0.as_ref());
    let fork_summary = s.runs.iter().find(|r| r.id == fork_id.0.as_ref());

    let main_title = main_summary
        .map(|r| r.title.as_str())
        .unwrap_or(main_id.0.as_ref());
    let fork_title = fork_summary
        .map(|r| r.title.as_str())
        .unwrap_or(fork_id.0.as_ref());
    let main_model = main_summary.map(|r| r.model.as_str()).unwrap_or("");
    let fork_model = fork_summary.map(|r| r.model.as_str()).unwrap_or("");
    let main_status = main_summary.map(|r| r.status.label()).unwrap_or("Ready");
    let fork_status = fork_summary.map(|r| r.status.label()).unwrap_or("Ready");

    let (main_diff, fork_diff, between_diffs, unavailable_reason) =
        match code_state {
            Some(CodeState::Ready(code)) => (
                branch_files_summary(&code.main),
                branch_files_summary(&code.fork),
                code.between
                    .iter()
                    .map(file_change_to_diff)
                    .collect::<Vec<_>>(),
                None,
            ),
            Some(CodeState::Loading) => (
                "Loading main branch diff...".to_owned(),
                "Loading fork branch diff...".to_owned(),
                Vec::new(),
                None,
            ),
            Some(CodeState::Unavailable(reason)) => (
                "Diff unavailable.".to_owned(),
                "Diff unavailable.".to_owned(),
                Vec::new(),
                Some(reason),
            ),
            None => (
                "Main branch ready for comparison.".to_owned(),
                "Fork branch ready for comparison.".to_owned(),
                Vec::new(),
                None,
            ),
        };

    let sz = button_size(layout);
    let keep_main_id = main_id.clone();
    let keep_fork_id = fork_id.clone();
    let drop_fork_id = fork_id.clone();

    let buttons = vec![
        pieces::btn("Keep main", BtnKind::Primary, sz, t)
            .key("compare-keep-main")
            .focusable(true)
            .on_press(move |state: &mut RuneShellState| {
                state.pending_workspace_events.push(
                    WorkspaceEvent::KeepBranch {
                        run: keep_main_id.clone(),
                    },
                );
            }),
        pieces::btn("Keep fork", BtnKind::Secondary, sz, t)
            .key("compare-keep-fork")
            .focusable(true)
            .on_press(move |state: &mut RuneShellState| {
                state.pending_workspace_events.push(
                    WorkspaceEvent::KeepBranch {
                        run: keep_fork_id.clone(),
                    },
                );
            }),
        pieces::btn("Drop fork", BtnKind::Danger, sz, t)
            .key("compare-drop-fork")
            .focusable(true)
            .on_press(move |state: &mut RuneShellState| {
                state.pending_workspace_events.push(
                    WorkspaceEvent::DropChild {
                        run: drop_fork_id.clone(),
                    },
                );
            }),
    ];

    let mut body = col()
        .w_full()
        .min_w(0.0)
        .gap(sp(3.0))
        .child(compare_branch_card(
            "Main",
            main_id,
            main_view.as_ref(),
            main_title,
            main_model,
            main_status,
            main_diff,
            t,
        ))
        .child(compare_branch_card(
            "Fork",
            fork_id,
            fork_view.as_ref(),
            fork_title,
            fork_model,
            fork_status,
            fork_diff,
            t,
        ))
        .child(action_bar(layout, buttons));
    if let Some(reason) = unavailable_reason {
        body = body.child(
            left_rule_strip(
                t.red,
                text(format!("Diff unavailable: {reason}"))
                    .font(text_style(Type::BODY))
                    .color(t.red)
                    .wrap(),
                t,
            )
            .key("compare-unavailable"),
        );
    }
    if !between_diffs.is_empty() {
        body = body.child(
            col()
                .key("compare-between-diffs")
                .w_full()
                .min_w(0.0)
                .gap(sp(2.0))
                .child(
                    text("Changes between fork and main")
                        .font(text_style(Type::CAPTION))
                        .color(t.dim),
                )
                .child(file_diffs(&between_diffs, t)),
        );
    }

    page_shell(layout, "Compare", body, t)
}

pub(crate) fn plan_screen(
    s: &RuneShellState,
    run_id: &RunId,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let run_opt = s.with_workspace(|ws| {
        ws.synced.runs.iter().find(|r| &r.id == run_id).cloned()
    });

    let mut body = col().w_full().min_w(0.0).gap(sp(3.0));

    if let Some(run) = run_opt {
        let mut header_card = col()
            .w_full()
            .min_w(0.0)
            .padding(sp(3.5))
            .gap(sp(2.0))
            .radius(radius::CARD)
            .fill(t.card)
            .border(size::LINE, t.border)
            .child(
                text(&run.title)
                    .font(text_style(Type::SECTION))
                    .color(t.bright)
                    .wrap(),
            );

        let mut meta = row().w_full().min_w(0.0).center_y().gap(sp(2.0));
        meta = meta.child(pieces::pill(run_status_label(&run.status), t));
        if !run.model.is_empty() {
            meta = meta.child(pieces::mono_pill(&run.model, t));
        }
        meta = meta.child(
            text(format!("Turn {}", run.turn))
                .font(text_style(Type::CAPTION))
                .color(t.muted)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        );
        header_card = header_card.child(meta);
        body = body.child(header_card);

        let at_run = heiko_ui_plugin::points::AtRun { run: run.info() };
        let plan_w = if layout.is_phone() {
            (s.screen_width() - sp(8.0)).max(240.0)
        } else {
            (s.screen_width() - size::SIDEBAR - sp(12.0))
                .clamp(320.0, size::THREAD)
        };
        let plugin_plan_fields = crate::plugins::contributions_by(
            s,
            heiko_ui_plugin::points::PLAN,
            &at_run,
        );
        if !plugin_plan_fields.is_empty() {
            let mut extra_plan = col()
                .key("plan-plugin-fields")
                .w_full()
                .min_w(0.0)
                .padding(sp(3.5))
                .gap(sp(2.0))
                .radius(radius::CARD)
                .fill(t.card)
                .border(size::LINE, t.border);
            for (_, field) in plugin_plan_fields {
                extra_plan = extra_plan.child(
                    row()
                        .w_full()
                        .min_w(0.0)
                        .center_y()
                        .justify_between()
                        .gap(sp(2.0))
                        .child(
                            text(&field.name)
                                .font(text_style(Type::LABEL))
                                .color(t.muted),
                        )
                        .child(
                            text(&field.value)
                                .font(text_style(Type::CONTROL))
                                .color(t.text)
                                .truncate(),
                        ),
                );
            }
            body = body.child(extra_plan);
        }
        for step_el in crate::plugins::drawn_point(
            s,
            heiko_ui_plugin::points::PLAN_STEPS,
            &at_run,
            plan_w,
        ) {
            body = body.child(step_el);
        }

        if !run.plan.is_empty() {
            let mut plan_card = col()
                .w_full()
                .min_w(0.0)
                .padding(sp(3.5))
                .gap(sp(2.0))
                .radius(radius::CARD)
                .fill(t.card)
                .border(size::LINE, t.border)
                .child(
                    text("Run plan")
                        .font(text_style(Type::CAPTION))
                        .color(t.dim),
                );
            for field in &run.plan {
                let mut field_row = row()
                    .w_full()
                    .min_w(0.0)
                    .center_y()
                    .justify_between()
                    .gap(sp(2.0))
                    .child(
                        text(&field.name)
                            .font(text_style(Type::LABEL))
                            .color(t.muted),
                    )
                    .child(
                        text(&field.value)
                            .font(text_style(Type::BODY))
                            .color(t.text)
                            .truncate()
                            .grow(1.0)
                            .min_w(0.0),
                    );
                if let Some(by) = &field.set_by {
                    field_row = field_row.child(pieces::mono_pill(by, t));
                }
                plan_card = plan_card.child(field_row);
            }
            body = body.child(plan_card);
        }

        let steps: Vec<(String, String)> = run
            .items
            .iter()
            .filter_map(|item| match item {
                Item::User(msg) if !msg.trim().is_empty() => {
                    Some(("Prompt".to_owned(), msg.trim().to_owned()))
                }
                Item::Text(msg) if !msg.trim().is_empty() => {
                    Some(("Plan".to_owned(), msg.trim().to_owned()))
                }
                Item::Tool(card) => Some((
                    card.tool.clone(),
                    if card.summary.is_empty() {
                        card.call_id.clone()
                    } else {
                        card.summary.clone()
                    },
                )),
                _ => None,
            })
            .take(6)
            .collect();

        if !steps.is_empty() {
            let mut steps_card = col()
                .w_full()
                .min_w(0.0)
                .padding(sp(3.5))
                .gap(sp(2.0))
                .radius(radius::CARD)
                .fill(t.card)
                .border(size::LINE, t.border)
                .child(
                    text("Steps & messages")
                        .font(text_style(Type::CAPTION))
                        .color(t.dim),
                );
            for (kind, summary) in steps {
                steps_card = steps_card.child(
                    col()
                        .w_full()
                        .min_w(0.0)
                        .gap(sp(0.75))
                        .child(
                            text(kind)
                                .font(text_style(Type::CAPTION))
                                .color(t.muted),
                        )
                        .child(
                            text(summary)
                                .font(text_style(Type::BODY))
                                .color(t.text_soft)
                                .wrap(),
                        ),
                );
            }
            body = body.child(steps_card);
        } else if run.plan.is_empty() {
            body = body.child(
                col()
                    .w_full()
                    .min_w(0.0)
                    .padding(sp(3.5))
                    .radius(radius::CARD)
                    .fill(t.card)
                    .border(size::LINE, t.border)
                    .child(
                        text("No plan steps recorded yet.")
                            .font(text_style(Type::BODY))
                            .color(t.muted)
                            .wrap(),
                    ),
            );
        }
    } else {
        body = body.child(
            col()
                .w_full()
                .min_w(0.0)
                .padding(sp(3.5))
                .radius(radius::CARD)
                .fill(t.card)
                .border(size::LINE, t.border)
                .child(
                    text("No plan available for this run.")
                        .font(text_style(Type::BODY))
                        .color(t.muted)
                        .wrap(),
                ),
        );
    }

    let sz = button_size(layout);
    let approve_run_id = run_id.clone();
    let back_run_id = run_id.clone();

    let buttons = vec![
        pieces::btn("Approve plan", BtnKind::Primary, sz, t)
            .key("plan-approve-btn")
            .focusable(true)
            .on_press(move |state: &mut RuneShellState| {
                let model = active_model_choice(state);
                state.pending_workspace_events.push(WorkspaceEvent::Say {
                    run: approve_run_id.clone(),
                    text: "Approve the plan and proceed.".to_owned(),
                    model,
                    images: Vec::new(),
                    request: None,
                    class_a: None,
                });
            }),
        pieces::btn("Back to run", BtnKind::Secondary, sz, t)
            .key("plan-back-run-btn")
            .focusable(true)
            .on_press(move |state: &mut RuneShellState| {
                state.navigate_workspace(Route::Run(back_run_id.clone()));
            }),
    ];

    body = body.child(action_bar(layout, buttons));

    page_shell(layout, "Plan", body, t)
}

fn card(t: &Theme) -> El {
    col()
        .w_full()
        .min_w(0.0)
        .padding(sp(3.5))
        .gap(sp(2.0))
        .radius(radius::CARD)
        .fill(t.card)
        .border(size::LINE, t.border)
}

/// The four steps, the one the stage is at bright, those behind it green.
fn ship_steps(stage: Stage, t: &Theme) -> El {
    let at = stage.step();
    let mut steps = row()
        .key("ship-steps")
        .role("list")
        .label(format!(
            "{} of {}",
            at.min(STEPS.len() - 1) + 1,
            STEPS.len()
        ))
        .min_w(0.0)
        .center_y()
        .gap(sp(2.0));
    for (n, name) in STEPS.iter().enumerate() {
        if n > 0 {
            steps = steps
                .child(text("/").font(text_style(Type::LABEL)).color(t.dim));
        }
        let color = match n.cmp(&at) {
            std::cmp::Ordering::Less => t.green,
            std::cmp::Ordering::Equal => t.bright,
            std::cmp::Ordering::Greater => t.dim,
        };
        steps = steps.child(
            text(format!("{} {name}", n + 1))
                .key(format!("ship-step-{n}"))
                .font(text_style(Type::LABEL))
                .color(color),
        );
    }
    steps
}

fn freshness_display(freshness: &Freshness, t: &Theme) -> (String, Color) {
    match freshness {
        Freshness::Current => ("current".to_owned(), t.green),
        Freshness::Stale { now } => {
            (format!("stale, now {}", short(now)), t.change)
        }
        Freshness::Unknown => ("revision unknown".to_owned(), t.dim),
    }
}

fn validation_row(n: usize, validation: &Validation, t: &Theme) -> El {
    let (outcome, outcome_color) = match validation.kind {
        ValidationKind::Tests => {
            (validation.summary.clone().unwrap_or_default(), t.text_soft)
        }
        ValidationKind::Checks => {
            let (label, color) = checks_display(validation.outcome, t);
            (label.trim_start_matches("Checks: ").to_owned(), color)
        }
    };
    let (fresh, fresh_color) = freshness_display(&validation.freshness, t);
    let on = validation
        .on
        .as_deref()
        .map_or_else(|| "-".to_owned(), |on| short(on).to_owned());
    row()
        .key(format!("ship-validation-{n}"))
        .role("row")
        .label(format!(
            "{} {} {outcome} on {on}, {fresh}",
            validation.repo,
            validation.kind.label()
        ))
        .w_full()
        .min_w(0.0)
        .center_y()
        .gap(sp(3.0))
        .py(sp(1.0))
        .border_sides([0.0, 0.0, size::LINE, 0.0], t.hairline)
        .child(
            text(&validation.repo)
                .font(text_style(Type::PATH))
                .color(t.accent_text)
                .w(140.0)
                .truncate(),
        )
        .child(
            text(validation.kind.label())
                .font(text_style(Type::LABEL))
                .color(t.dim)
                .w(64.0),
        )
        .child(
            text(outcome)
                .font(text_style(Type::BODY))
                .color(outcome_color)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            text(format!("on {on}"))
                .font(text_style(Type::COUNT))
                .color(t.text_soft),
        )
        .child(
            text(fresh)
                .key(format!("ship-freshness-{n}"))
                .font(text_style(Type::CAPTION))
                .color(fresh_color),
        )
}

fn ship_button(
    run_id: &RunId,
    intent: ShipIntent,
    stage: Stage,
    primary: bool,
    sz: BtnSize,
    t: &Theme,
) -> El {
    let key = match intent {
        ShipIntent::Write => "ship-write",
        ShipIntent::Open => "ship-open",
        ShipIntent::Merge => "ship-merge",
    };
    let kind = if primary {
        BtnKind::Primary
    } else {
        BtnKind::Secondary
    };
    let run = run_id.clone();
    pieces::btn(intent.label(stage), kind, sz, t)
        .key(key)
        .focusable(true)
        .on_press(move |state: &mut RuneShellState| {
            state.update_workspace(|ws| ((), ws.ship(&run, intent)));
        })
}

/// A run's Review & ship screen (ADR 0082): where its work stands from
/// review to merge, the validation bound to the revision it ran on, and
/// the one next step.
/// A repository's name as shown: its short name, else `owner/name`.
fn shown_name<'a>(name: &'a str, repo: &'a str) -> &'a str {
    if name.is_empty() { repo } else { name }
}

/// One repository's pull request on the pull request screen.
struct PrCardRepo<'a> {
    repo: &'a str,
    name: &'a str,
    head: &'a str,
    base: &'a str,
    state: Option<(String, Color)>,
}

/// `repo`'s pull request in full (issue #104): where it goes, its
/// title and its whole description, as fields while it can be opened.
fn pr_text_card(
    s: &RuneShellState,
    run: &RunId,
    repo: PrCardRepo<'_>,
    editable: bool,
    t: &Theme,
) -> El {
    let (title, body) = s
        .with_workspace(|ws| ws.pull_request_text(run, repo.repo))
        .unwrap_or_default();
    let mut where_row = row()
        .w_full()
        .min_w(0.0)
        .center_y()
        .justify_between()
        .gap(sp(2.0))
        .child(
            text(format!("{} ({} -> {})", repo.name, repo.head, repo.base))
                .key(format!("pr-where-{}", repo.repo))
                .font(text_style(Type::PATH))
                .color(t.accent_text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        );
    if let Some((state, color)) = repo.state {
        where_row = where_row
            .child(text(state).font(text_style(Type::CAPTION)).color(color));
    }
    let mut card = col()
        .w_full()
        .min_w(0.0)
        .padding(sp(3.5))
        .gap(sp(2.0))
        .radius(radius::CARD)
        .fill(t.card)
        .border(size::LINE, t.border)
        .child(where_row);
    if !editable {
        card = card
            .child(
                text(title)
                    .key(format!("pr-title-{}", repo.repo))
                    .font(text_style(Type::BODY))
                    .color(t.bright)
                    .wrap(),
            )
            .child(hairline(t.hairline).w_full());
        if !body.is_empty() {
            card = card.child(
                text(body)
                    .key(format!("pr-body-{}", repo.repo))
                    .font(text_style(Type::BODY))
                    .color(t.text)
                    .wrap(),
            );
        }
        return card;
    }
    let key = (run.clone(), repo.repo.to_owned());
    let stored = s.pr_inputs.get(&key);
    let title_edit = stored.map_or_else(
        || TextEdit::new(title.clone()),
        |input| input.title.clone(),
    );
    let body_edit = stored.map_or_else(
        || TextEdit::new(body.clone()),
        |input| input.body.clone(),
    );
    let field = |edit: &TextEdit, which: &'static str, single: bool| {
        let (run, repo_id) = (run.clone(), repo.repo.to_owned());
        let (run2, repo2) = (run.clone(), repo_id.clone());
        let mut input = text_input(edit, text_style(Type::BODY))
            .key(format!("pr-{which}-{repo_id}"))
            .color(t.text)
            .placeholder(if single { "Title" } else { "Description" }, t.dim)
            .w_full()
            .min_w(0.0)
            .padding(sp(2.0))
            .radius(radius::CARD)
            .border(size::LINE, t.border)
            .on_edit(edit_access(move |s: &mut RuneShellState| {
                let input = s.pr_input(&run, &repo_id);
                if single {
                    &mut input.title
                } else {
                    &mut input.body
                }
            }))
            .on_input_change(move |s: &mut RuneShellState, _tx| {
                s.sync_pr_input(&run2, &repo2);
            });
        if single {
            input = input.single_line();
        }
        input
    };
    card.child(field(&title_edit, "title", true))
        .child(field(&body_edit, "body", false))
}

pub(crate) fn pull_request_screen(
    s: &RuneShellState,
    run_id: &RunId,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let (run_title, pr_opt, view) = s.with_workspace(|ws| {
        let title = ws
            .synced
            .runs
            .iter()
            .find(|r| &r.id == run_id)
            .map(|r| r.title.clone())
            .unwrap_or_else(|| "Run".to_owned());
        let pr = ws.synced.pull_requests.get(run_id).cloned();
        (title, pr, ws.review_ship(run_id))
    });

    let sz = button_size(layout);
    let mut body = col().w_full().min_w(0.0).gap(sp(3.0));

    let display_title = pr_opt
        .as_ref()
        .map(|pr| pr.title.clone())
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| run_title.clone());
    let mut header = col()
        .key("ship-header")
        .w_full()
        .min_w(0.0)
        .gap(sp(2.0))
        .child(
            text(&display_title)
                .font(text_style(Type::SECTION))
                .color(t.bright)
                .wrap(),
        );
    if let Some(pr) = &pr_opt {
        let repo_display = if pr.repo_name.is_empty() {
            pr.repo.as_str()
        } else {
            pr.repo_name.as_str()
        };
        header = header.child(
            text(format!("{repo_display} ({} -> {})", pr.head, pr.base))
                .font(text_style(Type::PATH))
                .color(t.accent_text)
                .wrap(),
        );
    }
    // The steps take a phone's width, so where the work stands goes on
    // its own line below them.
    header = header.child(ship_steps(view.stage, t));
    let mut stage_row =
        row().w_full().min_w(0.0).center_y().gap(sp(3.0)).child(
            text(view.stage.label())
                .key("ship-stage")
                .font(text_style(Type::LABEL))
                .color(match view.stage {
                    Stage::Ready | Stage::Merged => t.green,
                    Stage::Failed | Stage::Closed => t.red,
                    _ => t.text_soft,
                }),
        );
    if let Some(pr) = &pr_opt
        && let PrState::Opened { review, .. } = &pr.state
    {
        stage_row = stage_row.child(
            text(review_display(*review))
                .font(text_style(Type::CAPTION))
                .color(t.muted)
                .truncate()
                .min_w(0.0),
        );
    }
    header = header.child(stage_row);
    if let Some(pr) = &pr_opt
        && !pr.summary.is_empty()
    {
        header = header.child(
            text(&pr.summary)
                .font(text_style(Type::BODY))
                .color(t.text_soft)
                .wrap(),
        );
    }
    body = body.child(header);

    if let Some(error) = &view.error {
        body = body.child(left_rule_strip(
            t.red,
            text(error)
                .key("ship-error")
                .font(text_style(Type::BODY))
                .color(t.red)
                .wrap(),
            t,
        ));
    }
    if !view.blockers.is_empty() {
        let mut list =
            col().key("ship-blockers").w_full().min_w(0.0).gap(sp(1.0));
        for (n, blocker) in view.blockers.iter().enumerate() {
            list = list.child(
                text(blocker)
                    .key(format!("ship-blocker-{n}"))
                    .font(text_style(Type::BODY))
                    .color(t.text_soft)
                    .wrap(),
            );
        }
        body = body.child(left_rule_strip(t.change, list, t));
    }

    if !view.validations.is_empty() {
        let mut validation = col()
            .key("ship-validation")
            .w_full()
            .min_w(0.0)
            .gap(sp(1.0))
            .child(pieces::sub_heading("Validation", t));
        for (n, item) in view.validations.iter().enumerate() {
            validation = validation.child(validation_row(n, item, t));
        }
        body = body.child(validation);
    }

    // Each pull request in full, as opening sends it, then the commits;
    // they follow the actions, which stay in reach on a phone (#104).
    let mut details: Vec<El> = Vec::new();
    if let Some(pr) = &pr_opt {
        let editable = s.with_workspace(|ws| ws.can_edit_pull_request(run_id));
        details.push(pr_text_card(
            s,
            run_id,
            PrCardRepo {
                repo: &pr.repo,
                name: shown_name(&pr.repo_name, &pr.repo),
                head: &pr.head,
                base: &pr.base,
                state: None,
            },
            editable,
            t,
        ));
        for sib in &pr.siblings {
            details.push(pr_text_card(
                s,
                run_id,
                PrCardRepo {
                    repo: &sib.repo,
                    name: shown_name(&sib.repo_name, &sib.repo),
                    head: &sib.head,
                    base: &sib.base,
                    state: Some(pr_state_badge(&sib.state, t)),
                },
                editable,
                t,
            ));
        }
        if !pr.commits.is_empty() {
            let mut commits_card = card(t).child(
                text(format!("Commits ({})", pr.commits.len()))
                    .font(text_style(Type::CAPTION))
                    .color(t.dim),
            );
            for commit in &pr.commits {
                commits_card = commits_card.child(commit_row(commit, t));
            }
            details.push(commits_card);
        }
    }

    let mut buttons: Vec<El> = view
        .actions
        .iter()
        .enumerate()
        .map(|(n, intent)| {
            ship_button(run_id, *intent, view.stage, n == 0, sz, t)
        })
        .collect();
    if let Some((_, url)) =
        pr_opt.as_ref().and_then(|pr| pr.state.number_and_url())
        && !url.is_empty()
    {
        let gh_url = url.to_owned();
        buttons.push(
            pieces::btn("Open on GitHub", BtnKind::Secondary, sz, t)
                .key("pr-github-btn")
                .focusable(true)
                .on_press(move |state: &mut RuneShellState| {
                    state.push_desktop_action(DesktopAction::OpenUrl(
                        gh_url.clone(),
                    ));
                }),
        );
    }
    let back_run_id = run_id.clone();
    buttons.push(
        pieces::btn("Back to run", BtnKind::Secondary, sz, t)
            .key("pr-back-run-btn")
            .focusable(true)
            .on_press(move |state: &mut RuneShellState| {
                state.navigate_workspace(Route::Run(back_run_id.clone()));
            }),
    );

    body = body.child(action_bar(layout, buttons)).children(details);
    page_shell(layout, "Review & ship", body, t)
}

/// Native mutation-controls adapter for the Luau Review & ship screen (#356):
/// renders only the ship action buttons (`ship-write` / `ship-open` /
/// `ship-merge`) and editable draft title/description cards when the draft
/// can still be edited.
pub(crate) fn pull_request_mutation_controls(
    s: &RuneShellState,
    run_id: &RunId,
    layout: ShellLayout,
    t: &Theme,
) -> Option<El> {
    let (pr_opt, view, editable) = s.with_workspace(|ws| {
        let pr = ws.synced.pull_requests.get(run_id).cloned();
        let view = ws.review_ship(run_id);
        let editable = ws.can_edit_pull_request(run_id);
        (pr, view, editable)
    });

    let sz = button_size(layout);
    let buttons: Vec<El> = view
        .actions
        .iter()
        .enumerate()
        .map(|(n, intent)| {
            ship_button(run_id, *intent, view.stage, n == 0, sz, t)
        })
        .collect();

    let mut cards: Vec<El> = Vec::new();
    if editable && let Some(pr) = &pr_opt {
        if !pr.repo.is_empty() {
            cards.push(pr_text_card(
                s,
                run_id,
                PrCardRepo {
                    repo: &pr.repo,
                    name: shown_name(&pr.repo_name, &pr.repo),
                    head: &pr.head,
                    base: &pr.base,
                    state: None,
                },
                true,
                t,
            ));
        }
        for sib in &pr.siblings {
            cards.push(pr_text_card(
                s,
                run_id,
                PrCardRepo {
                    repo: &sib.repo,
                    name: shown_name(&sib.repo_name, &sib.repo),
                    head: &sib.head,
                    base: &sib.base,
                    state: Some(pr_state_badge(&sib.state, t)),
                },
                true,
                t,
            ));
        }
    }

    if buttons.is_empty() && cards.is_empty() {
        return None;
    }

    let mut root = col()
        .key("review-ship-controls")
        .w_full()
        .min_w(0.0)
        .gap(sp(3.0));
    if !buttons.is_empty() {
        root = root.child(action_bar(layout, buttons));
    }
    if !cards.is_empty() {
        root = root.children(cards);
    }
    Some(root)
}
