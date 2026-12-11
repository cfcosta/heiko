//! Flat-printed project **Workspace** screen (ADR 0057, ADR 0075, ADR 0078 §6).
//!
//! Surfaces a project's integrated workspace across all active and in-review
//! top-level runs with zero VCS jargon:
//! - Header strip with repo/sync stamp, underlined secondary actions, and
//!   contextual primary action (`Resolve with agent`, `Move to <run>`, or
//!   `Open terminal`).
//! - Left converging run rail (`Your changes`, include/exclude toggles, run
//!   standing, after-turn move slips, and bottom `main` anchor).
//! - Right priority-ordered contextual surface:
//!   1. `Conflicts` (2 pt red left rule, zero amber/orange fills)
//!   2. `Your changes` (inline diff, 1-line summary, target run picker,
//!      `Move to <run>`, `Start new run`, `Discard`, and sibling-dependency
//!      fork prompt)
//!   3. `Combined changes from main` (repo/run filters, per-file run
//!      attribution, and on-demand inline `FileDiff` expansion)

use std::collections::BTreeSet;

use heiko_agent::tool::RunId;
use heiko_ui_data::diff::ChangeKind;
use heiko_ui_kit_rune::{
    assets::{Icon, icon},
    components,
    diff::{path_label, split_display_path, unified_diff},
    pieces::{self, BtnKind, BtnSize},
    theme::{
        IconSize,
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
use heiko_ui_plugin::ProjectId;
use heiko_ui_state::{
    project_workspace::{
        CombinedDiffLoadState,
        ProjectWorkspaceCombinedFile,
        ProjectWorkspaceConflict,
        ProjectWorkspaceDirtyFile,
        ProjectWorkspaceIntent,
        ProjectWorkspaceOmittedFile,
        ProjectWorkspaceRun,
        ProjectWorkspaceRunRow,
        ProjectWorkspaceSnapshot,
        ProjectWorkspaceSurface,
        ProjectWorkspaceViewModel,
        ProjectWorkspaceViewState,
        WorkspaceDependencyBlock,
        WorkspaceExtractOutcome,
        WorkspaceMoveFeedback,
        WorkspaceOriginSync,
        WorkspacePrimaryAction,
        WorkspaceRunStatus,
    },
    route::Route,
};
use rune::{
    Color,
    Cursor,
    El,
    ScrollSpec,
    col,
    edit_access,
    el,
    hairline,
    row,
    text,
    text_input,
    tok,
};

use crate::state::{
    RunStatus,
    RuneShellState,
    ShellAction,
    ShellLayout,
    ShellRoute,
    resolve_workspace_project_id,
};

/// Renders the project's **Workspace** screen for desktop, narrow, and phone
/// viewports.
pub(crate) fn workspace_screen(
    s: &RuneShellState,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let vm = view_model_for(s);
    let is_phone = layout.is_phone();

    let header = render_header(s, &vm, layout, t);

    if vm.surface == ProjectWorkspaceSurface::EmptyNoRepos {
        let pad_x = if is_phone { sp(4.0) } else { sp(6.0) };
        return col()
            .key("workspace-screen")
            .w_full()
            .h_full()
            .min_w(0.0)
            .min_h(0.0)
            .child(header)
            .child(render_empty_no_repos(&vm, pad_x, is_phone, t));
    }

    if is_phone {
        let mut stack = col()
            .w_full()
            .min_w(0.0)
            .px(sp(4.0))
            .py(sp(3.5))
            .gap(sp(4.0));

        if let Some(notice) =
            vm.last_notice.as_deref().filter(|n| !n.is_empty())
        {
            stack = stack.child(render_notice_strip(notice, t));
        }
        if !vm.repo_errors.is_empty() {
            stack = stack.child(render_repo_errors_banner(&vm.repo_errors, t));
        }
        if !vm.omitted_large_files.is_empty() {
            let has_dirty = !vm.dirty_files.is_empty()
                || vm.user_commits_above_megamerge > 0;
            stack = stack.child(render_omitted_files_banner(
                &vm.omitted_large_files,
                has_dirty,
                t,
            ));
        }
        if let Some(feedback) = &vm.move_feedback {
            stack =
                stack.child(render_move_feedback_strip(feedback, &vm.runs, t));
        }
        if let Some(outcome) = &vm.extract_outcome {
            stack = stack.child(render_extract_outcome_strip(outcome, t));
        }

        // On 390×844 phone screens, keep urgent action surfaces (`Conflicts`
        // and `YourChanges`) immediately above the fold, and keep the run rail
        // above `CombinedDiff` when clean (including mid-turn `queued` slips).
        match vm.surface {
            ProjectWorkspaceSurface::Conflicts => {
                stack = stack
                    .child(render_conflicts_surface(&vm, true, t))
                    .child(hairline(t.hairline).w_full())
                    .child(render_run_rail(&vm, true, true, t))
                    .child(hairline(t.hairline).w_full())
                    .child(render_main_anchor(&vm.origin_sync, t));
            }
            ProjectWorkspaceSurface::YourChanges => {
                stack = stack
                    .child(render_your_changes_surface(s, &vm, true, t))
                    .child(hairline(t.hairline).w_full())
                    .child(render_run_rail(&vm, true, false, t))
                    .child(hairline(t.hairline).w_full())
                    .child(render_main_anchor(&vm.origin_sync, t));
            }
            ProjectWorkspaceSurface::CombinedDiff
            | ProjectWorkspaceSurface::EmptyNoRepos => {
                stack = stack
                    .child(render_run_rail(&vm, true, true, t))
                    .child(hairline(t.hairline).w_full())
                    .child(render_main_anchor(&vm.origin_sync, t))
                    .child(hairline(t.hairline).w_full())
                    .child(render_combined_diff_surface(&vm, true, t));
            }
        }

        return col()
            .key("workspace-screen")
            .w_full()
            .h_full()
            .min_w(0.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(header)
            .child(stack);
    }

    let rail_width = if layout == ShellLayout::Desktop {
        304.0
    } else {
        252.0
    };

    let left_column = col()
        .key("ws-left-rail")
        .w(rail_width)
        .h_full()
        .shrink_by(0.0)
        .min_h(0.0)
        .border_sides([0.0, size::LINE, 0.0, 0.0], t.hairline)
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .px(sp(4.0))
                .py(sp(4.0))
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(render_run_rail(&vm, false, true, t)),
        )
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .px(sp(4.0))
                .py(sp(2.75))
                .border_sides([size::LINE, 0.0, 0.0, 0.0], t.hairline)
                .child(render_main_anchor(&vm.origin_sync, t)),
        );

    let mut right_inner = col()
        .w_full()
        .min_w(0.0)
        .px(sp(5.5))
        .py(sp(4.5))
        .gap(sp(4.0));

    if let Some(notice) = vm.last_notice.as_deref().filter(|n| !n.is_empty()) {
        right_inner = right_inner.child(render_notice_strip(notice, t));
    }
    if !vm.repo_errors.is_empty() {
        right_inner =
            right_inner.child(render_repo_errors_banner(&vm.repo_errors, t));
    }
    if !vm.omitted_large_files.is_empty() {
        let has_dirty =
            !vm.dirty_files.is_empty() || vm.user_commits_above_megamerge > 0;
        right_inner = right_inner.child(render_omitted_files_banner(
            &vm.omitted_large_files,
            has_dirty,
            t,
        ));
    }
    if let Some(feedback) = &vm.move_feedback {
        right_inner = right_inner
            .child(render_move_feedback_strip(feedback, &vm.runs, t));
    }
    if let Some(outcome) = &vm.extract_outcome {
        right_inner =
            right_inner.child(render_extract_outcome_strip(outcome, t));
    }

    let surface_el = match vm.surface {
        ProjectWorkspaceSurface::Conflicts => {
            render_conflicts_surface(&vm, false, t)
        }
        ProjectWorkspaceSurface::YourChanges => {
            render_your_changes_surface(s, &vm, false, t)
        }
        ProjectWorkspaceSurface::CombinedDiff
        | ProjectWorkspaceSurface::EmptyNoRepos => {
            render_combined_diff_surface(&vm, false, t)
        }
    };
    right_inner = right_inner.child(surface_el);

    let right_column = col()
        .key("ws-right-surface")
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(right_inner);

    col()
        .key("workspace-screen")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .child(header)
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .child(left_column)
                .child(right_column),
        )
}

fn view_model_for(s: &RuneShellState) -> ProjectWorkspaceViewModel {
    if s.workspace_backed {
        return s.with_workspace(|ws| {
            let Some(proj_id) = resolve_workspace_project_id(ws) else {
                return ProjectWorkspaceViewState::default().view_model(None);
            };
            if let Some(snap) = ws.project_workspace(&proj_id) {
                match ws.project_workspace_view(&proj_id) {
                    Some(view) => view.view_model(Some(snap)),
                    None => ProjectWorkspaceViewState::default()
                        .view_model(Some(snap)),
                }
            } else {
                // Before the first backend snapshot arrives, derive repo names
                // from the project catalog so the screen never flashes empty
                // when repositories are already listed.
                let repo_names: Vec<String> = ws
                    .synced
                    .catalog
                    .repos_of(&proj_id)
                    .into_iter()
                    .map(|r| r.name.clone())
                    .collect();
                if repo_names.is_empty() {
                    ProjectWorkspaceViewState::default().view_model(None)
                } else {
                    ProjectWorkspaceViewState::loading_view_model(
                        proj_id, repo_names,
                    )
                }
            }
        });
    }

    // Standalone sample preview (`RuneShellState::sample()`).
    let project_id = s
        .selected_project
        .clone()
        .or_else(|| s.projects.first().map(|p| p.id.clone()))
        .unwrap_or_else(|| "heiko".to_owned());
    let repo_names: Vec<String> = s
        .repositories
        .iter()
        .map(|repo| repo.name.clone())
        .collect();
    let runs: Vec<ProjectWorkspaceRun> = s
        .runs
        .iter()
        .filter(|run| {
            run.parent_id.is_none()
                && (run.project_id == project_id || run.project_id.is_empty())
        })
        .map(|run| ProjectWorkspaceRun {
            run: RunId(run.id.as_str().into()),
            title: run.title.clone(),
            status: WorkspaceRunStatus::InProgress,
            running: run.status == RunStatus::Running,
            excluded: false,
            touched_repos: vec![run.repository.clone()],
            conflicted: false,
        })
        .collect();
    let first_repo = repo_names
        .first()
        .cloned()
        .unwrap_or_else(|| "heiko".to_owned());
    let first_run = runs.first().map(|r| r.run.clone());
    let combined_files = if repo_names.is_empty() {
        Vec::new()
    } else {
        vec![ProjectWorkspaceCombinedFile {
            repo: first_repo,
            path: "crates/heiko-ui-rune/src/shell.rs".to_owned(),
            kind: ChangeKind::Modified,
            added: 24,
            removed: 4,
            touched_by: first_run.into_iter().collect(),
        }]
    };
    let snap = ProjectWorkspaceSnapshot {
        project: ProjectId::from(project_id),
        revision: 1,
        repo_names,
        runs,
        combined_files,
        ..Default::default()
    };
    ProjectWorkspaceViewState::default().view_model(Some(&snap))
}

fn truncate_label(raw: &str, max_chars: usize) -> String {
    let count = raw.chars().count();
    if count <= max_chars {
        raw.to_owned()
    } else {
        let head: String =
            raw.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{head}\u{2026}")
    }
}

fn run_title_for<'a>(
    runs: &'a [ProjectWorkspaceRunRow],
    run_id: &'a RunId,
) -> &'a str {
    runs.iter()
        .find(|row| &row.run == run_id)
        .map(|row| row.title.as_str())
        .filter(|title| !title.is_empty())
        .unwrap_or(run_id.0.as_ref())
}

// ── Header strip ──────────────────────────────────────────────────────────────

fn render_header(
    _s: &RuneShellState,
    vm: &ProjectWorkspaceViewModel,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let is_phone = layout.is_phone();
    let pad_x = if is_phone { sp(4.0) } else { sp(5.5) };
    let pad_y = if is_phone { sp(3.5) } else { sp(4.0) };

    let mut title_col = col()
        .min_w(0.0)
        .gap(sp(1.0))
        .child(pieces::page_title("Workspace", is_phone, t));
    if !is_phone {
        title_col = title_col.grow(1.0);
    }

    if !vm.repo_names.is_empty() {
        let sync_exception = if vm.origin_sync.up_to_date
            && vm.origin_sync.behind_commits == 0
        {
            None
        } else if vm.origin_sync.behind_commits > 0 {
            Some(format!("{} behind main", vm.origin_sync.behind_commits))
        } else {
            Some("updates on main".to_owned())
        };

        let mut stamp_row = row()
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .center_y()
            .gap(sp(1.5));
        for (idx, repo_name) in vm.repo_names.iter().enumerate() {
            if idx > 0 {
                stamp_row = stamp_row.child(
                    text("\u{00b7}")
                        .font(text_style(Type::CAPTION))
                        .color(t.dim),
                );
            }
            stamp_row = stamp_row.child(
                text(repo_name.clone())
                    .font(text_style(Type::CAPTION))
                    .color(t.text_soft),
            );
        }
        if let Some(sync_label) = sync_exception {
            stamp_row = stamp_row
                .child(
                    text("\u{00b7}")
                        .font(text_style(Type::CAPTION))
                        .color(t.dim),
                )
                .child(
                    text(sync_label)
                        .font(text_style(Type::CAPTION))
                        .color(t.accent_text),
                );
        }

        title_col = title_col.child(stamp_row);
    }

    let mut actions = row().min_w(0.0).flex_wrap().center_y().gap(sp(2.5));

    if vm.surface != ProjectWorkspaceSurface::EmptyNoRepos && vm.snapshot_loaded
    {
        actions = actions.child(
            pieces::word("Update from main", t)
                .key("ws-btn-update-main")
                .role("button")
                .label("Update from main")
                .focusable(true)
                .on_press(|state: &mut RuneShellState| {
                    state.dispatch_project_workspace(
                        ProjectWorkspaceIntent::ClickUpdateFromMain,
                    );
                }),
        );

        // On `Conflicts`, each conflicted file already carries its own
        // file-specific `Open in editor` action directly below.
        // On `YourChanges`, each dirty file carries an exact-file `Open in editor`
        // action, so the header action explicitly opens the project.
        if !is_phone && vm.surface != ProjectWorkspaceSurface::Conflicts {
            let (open_label, editor_target) =
                if vm.surface == ProjectWorkspaceSurface::YourChanges {
                    ("Open project in editor", None)
                } else {
                    ("Open in editor", vm.selected_file.clone())
                };
            actions = actions.child(
                pieces::word(open_label, t)
                    .key("ws-btn-open-editor")
                    .role("button")
                    .label(open_label)
                    .focusable(true)
                    .on_press(move |state: &mut RuneShellState| {
                        state.dispatch_project_workspace(
                            ProjectWorkspaceIntent::ClickOpenInEditor {
                                file: editor_target.clone(),
                            },
                        );
                    }),
            );
        }

        if let Some(primary) = vm.primary_action {
            let btn_sz = if is_phone {
                BtnSize::Base
            } else {
                BtnSize::Medium
            };
            let multi_repo = vm.repo_names.len() > 1;
            let header_cta = match primary {
                WorkspacePrimaryAction::ResolveConflicts => {
                    Some(if vm.resolving_with_agent {
                        pieces::btn_disabled(
                            "Resolve with agent",
                            BtnKind::Primary,
                            btn_sz,
                            t,
                        )
                        .key("ws-primary-resolve")
                    } else {
                        pieces::btn(
                            "Resolve with agent",
                            BtnKind::Primary,
                            btn_sz,
                            t,
                        )
                        .key("ws-primary-resolve")
                        .focusable(true)
                        .on_press(
                            |state: &mut RuneShellState| {
                                let model = state.active_model_choice();
                                state.dispatch_project_workspace(
                                    ProjectWorkspaceIntent::ClickResolveWithAgent {
                                        model,
                                    },
                                );
                            },
                        )
                    })
                }
                // On `YourChanges`, the filled primary button sits directly in
                // the routing bar (`Move to <run>`), while the desktop header
                // keeps `Open terminal` one click away as a secondary button.
                // Omitted on phone because the host rejects terminal launches.
                WorkspacePrimaryAction::MoveToRun => (!is_phone).then(|| {
                    pieces::btn("Open terminal", BtnKind::Secondary, btn_sz, t)
                        .key("ws-header-terminal")
                        .focusable(true)
                        .on_press(move |state: &mut RuneShellState| {
                            let intent = if multi_repo {
                                ProjectWorkspaceIntent::ToggleTerminalPicker
                            } else {
                                ProjectWorkspaceIntent::ClickOpenTerminal {
                                    repo: None,
                                }
                            };
                            state.dispatch_project_workspace(intent);
                        })
                }),
                // Omitted on phone because the host rejects terminal launches.
                WorkspacePrimaryAction::OpenTerminal => {
                    (!is_phone).then(|| {
                        pieces::btn(
                            "Open terminal",
                            BtnKind::Primary,
                            btn_sz,
                            t,
                        )
                        .key("ws-primary-terminal")
                        .focusable(true)
                        .on_press(
                            move |state: &mut RuneShellState| {
                                let intent = if multi_repo {
                                    ProjectWorkspaceIntent::ToggleTerminalPicker
                                } else {
                                    ProjectWorkspaceIntent::ClickOpenTerminal {
                                        repo: None,
                                    }
                                };
                                state.dispatch_project_workspace(intent);
                            },
                        )
                    })
                }
            };
            if let Some(cta) = header_cta {
                actions = actions.child(cta);
            }
        }
    }

    if is_phone {
        col()
            .key("ws-header")
            .w_full()
            .min_w(0.0)
            .gap(sp(2.5))
            .px(pad_x)
            .py(pad_y)
            .border_sides([0.0, 0.0, size::LINE, 0.0], t.hairline)
            .child(title_col)
            .child(actions)
    } else {
        let top_row = row()
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .center_y()
            .justify_between()
            .gap(sp(3.0))
            .child(title_col)
            .child(actions);

        let mut header_col = col()
            .key("ws-header")
            .w_full()
            .min_w(0.0)
            .gap(sp(2.5))
            .px(pad_x)
            .py(pad_y)
            .border_sides([0.0, 0.0, size::LINE, 0.0], t.hairline)
            .child(top_row);

        if vm.terminal_picker_open && vm.repo_names.len() > 1 {
            header_col =
                header_col.child(render_terminal_picker(&vm.repo_names, t));
        }

        header_col
    }
}

fn render_terminal_picker(repo_names: &[String], t: &Theme) -> El {
    let mut strip = row()
        .key("ws-terminal-picker")
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .gap(sp(1.5))
        .pt(sp(2.0))
        .border_sides([size::LINE, 0.0, 0.0, 0.0], t.hairline)
        .child(
            text("Open terminal in")
                .font(text_style(Type::LABEL))
                .color(t.dim)
                .mr(sp(1.0)),
        );

    for repo in repo_names {
        let target = repo.clone();
        strip = strip.child(
            filter_pill(
                format!("ws-terminal-repo-{repo}"),
                repo.clone(),
                false,
                t,
            )
            .on_press(move |state: &mut RuneShellState| {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickOpenTerminal {
                        repo: Some(target.clone()),
                    },
                );
            }),
        );
    }

    strip
        .child(
            filter_pill(
                "ws-terminal-root".to_owned(),
                "Workspace root".to_owned(),
                false,
                t,
            )
            .on_press(|state: &mut RuneShellState| {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickOpenTerminal { repo: None },
                );
            }),
        )
        .child(
            pieces::word("Cancel", t)
                .key("ws-terminal-cancel")
                .role("button")
                .label("Cancel")
                .focusable(true)
                .ml(sp(1.0))
                .on_press(|state: &mut RuneShellState| {
                    state.dispatch_project_workspace(
                        ProjectWorkspaceIntent::CloseTerminalPicker,
                    );
                }),
        )
}

fn render_notice_strip(notice: &str, t: &Theme) -> El {
    components::left_rule_strip(
        t.accent_text,
        text(notice.to_owned())
            .font(text_style(Type::CONTROL))
            .color(t.text_soft)
            .wrap(),
        t,
    )
    .key("ws-notice")
}

fn format_byte_size(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    const KIB: f64 = 1024.0;
    if bytes as f64 >= MIB {
        format!("{:.1} MiB", bytes as f64 / MIB)
    } else if bytes as f64 >= KIB {
        format!("{:.1} KiB", bytes as f64 / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn render_repo_errors_banner(
    repo_errors: &[(String, String)],
    t: &Theme,
) -> El {
    let mut content = col().w_full().min_w(0.0).gap(sp(1.5)).child(
        row()
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .center_y()
            .justify_between()
            .gap(sp(2.0))
            .child(
                text("Some repositories could not be refreshed")
                    .font(text_style_weighted(Type::CONTROL, Weight::SEMIBOLD))
                    .color(t.red)
                    .wrap(),
            )
            .child(
                pieces::word("Retry", t)
                    .key("ws-btn-retry-refresh")
                    .role("button")
                    .label("Retry")
                    .focusable(true)
                    .on_press(|state: &mut RuneShellState| {
                        state.dispatch_project_workspace(
                            ProjectWorkspaceIntent::RetryRefresh,
                        );
                    }),
            ),
    );
    for (repo, err) in repo_errors {
        content = content.child(
            text(format!("{repo}: {err}"))
                .font(text_style(Type::CAPTION))
                .color(t.text_soft)
                .wrap(),
        );
    }
    components::left_rule_strip(t.red, content, t).key("ws-repo-errors")
}

fn render_omitted_files_banner(
    omitted: &[ProjectWorkspaceOmittedFile],
    has_dirty_files: bool,
    t: &Theme,
) -> El {
    let count = omitted.len();
    let noun = if count == 1 { "file" } else { "files" };
    let explanation = if has_dirty_files {
        "Excluded from Workspace actions because they exceed the size limit. Moving or creating a run will only include the tracked changes below."
    } else {
        "Excluded from Workspace actions because they exceed the size limit."
    };
    let mut content = col()
        .w_full()
        .min_w(0.0)
        .gap(sp(1.25))
        .child(
            text(format!("{count} oversized {noun} excluded"))
                .font(text_style_weighted(Type::CONTROL, Weight::SEMIBOLD))
                .color(t.text)
                .wrap(),
        )
        .child(
            text(explanation)
                .font(text_style(Type::CAPTION))
                .color(t.text_soft)
                .wrap(),
        );
    for file in omitted {
        let display = if file.repo.is_empty() {
            file.path.clone()
        } else {
            format!("{}/{}", file.repo, file.path)
        };
        content = content.child(
            text(format!(
                "{display} ({} > {} limit)",
                format_byte_size(file.size),
                format_byte_size(file.max_size),
            ))
            .font(text_style(Type::CODE))
            .color(t.dim)
            .wrap_anywhere(),
        );
    }
    components::left_rule_strip(t.accent_text, content, t)
        .key("ws-omitted-files")
}

fn render_move_feedback_strip(
    feedback: &WorkspaceMoveFeedback,
    runs: &[ProjectWorkspaceRunRow],
    t: &Theme,
) -> El {
    match feedback {
        WorkspaceMoveFeedback::Pending { target_run } => {
            let target_title = run_title_for(runs, target_run);
            components::left_rule_strip(
                t.accent_text,
                text(format!("Moving changes to {target_title}\u{2026}"))
                    .font(text_style(Type::CONTROL))
                    .color(t.text_soft)
                    .wrap(),
                t,
            )
            .key("ws-move-feedback")
        }
        WorkspaceMoveFeedback::Queued {
            target_run,
            file_count,
        } => {
            let target_title = run_title_for(runs, target_run);
            let noun = if *file_count == 1 { "file" } else { "files" };
            components::left_rule_strip(
                t.accent_text,
                text(format!(
                    "Scheduled to move {file_count} {noun} to {target_title} after this turn."
                ))
                .font(text_style(Type::CONTROL))
                .color(t.text_soft)
                .wrap(),
                t,
            )
            .key("ws-move-feedback")
        }
        WorkspaceMoveFeedback::Applied { target_run } => {
            let target_title = run_title_for(runs, target_run);
            let open_id = target_run.clone();
            components::left_rule_strip(
                t.accent_text,
                row()
                    .w_full()
                    .min_w(0.0)
                    .flex_wrap()
                    .center_y()
                    .justify_between()
                    .gap(sp(2.0))
                    .child(
                        text(format!("Moved changes to {target_title}."))
                            .font(text_style(Type::CONTROL))
                            .color(t.text)
                            .wrap(),
                    )
                    .child(
                        pieces::word("Open run", t)
                            .key("ws-move-open-run")
                            .role("button")
                            .label("Open run")
                            .focusable(true)
                            .on_press(move |state: &mut RuneShellState| {
                                if state.workspace_backed {
                                    state.navigate_workspace(Route::Run(
                                        open_id.clone(),
                                    ));
                                } else {
                                    state.apply(ShellAction::Navigate(
                                        ShellRoute::Run(open_id.0.to_string()),
                                    ));
                                }
                            }),
                    ),
                t,
            )
            .key("ws-move-feedback")
        }
        WorkspaceMoveFeedback::Failed {
            target_run,
            message,
        } => {
            let target_title = run_title_for(runs, target_run);
            components::left_rule_strip(
                t.red,
                text(format!(
                    "Could not move changes to {target_title}: {message}"
                ))
                .font(text_style(Type::CONTROL))
                .color(t.red)
                .wrap(),
                t,
            )
            .key("ws-move-feedback")
        }
    }
}

fn render_extract_outcome_strip(
    outcome: &WorkspaceExtractOutcome,
    t: &Theme,
) -> El {
    match outcome {
        WorkspaceExtractOutcome::Pending => components::left_rule_strip(
            t.accent_text,
            text("Creating run from changes\u{2026}")
                .font(text_style(Type::CONTROL))
                .color(t.text_soft)
                .wrap(),
            t,
        )
        .key("ws-extract-handoff"),
        WorkspaceExtractOutcome::Created {
            run,
            title,
            file_count,
        } => {
            let open_id = run.clone();
            let detail = if *file_count > 0 {
                let noun = if *file_count == 1 { "file" } else { "files" };
                format!(
                    "Created run \"{title}\" with {file_count} {noun} (no agent turn started)."
                )
            } else {
                format!(
                    "Created run \"{title}\" from your changes (no agent turn started)."
                )
            };
            components::left_rule_strip(
                t.accent_text,
                row()
                    .w_full()
                    .min_w(0.0)
                    .flex_wrap()
                    .center_y()
                    .justify_between()
                    .gap(sp(2.0))
                    .child(
                        text(detail)
                            .font(text_style(Type::CONTROL))
                            .color(t.text)
                            .wrap(),
                    )
                    .child(
                        pieces::word("Open run", t)
                            .key("ws-extract-open-run")
                            .role("button")
                            .label("Open run")
                            .focusable(true)
                            .on_press(move |state: &mut RuneShellState| {
                                if state.workspace_backed {
                                    state.navigate_workspace(Route::Run(
                                        open_id.clone(),
                                    ));
                                } else {
                                    state.apply(ShellAction::Navigate(
                                        ShellRoute::Run(open_id.0.to_string()),
                                    ));
                                }
                            }),
                    ),
                t,
            )
            .key("ws-extract-handoff")
        }
        WorkspaceExtractOutcome::Failed { message } => {
            components::left_rule_strip(
                t.red,
                text(format!("Could not create run: {message}"))
                    .font(text_style(Type::CONTROL))
                    .color(t.red)
                    .wrap(),
                t,
            )
            .key("ws-extract-handoff")
        }
    }
}

fn render_empty_no_repos(
    vm: &ProjectWorkspaceViewModel,
    pad_x: f32,
    is_phone: bool,
    t: &Theme,
) -> El {
    let mut inner = col()
        .w_full()
        .min_w(0.0)
        .px(pad_x)
        .py(sp(6.0))
        .gap(sp(3.5))
        .items_start();

    if let Some(notice) = vm.last_notice.as_deref().filter(|n| !n.is_empty()) {
        inner = inner.child(render_notice_strip(notice, t));
    }

    inner
        .child(
            text("No repositories in this project yet.")
                .font(text_style(Type::BODY))
                .color(t.text_soft)
                .wrap(),
        )
        .child(
            pieces::btn(
                "Add repositories",
                BtnKind::Primary,
                if is_phone {
                    BtnSize::Base
                } else {
                    BtnSize::Medium
                },
                t,
            )
            .key("ws-empty-add-repos")
            .focusable(true)
            .on_press(|state: &mut RuneShellState| {
                if state.workspace_backed {
                    state.navigate_workspace(Route::Repositories);
                } else {
                    state
                        .apply(ShellAction::Navigate(ShellRoute::Repositories));
                }
            }),
        )
}

// ── Left column: Converging run rail & main anchor ────────────────────────────

fn render_run_rail(
    vm: &ProjectWorkspaceViewModel,
    is_phone: bool,
    show_your_changes_summary: bool,
    t: &Theme,
) -> El {
    let is_dirty =
        !vm.dirty_files.is_empty() || vm.user_commits_above_megamerge > 0;
    let dirty_receipt = if !vm.snapshot_loaded {
        text("loading\u{2026}")
            .font(text_style(Type::CAPTION))
            .color(t.dim)
    } else if is_dirty {
        if vm.dirty_added > 0 || vm.dirty_removed > 0 {
            pieces::change_counts(vm.dirty_added, vm.dirty_removed, t)
        } else {
            text(format!("{} saved", vm.user_commits_above_megamerge))
                .font(text_style(Type::CAPTION))
                .color(t.accent_text)
        }
    } else if !vm.repo_errors.is_empty() {
        text("incomplete")
            .font(text_style(Type::CAPTION))
            .color(t.red)
    } else if !vm.omitted_large_files.is_empty() {
        text("excluded files")
            .font(text_style(Type::CAPTION))
            .color(t.accent_text)
    } else {
        text("clean").font(text_style(Type::CAPTION)).color(t.dim)
    };

    let mut your_changes_left =
        row().grow(1.0).min_w(0.0).center_y().gap(sp(2.0));
    if is_dirty {
        your_changes_left =
            your_changes_left.child(pieces::status_dot(t.accent_text, t));
    }
    your_changes_left = your_changes_left.child(
        text("Your changes")
            .font(if is_dirty {
                text_style_weighted(Type::CONTROL, Weight::SEMIBOLD)
            } else {
                text_style(Type::CONTROL)
            })
            .color(if is_dirty { t.text } else { t.text_soft })
            .truncate()
            .grow(1.0)
            .min_w(0.0),
    );

    let your_changes_row = row()
        .key("ws-rail-your-changes")
        .w_full()
        .min_w(0.0)
        .center_y()
        .justify_between()
        .gap(sp(2.0))
        .child(your_changes_left)
        .child(dirty_receipt);

    let mut section_head = row()
        .w_full()
        .min_w(0.0)
        .center_y()
        .justify_between()
        .gap(sp(2.0))
        .child(
            text("Runs in workspace")
                .font(text_style(Type::LABEL))
                .color(t.dim),
        );
    if vm.included_run_count < vm.runs.len() {
        section_head = section_head.child(
            text(format!("{} of {}", vm.included_run_count, vm.runs.len()))
                .font(text_style(Type::CAPTION))
                .color(t.dim),
        );
    }

    let mut runs_list = col().w_full().min_w(0.0).gap(sp(2.5));
    if vm.runs.is_empty() {
        runs_list = runs_list.child(
            text("No active runs.")
                .font(text_style(Type::CAPTION))
                .color(t.dim),
        );
    } else {
        let multi_repo = vm.repo_names.len() > 1;
        for row_vm in &vm.runs {
            runs_list = runs_list
                .child(render_run_rail_row(row_vm, multi_repo, is_phone, t));
        }
    }

    let mut rail = col().w_full().min_w(0.0).gap(sp(3.0));
    if show_your_changes_summary {
        rail = rail
            .child(your_changes_row)
            .child(hairline(t.hairline).w_full());
    }
    rail.child(section_head).child(runs_list)
}

fn render_run_rail_row(
    row_vm: &ProjectWorkspaceRunRow,
    multi_repo: bool,
    is_phone: bool,
    t: &Theme,
) -> El {
    let included = !row_vm.effective_excluded;
    let toggle_run = row_vm.run.clone();
    let toggle = components::checkbox(included, is_phone, t)
        .key(format!("ws-toggle-run-{}", row_vm.run))
        .label(format!(
            "{} {}",
            if included { "Exclude" } else { "Include" },
            row_vm.title
        ))
        .focusable(true)
        .on_press(move |state: &mut RuneShellState| {
            state.dispatch_project_workspace(
                ProjectWorkspaceIntent::ToggleExclude {
                    run: toggle_run.clone(),
                },
            );
        });

    let open_run_id = row_vm.run.clone();
    let title_ink = if included { t.text } else { t.dim };
    let title_btn = row()
        .key(format!("ws-open-run-{}", row_vm.run))
        .role("button")
        .label(row_vm.title.clone())
        .focusable(true)
        .grow(1.0)
        .min_w(0.0)
        .center_y()
        .cursor(Cursor::Pointer)
        .on_press(move |state: &mut RuneShellState| {
            if state.workspace_backed {
                state.navigate_workspace(Route::Run(open_run_id.clone()));
            } else {
                state.apply(ShellAction::Navigate(ShellRoute::Run(
                    open_run_id.0.to_string(),
                )));
            }
        })
        .child(
            text(&row_vm.title)
                .font(text_style_weighted(Type::CONTROL, Weight::SEMIBOLD))
                .color(title_ink)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        );

    let title_line = row().w_full().min_w(0.0).center_y().child(title_btn);

    let (standing_label, standing_color) = if !included {
        ("excluded", t.dim)
    } else if row_vm.conflicted {
        ("conflicted", t.red)
    } else if row_vm.running {
        ("working", t.green)
    } else {
        let color = match row_vm.status {
            WorkspaceRunStatus::InProgress => t.text_soft,
            WorkspaceRunStatus::InReview => t.accent_text,
        };
        (row_vm.status.label(), color)
    };

    let mut meta_line = row()
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .gap(sp(1.5))
        .child(
            text(standing_label)
                .font(text_style(Type::CAPTION))
                .color(standing_color),
        );

    if multi_repo && !row_vm.touched_repos.is_empty() {
        meta_line = meta_line
            .child(
                text("\u{00b7}")
                    .font(text_style(Type::CAPTION))
                    .color(t.dim),
            )
            .child(
                text(row_vm.touched_repos.join(", "))
                    .font(text_style(Type::CAPTION))
                    .color(t.dim)
                    .truncate(),
            );
    }

    if included && !row_vm.main_conflict_paths.is_empty() {
        let rebase_run = row_vm.run.clone();
        meta_line = meta_line
            .child(
                text("\u{00b7}")
                    .font(text_style(Type::CAPTION))
                    .color(t.dim),
            )
            .child(
                text("conflicts with main")
                    .font(text_style(Type::CAPTION))
                    .color(t.red),
            )
            .child(
                pieces::word("Update & resolve", t)
                    .key(format!("ws-rebase-run-{}", row_vm.run))
                    .role("button")
                    .label("Update & resolve")
                    .focusable(true)
                    .on_press(move |state: &mut RuneShellState| {
                        state.dispatch_project_workspace(
                            ProjectWorkspaceIntent::ClickRebaseConflictedRun {
                                run: rebase_run.clone(),
                            },
                        );
                    }),
            );
    } else if included && row_vm.needs_rebase {
        meta_line = meta_line
            .child(
                text("\u{00b7}")
                    .font(text_style(Type::CAPTION))
                    .color(t.dim),
            )
            .child(
                text("behind main")
                    .font(text_style(Type::CAPTION))
                    .color(t.dim),
            );
    }

    let mut body = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(sp(0.75))
        .child(title_line)
        .child(meta_line);

    if let Some(queued) = &row_vm.queued_route {
        let noun = if queued.file_count == 1 {
            "file"
        } else {
            "files"
        };
        let slip = components::left_rule_strip(
            t.accent_text,
            row()
                .w_full()
                .min_w(0.0)
                .flex_wrap()
                .center_y()
                .justify_between()
                .gap(sp(1.5))
                .child(
                    text(format!(
                        "moving {} {noun} after turn",
                        queued.file_count
                    ))
                    .font(text_style(Type::CAPTION))
                    .color(t.accent_text),
                )
                .child(
                    pieces::word("Cancel", t)
                        .key("ws-cancel-queued")
                        .role("button")
                        .label("Cancel")
                        .focusable(true)
                        .on_press(|state: &mut RuneShellState| {
                            state.dispatch_project_workspace(
                                ProjectWorkspaceIntent::CancelQueuedRoute,
                            );
                        }),
                ),
            t,
        )
        .mt(sp(0.75));
        body = body.child(slip);
    }

    let inner = row()
        .key(format!("ws-run-row-{}", row_vm.run))
        .w_full()
        .min_w(0.0)
        .items_start()
        .gap(sp(2.25))
        .child(row().pt(sp(0.25)).child(toggle))
        .child(body);

    if included && row_vm.conflicted {
        components::left_rule_strip(t.red, inner, t)
    } else {
        inner
    }
}

fn render_main_anchor(sync: &WorkspaceOriginSync, t: &Theme) -> El {
    let sync_exception = if sync.up_to_date && sync.behind_commits == 0 {
        None
    } else if sync.behind_commits > 0 {
        Some(format!("{} behind", sync.behind_commits))
    } else {
        Some("updates ready".to_owned())
    };

    let mut anchor = row()
        .key("ws-main-anchor")
        .w_full()
        .min_w(0.0)
        .center_y()
        .justify_between()
        .gap(sp(2.0))
        .child(
            row()
                .center_y()
                .gap(sp(1.75))
                .child(icon(Icon::Branch, IconSize::BASE, t.dim))
                .child(components::mono("main", Type::CONTROL, t.text_soft)),
        );
    if let Some(status_text) = sync_exception {
        anchor = anchor.child(
            text(status_text)
                .font(text_style(Type::CAPTION))
                .color(t.accent_text),
        );
    }
    anchor
}

// ── Right column Surface 1: Conflicts (highest priority) ──────────────────────

fn render_conflicts_surface(
    vm: &ProjectWorkspaceViewModel,
    is_phone: bool,
    t: &Theme,
) -> El {
    let count = vm.conflicts.len();
    let noun = if count == 1 { "file" } else { "files" };

    let mut colliding_runs = Vec::new();
    let mut seen = BTreeSet::new();
    for conflict in &vm.conflicts {
        for run_id in &conflict.colliding_runs {
            if seen.insert(run_id.clone()) {
                colliding_runs.push(run_id.clone());
            }
        }
    }

    let mut out = col()
        .key("ws-surface-conflicts")
        .w_full()
        .min_w(0.0)
        .gap(sp(3.5))
        .child(components::section_header(
            "Conflicts",
            Some(format!("{count} {noun}")),
            t,
        ));

    if !colliding_runs.is_empty() {
        let mut quick_bar = row()
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .center_y()
            .gap(sp(2.0));
        for run_id in colliding_runs {
            let short = truncate_label(run_title_for(&vm.runs, &run_id), 20);
            let toggle_id = run_id.clone();
            quick_bar = quick_bar.child(
                pieces::btn(
                    format!("Exclude {short}"),
                    BtnKind::Secondary,
                    BtnSize::Small,
                    t,
                )
                .key(format!("ws-conflict-exclude-{run_id}"))
                .focusable(true)
                .on_press(move |state: &mut RuneShellState| {
                    state.dispatch_project_workspace(
                        ProjectWorkspaceIntent::ToggleExclude {
                            run: toggle_id.clone(),
                        },
                    );
                }),
            );
        }
        out = out.child(quick_bar);
    }

    let multi_repo = vm.repo_names.len() > 1;
    for (idx, conflict) in vm.conflicts.iter().enumerate() {
        out = out.child(render_conflict_block(
            idx, conflict, &vm.runs, multi_repo, is_phone, t,
        ));
    }

    out
}

fn render_conflict_block(
    idx: usize,
    conflict: &ProjectWorkspaceConflict,
    runs: &[ProjectWorkspaceRunRow],
    multi_repo: bool,
    is_phone: bool,
    t: &Theme,
) -> El {
    let pair_label = if conflict.colliding_runs.is_empty() {
        "main".to_owned()
    } else {
        conflict
            .colliding_runs
            .iter()
            .map(|id| run_title_for(runs, id))
            .collect::<Vec<_>>()
            .join(" \u{00d7} ")
    };

    let display_path = if multi_repo && !conflict.repo.is_empty() {
        format!("{}/{}", conflict.repo, conflict.path)
    } else {
        conflict.path.clone()
    };

    let mut right_actions = row().center_y().gap(sp(2.5));
    if let Some(diff) = &conflict.diff
        && (diff.added > 0 || diff.removed > 0)
    {
        right_actions = right_actions.child(pieces::change_counts(
            diff.added,
            diff.removed,
            t,
        ));
    }
    match conflict.resolution_state {
        heiko_ui_state::project_workspace::ConflictResolutionState::ReadyToApply => {
            let repo = conflict.repo.clone();
            let path = conflict.path.clone();
            right_actions = right_actions.child(
                pieces::word("Apply resolution", t)
                    .key(format!("ws-conflict-apply-{idx}"))
                    .role("button")
                    .label("Apply resolution")
                    .focusable(true)
                    .on_press(move |state: &mut RuneShellState| {
                        state.dispatch_project_workspace(
                            ProjectWorkspaceIntent::ApplyManualResolution {
                                repo: repo.clone(),
                                path: path.clone(),
                                choice: heiko_ui_state::project_workspace::ManualConflictChoice::WorkingCopy,
                            },
                        );
                    }),
            );
        }
        heiko_ui_state::project_workspace::ConflictResolutionState::MarkerlessNeedsChoice => {
            let repo_keep = conflict.repo.clone();
            let path_keep = conflict.path.clone();
            let repo_del = conflict.repo.clone();
            let path_del = conflict.path.clone();
            right_actions = right_actions
                .child(
                    pieces::word("Keep file", t)
                        .key(format!("ws-conflict-keep-{idx}"))
                        .role("button")
                        .label("Keep file")
                        .focusable(true)
                        .on_press(move |state: &mut RuneShellState| {
                            state.dispatch_project_workspace(
                                ProjectWorkspaceIntent::ApplyManualResolution {
                                    repo: repo_keep.clone(),
                                    path: path_keep.clone(),
                                    choice: heiko_ui_state::project_workspace::ManualConflictChoice::KeepPresent,
                                },
                            );
                        }),
                )
                .child(
                    pieces::word("Delete file", t)
                        .key(format!("ws-conflict-delete-{idx}"))
                        .role("button")
                        .label("Delete file")
                        .focusable(true)
                        .on_press(move |state: &mut RuneShellState| {
                            state.dispatch_project_workspace(
                                ProjectWorkspaceIntent::ApplyManualResolution {
                                    repo: repo_del.clone(),
                                    path: path_del.clone(),
                                    choice: heiko_ui_state::project_workspace::ManualConflictChoice::Delete,
                                },
                            );
                        }),
                );
        }
        heiko_ui_state::project_workspace::ConflictResolutionState::Unresolved => {}
    }
    if !is_phone {
        let open_target = (conflict.repo.clone(), conflict.path.clone());
        let open_link = pieces::word("Open in editor", t)
            .key(format!("ws-conflict-open-{idx}"))
            .role("button")
            .label("Open in editor")
            .focusable(true)
            .on_press(move |state: &mut RuneShellState| {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickOpenInEditor {
                        file: Some(open_target.clone()),
                    },
                );
            });
        right_actions = right_actions.child(open_link);
    }

    let head = if is_phone {
        col()
            .w_full()
            .min_w(0.0)
            .gap(sp(1.0))
            .child(
                row()
                    .w_full()
                    .min_w(0.0)
                    .flex_wrap()
                    .center_y()
                    .justify_between()
                    .gap(sp(2.0))
                    .child(
                        text(pair_label)
                            .font(text_style_weighted(
                                Type::CONTROL,
                                Weight::SEMIBOLD,
                            ))
                            .color(t.red)
                            .wrap(),
                    )
                    .child(right_actions),
            )
            .child(
                text(display_path)
                    .font(text_style(Type::CODE))
                    .color(t.text)
                    .wrap_anywhere(),
            )
    } else {
        row()
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .center_y()
            .justify_between()
            .gap(sp(2.5))
            .child(
                row()
                    .grow(1.0)
                    .min_w(0.0)
                    .flex_wrap()
                    .center_y()
                    .gap(sp(2.0))
                    .child(
                        text(pair_label)
                            .font(text_style_weighted(
                                Type::CONTROL,
                                Weight::SEMIBOLD,
                            ))
                            .color(t.red)
                            .shrink_by(0.0),
                    )
                    .child(path_label(&display_path, t.text, t)),
            )
            .child(right_actions)
    };

    let mut body = col().w_full().min_w(0.0).gap(sp(2.0)).child(head);
    if let Some(diff) = &conflict.diff {
        body =
            body.child(unified_diff(&diff.unified(), Some(&conflict.path), t));
    }

    components::left_rule_strip(t.red, body, t)
        .key(format!("ws-conflict-block-{idx}"))
}

// ── Right column Surface 2: Your changes ──────────────────────────────────────

fn render_your_changes_surface(
    s: &RuneShellState,
    vm: &ProjectWorkspaceViewModel,
    is_phone: bool,
    t: &Theme,
) -> El {
    let file_count = vm.dirty_files.len();
    let count_label = if file_count > 0 {
        format!(
            "{file_count} {}",
            if file_count == 1 { "file" } else { "files" }
        )
    } else {
        format!(
            "{} saved {}",
            vm.user_commits_above_megamerge,
            if vm.user_commits_above_megamerge == 1 {
                "change"
            } else {
                "changes"
            }
        )
    };

    let head = row()
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .justify_between()
        .gap(sp(2.5))
        .child(
            row()
                .center_y()
                .gap(sp(2.5))
                .child(
                    text("Your changes")
                        .font(text_style(Type::SECTION))
                        .color(t.text),
                )
                .child(
                    text(count_label)
                        .font(text_style(Type::CAPTION))
                        .color(t.dim),
                ),
        )
        .child(pieces::change_counts(vm.dirty_added, vm.dirty_removed, t));

    let mut out = col()
        .key("ws-surface-your-changes")
        .w_full()
        .min_w(0.0)
        .gap(sp(3.5))
        .child(head);

    if let Some(block) = &vm.dependency_block {
        out = out.child(render_dependency_prompt(block, &vm.runs, t));
    }

    // 1-line commit summary input + target picker + Move / Start new run / Discard.
    out = out.child(render_routing_controls(s, vm, is_phone, t));

    if !vm.dirty_files.is_empty() {
        let multi_repo = vm.repo_names.len() > 1;
        let mut diffs_col = col().w_full().min_w(0.0).gap(sp(3.0));
        for (idx, dirty) in vm.dirty_files.iter().enumerate() {
            let is_selected = vm
                .selected_file
                .as_ref()
                .is_some_and(|(r, p)| r == &dirty.repo && p == &dirty.path);
            diffs_col = diffs_col.child(render_dirty_file_block(
                idx,
                dirty,
                multi_repo,
                is_selected,
                is_phone,
                t,
            ));
        }
        out = out.child(diffs_col);
    }

    out
}

fn render_dependency_prompt(
    block: &WorkspaceDependencyBlock,
    runs: &[ProjectWorkspaceRunRow],
    t: &Theme,
) -> El {
    let Some(first_run) = block.blocking_runs.first().cloned() else {
        return el();
    };
    let first_title = run_title_for(runs, &first_run);
    let short_title = truncate_label(first_title, 20);
    let all_titles = block
        .blocking_runs
        .iter()
        .map(|id| run_title_for(runs, id))
        .collect::<Vec<_>>()
        .join(", ");

    let mut content = col().w_full().min_w(0.0).gap(sp(2.0)).child(
        text(format!("Depends on changes in {all_titles}"))
            .font(text_style_weighted(Type::CONTROL, Weight::SEMIBOLD))
            .color(t.text)
            .wrap(),
    );

    if !block.paths.is_empty() {
        content = content.child(
            text(block.paths.join(", "))
                .font(text_style(Type::CODE))
                .color(t.text_soft)
                .wrap_anywhere(),
        );
    }

    let fork_parent = first_run.clone();
    let move_target = first_run;
    let actions = row()
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .gap(sp(2.0))
        .child(
            pieces::btn(
                format!("Fork from {short_title}"),
                BtnKind::Primary,
                BtnSize::Small,
                t,
            )
            .key("ws-dep-fork")
            .focusable(true)
            .on_press(move |state: &mut RuneShellState| {
                let model = state.active_model_choice();
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ChooseDependencyFork {
                        parent_run: fork_parent.clone(),
                        model,
                    },
                );
            }),
        )
        .child(
            pieces::btn(
                format!("Move to {short_title}"),
                BtnKind::Secondary,
                BtnSize::Small,
                t,
            )
            .key("ws-dep-move")
            .focusable(true)
            .on_press(move |state: &mut RuneShellState| {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ChooseDependencyMove {
                        target_run: move_target.clone(),
                    },
                );
            }),
        )
        .child(
            pieces::word("Cancel", t)
                .key("ws-dep-dismiss")
                .role("button")
                .label("Cancel")
                .focusable(true)
                .on_press(|state: &mut RuneShellState| {
                    state.dispatch_project_workspace(
                        ProjectWorkspaceIntent::DismissDependency,
                    );
                }),
        );

    components::left_rule_strip(t.accent_text, content.child(actions), t)
        .key("ws-dependency-prompt")
}

fn render_routing_controls(
    s: &RuneShellState,
    vm: &ProjectWorkspaceViewModel,
    is_phone: bool,
    t: &Theme,
) -> El {
    let summary_input = row()
        .w_full()
        .min_w(0.0)
        .h(size::BUTTON_MEDIUM)
        .px(sp(3.0))
        .center_y()
        .fill(t.card)
        .border(size::LINE, t.border_strong)
        .radius(radius::CONTROL)
        .child(
            text_input(
                &s.workspace_commit_title.edit,
                text_style(Type::CONTROL),
            )
            .key("ws-commit-title-input")
            .label("Summary")
            .single_line()
            .grow(1.0)
            .min_w(0.0)
            .color(t.text)
            .placeholder("Summary (optional)", t.dim)
            .on_edit(edit_access(|state: &mut RuneShellState| {
                &mut state.workspace_commit_title.edit
            })),
        );

    let included_runs: Vec<&ProjectWorkspaceRunRow> =
        vm.runs.iter().filter(|r| !r.effective_excluded).collect();

    let mut controls =
        col().w_full().min_w(0.0).gap(sp(2.5)).child(summary_input);

    if !included_runs.is_empty() {
        let mut picker = row()
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .center_y()
            .gap(sp(1.5))
            .child(
                text("Target run")
                    .font(text_style(Type::LABEL))
                    .color(t.dim)
                    .mr(sp(1.0)),
            );
        for row_vm in included_runs {
            let selected = vm.target_run.as_ref() == Some(&row_vm.run);
            let pick_id = row_vm.run.clone();
            picker = picker.child(
                filter_pill(
                    format!("ws-pick-target-{}", row_vm.run),
                    truncate_label(&row_vm.title, 22),
                    selected,
                    t,
                )
                .on_press(move |state: &mut RuneShellState| {
                    state.dispatch_project_workspace(
                        ProjectWorkspaceIntent::PickTargetRun(pick_id.clone()),
                    );
                }),
            );
        }
        controls = controls.child(picker);
    }

    let btn_sz = if is_phone {
        BtnSize::Base
    } else {
        BtnSize::Small
    };
    let move_pending = matches!(
        vm.move_feedback,
        Some(WorkspaceMoveFeedback::Pending { .. })
    );
    let move_label = match &vm.target_run {
        Some(target) if move_pending => format!(
            "Moving to {}\u{2026}",
            truncate_label(run_title_for(&vm.runs, target), 18)
        ),
        Some(target) => format!(
            "Move to {}",
            truncate_label(run_title_for(&vm.runs, target), 18)
        ),
        None => "Move to run".to_owned(),
    };

    let move_btn = if vm.can_move_to_run {
        pieces::btn(move_label, BtnKind::Primary, btn_sz, t)
            .key("ws-btn-move-to-run")
            .focusable(true)
            .on_press(|state: &mut RuneShellState| {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickMoveToRun,
                );
            })
    } else {
        pieces::btn_disabled(move_label, BtnKind::Primary, btn_sz, t)
            .key("ws-btn-move-to-run")
    };

    let extract_pending =
        matches!(vm.extract_outcome, Some(WorkspaceExtractOutcome::Pending));
    let start_label = if extract_pending {
        "Creating run\u{2026}"
    } else {
        "Create run from changes"
    };
    let start_btn = if vm.can_start_new_run {
        pieces::btn(start_label, BtnKind::Secondary, btn_sz, t)
            .key("ws-btn-start-new-run")
            .focusable(true)
            .on_press(|state: &mut RuneShellState| {
                let model = state.active_model_choice();
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickStartNewRun {
                        model,
                        request: None,
                    },
                );
            })
    } else {
        pieces::btn_disabled(start_label, BtnKind::Secondary, btn_sz, t)
            .key("ws-btn-start-new-run")
    };

    let discard_btn = if vm.can_discard {
        pieces::btn("Discard", BtnKind::Danger, btn_sz, t)
            .key("ws-btn-discard")
            .focusable(true)
            .on_press(|state: &mut RuneShellState| {
                state.dispatch_project_workspace(
                    ProjectWorkspaceIntent::ClickDiscard,
                );
            })
    } else {
        pieces::btn_disabled("Discard", BtnKind::Danger, btn_sz, t)
            .key("ws-btn-discard")
    };

    controls = controls.child(
        row()
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .center_y()
            .gap(sp(2.0))
            .child(move_btn)
            .child(start_btn)
            .child(discard_btn),
    );

    if vm.confirming_discard {
        controls = controls.child(render_discard_confirm_strip(vm, btn_sz, t));
    }

    if is_phone && let Some(queued) = &vm.queued_route {
        let target_title = run_title_for(&vm.runs, &queued.target_run);
        controls = controls.child(components::left_rule_strip(
            t.accent_text,
            row()
                .w_full()
                .min_w(0.0)
                .flex_wrap()
                .center_y()
                .justify_between()
                .gap(sp(2.0))
                .child(
                    text(format!("Moves to {target_title} after this turn"))
                        .font(text_style(Type::CAPTION))
                        .color(t.accent_text)
                        .wrap(),
                )
                .child(
                    pieces::word("Cancel", t)
                        .key("ws-routing-cancel-queued")
                        .role("button")
                        .label("Cancel")
                        .focusable(true)
                        .on_press(|state: &mut RuneShellState| {
                            state.dispatch_project_workspace(
                                ProjectWorkspaceIntent::CancelQueuedRoute,
                            );
                        }),
                ),
            t,
        ));
    }

    controls
}

fn discard_confirm_prompt(vm: &ProjectWorkspaceViewModel) -> String {
    let files = vm.dirty_file_count;
    let repos = vm.dirty_repo_count;
    let saved = vm.user_commits_above_megamerge;
    let file_noun = if files == 1 { "file" } else { "files" };
    let saved_noun = if saved == 1 { "change" } else { "changes" };

    match (files > 0, saved > 0) {
        (true, true) if repos > 1 => format!(
            "Discard {files} {file_noun} across {repos} repositories and {saved} saved {saved_noun}?"
        ),
        (true, true) => {
            format!(
                "Discard {files} {file_noun} and {saved} saved {saved_noun}?"
            )
        }
        (true, false) if repos > 1 => {
            format!("Discard {files} {file_noun} across {repos} repositories?")
        }
        (true, false) => format!("Discard {files} {file_noun}?"),
        (false, true) => format!("Discard {saved} saved {saved_noun}?"),
        (false, false) => "Discard workspace changes?".to_owned(),
    }
}

fn render_discard_confirm_strip(
    vm: &ProjectWorkspaceViewModel,
    btn_sz: BtnSize,
    t: &Theme,
) -> El {
    let prompt = discard_confirm_prompt(vm);
    components::left_rule_strip(
        t.red,
        col()
            .w_full()
            .min_w(0.0)
            .gap(sp(2.0))
            .child(
                text(prompt)
                    .font(text_style_weighted(Type::CONTROL, Weight::SEMIBOLD))
                    .color(t.text)
                    .wrap(),
            )
            .child(
                row()
                    .w_full()
                    .min_w(0.0)
                    .flex_wrap()
                    .center_y()
                    .gap(sp(2.5))
                    .child(
                        pieces::btn("Discard", BtnKind::Danger, btn_sz, t)
                            .key("ws-btn-confirm-discard")
                            .focusable(true)
                            .on_press(|state: &mut RuneShellState| {
                                state.dispatch_project_workspace(
                                    ProjectWorkspaceIntent::ConfirmDiscard,
                                );
                            }),
                    )
                    .child(
                        pieces::word("Cancel", t)
                            .key("ws-btn-cancel-discard")
                            .role("button")
                            .label("Cancel")
                            .focusable(true)
                            .on_press(|state: &mut RuneShellState| {
                                state.dispatch_project_workspace(
                                    ProjectWorkspaceIntent::CancelDiscard,
                                );
                            }),
                    ),
            ),
        t,
    )
    .key("ws-discard-confirm")
}

fn render_dirty_file_block(
    idx: usize,
    dirty: &ProjectWorkspaceDirtyFile,
    multi_repo: bool,
    is_selected: bool,
    is_phone: bool,
    t: &Theme,
) -> El {
    let display_path = if multi_repo && !dirty.repo.is_empty() {
        format!("{}/{}", dirty.repo, dirty.path)
    } else {
        dirty.path.clone()
    };

    let select_target = if is_selected {
        None
    } else {
        Some((dirty.repo.clone(), dirty.path.clone()))
    };

    let mut right_actions = row()
        .shrink()
        .center_y()
        .gap(sp(2.5))
        .child(pieces::change_counts(dirty.added, dirty.removed, t));
    if !is_phone {
        let open_target = (dirty.repo.clone(), dirty.path.clone());
        right_actions = right_actions.child(
            pieces::word("Open in editor", t)
                .key(format!("ws-dirty-open-{idx}"))
                .role("button")
                .label(format!("Open {display_path} in editor"))
                .focusable(true)
                .on_press(move |state: &mut RuneShellState| {
                    state.dispatch_project_workspace(
                        ProjectWorkspaceIntent::ClickOpenInEditor {
                            file: Some(open_target.clone()),
                        },
                    );
                }),
        );
    }

    let path_btn = row()
        .key(format!("ws-dirty-select-{idx}"))
        .role("button")
        .label(display_path.clone())
        .focusable(true)
        .grow(1.0)
        .min_w(0.0)
        .center_y()
        .gap(sp(2.0))
        .cursor(Cursor::Pointer)
        .on_press(move |state: &mut RuneShellState| {
            state.dispatch_project_workspace(
                ProjectWorkspaceIntent::SelectFile(select_target.clone()),
            );
        })
        .child(
            text(dirty.kind.letter().to_string())
                .font(text_style(Type::CODE))
                .color(change_kind_color(dirty.kind, t))
                .shrink_by(0.0),
        )
        .child(path_label(&display_path, t.text, t));

    let head = row()
        .w_full()
        .min_w(0.0)
        .min_h(size::FILE_HEAD)
        .px(sp(3.0))
        .py(sp(1.5))
        .center_y()
        .justify_between()
        .gap(sp(2.0))
        .child(path_btn)
        .child(right_actions);

    let mut card = col()
        .key(format!("ws-dirty-file-{idx}"))
        .w_full()
        .min_w(0.0)
        .fill(t.card)
        .border(
            size::LINE,
            if is_selected {
                t.accent_border
            } else {
                t.border
            },
        )
        .radius(radius::BOX)
        .child(head);

    if let Some(diff) = &dirty.diff {
        card = card.child(
            col()
                .w_full()
                .min_w(0.0)
                .border_sides([size::LINE, 0.0, 0.0, 0.0], t.hairline)
                .child(unified_diff(&diff.unified(), Some(&dirty.path), t)),
        );
    }

    card
}

// ── Right column Surface 3: Combined diff from main ───────────────────────────

fn render_combined_diff_surface(
    vm: &ProjectWorkspaceViewModel,
    is_phone: bool,
    t: &Theme,
) -> El {
    let count = vm.visible_combined_files.len();
    let meta = (count > 0).then(|| {
        format!("{count} {}", if count == 1 { "file" } else { "files" })
    });

    let mut out = col()
        .key("ws-surface-combined")
        .w_full()
        .min_w(0.0)
        .gap(sp(3.5))
        .child(components::section_header(
            "Combined changes from main",
            meta,
            t,
        ));

    // Motivated filter pills only when >1 repository or >1 run exists.
    if vm.repo_names.len() > 1 || vm.runs.len() > 1 {
        let mut filter_bar = row()
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .center_y()
            .gap(sp(1.5));

        if vm.repo_names.len() > 1 {
            filter_bar = filter_bar.child(
                filter_pill(
                    "ws-filter-repo-all".to_owned(),
                    "All repos".to_owned(),
                    vm.repo_filter.is_none(),
                    t,
                )
                .on_press(|state: &mut RuneShellState| {
                    state.dispatch_project_workspace(
                        ProjectWorkspaceIntent::SetRepoFilter(None),
                    );
                }),
            );
            for repo in &vm.repo_names {
                let selected = vm.repo_filter.as_deref() == Some(repo.as_str());
                let repo_val = repo.clone();
                filter_bar = filter_bar.child(
                    filter_pill(
                        format!("ws-filter-repo-{repo}"),
                        repo.clone(),
                        selected,
                        t,
                    )
                    .on_press(
                        move |state: &mut RuneShellState| {
                            state.dispatch_project_workspace(
                                ProjectWorkspaceIntent::SetRepoFilter(Some(
                                    repo_val.clone(),
                                )),
                            );
                        },
                    ),
                );
            }
        }

        if vm.runs.len() > 1 {
            filter_bar = filter_bar.child(
                filter_pill(
                    "ws-filter-run-all".to_owned(),
                    "All runs".to_owned(),
                    vm.run_filter.is_none(),
                    t,
                )
                .on_press(|state: &mut RuneShellState| {
                    state.dispatch_project_workspace(
                        ProjectWorkspaceIntent::SetRunFilter(None),
                    );
                }),
            );
            for row_vm in vm.runs.iter().filter(|r| !r.effective_excluded) {
                let selected = vm.run_filter.as_ref() == Some(&row_vm.run);
                let run_val = row_vm.run.clone();
                filter_bar = filter_bar.child(
                    filter_pill(
                        format!("ws-filter-run-{}", row_vm.run),
                        truncate_label(&row_vm.title, 18),
                        selected,
                        t,
                    )
                    .on_press(
                        move |state: &mut RuneShellState| {
                            state.dispatch_project_workspace(
                                ProjectWorkspaceIntent::SetRunFilter(Some(
                                    run_val.clone(),
                                )),
                            );
                        },
                    ),
                );
            }
        }

        out = out.child(filter_bar);
    }

    if vm.visible_combined_files.is_empty() {
        let empty_el = if !vm.snapshot_loaded {
            row().key("ws-combined-loading").w_full().py(sp(4.0)).child(
                text("Loading workspace\u{2026}")
                    .font(text_style(Type::BODY))
                    .color(t.dim),
            )
        } else if vm.total_combined_file_count > 0 {
            row()
                .key("ws-combined-no-matches")
                .w_full()
                .min_w(0.0)
                .flex_wrap()
                .center_y()
                .gap(sp(2.5))
                .py(sp(4.0))
                .child(
                    text("No files match the current filter.")
                        .font(text_style(Type::BODY))
                        .color(t.dim),
                )
                .child(
                    pieces::word("Clear filters", t)
                        .key("ws-btn-clear-filters")
                        .role("button")
                        .label("Clear filters")
                        .focusable(true)
                        .on_press(|state: &mut RuneShellState| {
                            state.dispatch_project_workspace(
                                ProjectWorkspaceIntent::ClearFilters,
                            );
                        }),
                )
        } else if !vm.repo_errors.is_empty() {
            row()
                .key("ws-combined-incomplete")
                .w_full()
                .py(sp(4.0))
                .child(
                    text("Workspace status is incomplete while a repository failed to refresh.")
                        .font(text_style(Type::BODY))
                        .color(t.dim)
                        .wrap(),
                )
        } else if !vm.omitted_large_files.is_empty() {
            row()
                .key("ws-combined-omitted-only")
                .w_full()
                .py(sp(4.0))
                .child(
                    text("No tracked changes from main. Oversized files listed above are excluded.")
                        .font(text_style(Type::BODY))
                        .color(t.dim)
                        .wrap(),
                )
        } else {
            row().w_full().py(sp(4.0)).child(
                text("Matches main.")
                    .font(text_style(Type::BODY))
                    .color(t.dim),
            )
        };
        return out.child(empty_el);
    }

    let show_repo_prefix = vm.repo_names.len() > 1 && vm.repo_filter.is_none();
    let mut list = col()
        .w_full()
        .min_w(0.0)
        .border_sides([size::LINE, 0.0, 0.0, 0.0], t.hairline);

    for (idx, file) in vm.visible_combined_files.iter().enumerate() {
        let is_selected = vm
            .selected_file
            .as_ref()
            .is_some_and(|(r, p)| r == &file.repo && p == &file.path);
        list = list.child(render_combined_file_entry(
            idx,
            file,
            &vm.runs,
            show_repo_prefix,
            is_selected,
            if is_selected {
                vm.selected_diff_state.as_ref()
            } else {
                None
            },
            is_phone,
            t,
        ));
    }

    out.child(list)
}

#[allow(clippy::too_many_arguments)]
fn render_combined_file_entry(
    idx: usize,
    file: &ProjectWorkspaceCombinedFile,
    runs: &[ProjectWorkspaceRunRow],
    show_repo_prefix: bool,
    is_selected: bool,
    selected_diff_state: Option<&CombinedDiffLoadState>,
    is_phone: bool,
    t: &Theme,
) -> El {
    let display_path = if show_repo_prefix && !file.repo.is_empty() {
        format!("{}/{}", file.repo, file.path)
    } else {
        file.path.clone()
    };
    let attribution = file
        .touched_by
        .iter()
        .map(|id| run_title_for(runs, id))
        .collect::<Vec<_>>()
        .join(", ");

    let next_selection = if is_selected {
        None
    } else {
        Some((file.repo.clone(), file.path.clone()))
    };

    let main_line = row()
        .w_full()
        .min_w(0.0)
        .center_y()
        .justify_between()
        .gap(sp(2.0))
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .center_y()
                .gap(sp(2.0))
                .child(
                    text(file.kind.letter().to_string())
                        .font(text_style(Type::CODE))
                        .color(change_kind_color(file.kind, t))
                        .shrink_by(0.0),
                )
                .child(path_label(
                    &display_path,
                    if is_selected { t.text } else { t.text_soft },
                    t,
                )),
        )
        .child({
            let mut right = row().shrink().center_y().gap(sp(2.5));
            if !is_phone && !attribution.is_empty() {
                right = right.child(
                    text(attribution.clone())
                        .font(text_style(Type::CAPTION))
                        .color(t.dim)
                        .truncate(),
                );
            }
            right
                .child(pieces::change_counts(file.added, file.removed, t))
                .child(icon(
                    if is_selected { Icon::Up } else { Icon::Down },
                    IconSize::SMALL,
                    t.dim,
                ))
        });

    let mut row_content =
        col().w_full().min_w(0.0).gap(sp(0.5)).child(main_line);
    if is_phone && !attribution.is_empty() {
        row_content = row_content.child(
            row().pl(sp(4.0)).min_w(0.0).child(
                text(attribution.clone())
                    .font(text_style(Type::CAPTION))
                    .color(t.dim)
                    .truncate(),
            ),
        );
    }

    let clickable_row = col()
        .key(format!("ws-combined-file-{idx}"))
        .role("button")
        .label(display_path.clone())
        .focusable(true)
        .w_full()
        .min_w(0.0)
        .px(sp(2.0))
        .py(sp(2.25))
        .cursor(Cursor::Pointer)
        .fill(if is_selected {
            t.card
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(t.card)
        .motion(tok::motion::SNAPPY)
        .on_press(move |state: &mut RuneShellState| {
            state.dispatch_project_workspace(
                ProjectWorkspaceIntent::SelectFile(next_selection.clone()),
            );
        })
        .child(row_content);

    let mut wrapper = col()
        .w_full()
        .min_w(0.0)
        .border_sides([0.0, 0.0, size::LINE, 0.0], t.hairline)
        .child(clickable_row);

    if is_selected {
        let retry_repo = file.repo.clone();
        let retry_path = file.path.clone();
        let diff_el = match selected_diff_state {
            Some(CombinedDiffLoadState::Loaded(diff)) => {
                unified_diff(&diff.unified(), Some(&file.path), t)
            }
            Some(CombinedDiffLoadState::Unavailable { reason }) => {
                let message = reason
                    .as_deref()
                    .unwrap_or("Diff preview is unavailable for this file.");
                row()
                    .key("ws-combined-diff-unavailable")
                    .w_full()
                    .min_w(0.0)
                    .flex_wrap()
                    .center_y()
                    .justify_between()
                    .gap(sp(2.0))
                    .px(sp(3.0))
                    .py(sp(2.0))
                    .fill(t.well)
                    .border(size::LINE, t.border)
                    .radius(radius::BOX)
                    .child(
                        text(message.to_owned())
                            .font(text_style(Type::CAPTION))
                            .color(t.text_soft)
                            .wrap(),
                    )
                    .child(
                        pieces::word("Retry", t)
                            .key("ws-combined-diff-retry")
                            .role("button")
                            .label("Retry")
                            .focusable(true)
                            .on_press(move |state: &mut RuneShellState| {
                                state.dispatch_project_workspace(
                                    ProjectWorkspaceIntent::RetryFileDiff {
                                        repo: retry_repo.clone(),
                                        path: retry_path.clone(),
                                    },
                                );
                            }),
                    )
            }
            Some(CombinedDiffLoadState::Failed { message }) => {
                components::left_rule_strip(
                    t.red,
                    row()
                        .w_full()
                        .min_w(0.0)
                        .flex_wrap()
                        .center_y()
                        .justify_between()
                        .gap(sp(2.0))
                        .child(
                            text(format!("Could not load diff: {message}"))
                                .font(text_style(Type::CAPTION))
                                .color(t.red)
                                .wrap(),
                        )
                        .child(
                            pieces::word("Retry", t)
                                .key("ws-combined-diff-retry")
                                .role("button")
                                .label("Retry")
                                .focusable(true)
                                .on_press(move |state: &mut RuneShellState| {
                                    state.dispatch_project_workspace(
                                        ProjectWorkspaceIntent::RetryFileDiff {
                                            repo: retry_repo.clone(),
                                            path: retry_path.clone(),
                                        },
                                    );
                                }),
                        ),
                    t,
                )
                .key("ws-combined-diff-failed")
            }
            None | Some(CombinedDiffLoadState::Loading) => row()
                .key("ws-combined-diff-loading")
                .w_full()
                .px(sp(3.0))
                .py(sp(2.0))
                .fill(t.well)
                .border(size::LINE, t.border)
                .radius(radius::BOX)
                .child(
                    text("Loading diff\u{2026}")
                        .font(text_style(Type::CAPTION))
                        .color(t.dim),
                ),
        };
        let mut expanded = col()
            .w_full()
            .min_w(0.0)
            .gap(sp(1.5))
            .pt(sp(1.5))
            .pb(sp(3.0));
        if split_display_path(&display_path).0.is_some() {
            expanded = expanded.child(
                text(display_path)
                    .key(format!("ws-combined-full-path-{idx}"))
                    .font(text_style(Type::CODE))
                    .color(t.text_soft)
                    .selectable(true)
                    .wrap_anywhere(),
            );
        }
        wrapper = wrapper.child(expanded.child(diff_el));
    }

    wrapper
}

fn filter_pill(key: String, label: String, selected: bool, t: &Theme) -> El {
    let mut pill = row()
        .key(key)
        .role("button")
        .label(label.clone())
        .focusable(true)
        .center_y()
        .h(size::PILL)
        .px(sp(2.25))
        .radius(radius::TAG)
        .cursor(Cursor::Pointer)
        .motion(tok::motion::SNAPPY);
    pill = if selected {
        pill.fill(t.raised).border(size::LINE, t.accent_border)
    } else {
        pill.border(size::LINE, t.border_strong).hover_fill(t.card)
    };
    pill.child(
        text(label)
            .font(text_style(Type::LABEL))
            .color(if selected { t.text } else { t.text_soft })
            .truncate()
            .shrink(),
    )
}

fn change_kind_color(kind: ChangeKind, t: &Theme) -> Color {
    match kind {
        ChangeKind::Added => t.added_text,
        ChangeKind::Removed => t.red,
        ChangeKind::Modified => t.text_soft,
    }
}
