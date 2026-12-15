//! Stateless native Rune widget drawers mounted inside Luau client slots.

use std::rc::Rc;

use heiko_agent::tool::RunId;
use heiko_ui_kit_rune::theme::{Theme, Type, radius, size, sp, text_style};
use heiko_ui_plugin::points::{self, AtRun};
use heiko_ui_state::route::Route;
use rune::{El, TextEdit, col, edit_access, text_input};

use crate::{
    RuneShellState,
    pairing_controls as pairing_screen,
    shell::{ContentFrame, root::ActiveRoot},
    state::ShellLayout,
};

pub(crate) const SIDEBAR_BRAND_SLOT: &str = "native/sidebar-brand";
pub(crate) const SIDEBAR_PICKER_SLOT: &str = "native/project-picker";
pub(crate) const SIDEBAR_LIST_KEY: &str = "desktop-sidebar";
pub(crate) const SIDEBAR_DRAWER_KEY: &str = "phone-sidebar";
pub(crate) const HISTORY_LIST_KEY: &str = "history";
pub(crate) const TRANSCRIPT_LIST_KEY: &str = "run-transcript";
pub(crate) const TRANSCRIPT_FOOTER_SLOT: &str = "native/run-footer";
pub(crate) const NEW_RUN_COMPOSER_SLOT: &str = "native/new-run-composer";
pub(crate) const RUN_BANNERS_SLOT: &str = "native/run-banners";
pub(crate) const WORKSPACE_COMMIT_TITLE_SLOT: &str =
    "native/workspace-commit-title";
pub(crate) const BEADS_INPUT_SLOT: &str = "native/beads-import-input";
pub(crate) const ISSUE_TRIAGE_REASON_SLOT: &str = "native/issue-triage-reason";
pub(crate) const PAIR_FLOW_CONTROLS_SLOT: &str = "native/pairing-controls";
pub(crate) const SETUP_READY_TASK_SLOT: &str = "native/setup-first-task";
pub(crate) const SETUP_REPOS_NAME_SLOT: &str = "native/setup-project-name";
pub(crate) const SETUP_REPOS_FILTER_SLOT: &str =
    "native/setup-repository-filter";
pub(crate) const COMPOSER_CONTEXT_FETCH_PREFIX: &str =
    "heiko-composer-context-child/";

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct TranscriptScrollState {
    pub(crate) run: Option<String>,
    pub(crate) offset: f32,
    pub(crate) follow_tail: bool,
    pub(crate) pending_jump_tail: bool,
}

pub(crate) fn draw_commit_title(state: &RuneShellState, theme: &Theme) -> El {
    col()
        .w_full()
        .min_w(0.0)
        .px(sp(3.0))
        .py(sp(1.5))
        .fill(theme.card)
        .border(size::LINE, theme.border)
        .radius(radius::CONTROL)
        .child(
            text_input(
                &state.workspace_commit_title.edit,
                text_style(Type::CONTROL),
            )
            .key("ws-commit-title-input")
            .label("Summary")
            .single_line()
            .grow(1.0)
            .min_w(0.0)
            .color(theme.text)
            .placeholder("Summary (optional)", theme.dim)
            .on_edit(edit_access(|state: &mut RuneShellState| {
                &mut state.workspace_commit_title.edit
            })),
        )
}

pub(crate) fn draw_beads_import_input(
    state: &RuneShellState,
    project: &str,
    theme: &Theme,
) -> El {
    let field_key = format!("heiko-beads:import:{project}");
    let fallback = TextEdit::new("");
    let edit_ref = state.plugin_inputs.get(&field_key).unwrap_or(&fallback);
    let edit_key = field_key.clone();
    let expected_project = project.to_owned();
    col()
        .w_full()
        .min_w(0.0)
        .px(sp(3.0))
        .py(sp(2.0))
        .fill(theme.card)
        .border(size::LINE, theme.border_strong)
        .radius(radius::CONTROL)
        .child(
            text_input(edit_ref, text_style(Type::BODY))
                .key("beads-import-input")
                .label("Beads JSONL import")
                .w_full()
                .min_w(0.0)
                .color(theme.text)
                .placeholder(
                    "Paste Beads JSONL (one issue per line)",
                    theme.dim,
                )
                .on_edit(edit_access(move |s: &mut RuneShellState| {
                    let active_matches = s.with_workspace(|ws| {
                        ws.active_project_id()
                            .is_some_and(|id| id.0 == expected_project)
                    });
                    if !active_matches {
                        return s.client_editors.ignore();
                    }
                    s.plugin_inputs.entry(edit_key.clone()).or_default()
                })),
        )
}

pub(crate) fn draw_issue_triage_reason_input(
    state: &RuneShellState,
    project: &str,
    issue_id: &str,
    theme: &Theme,
) -> El {
    let field_key = format!("heiko-issue-triage:reason:{project}:{issue_id}");
    let fallback = TextEdit::new("");
    let edit_ref = state.plugin_inputs.get(&field_key).unwrap_or(&fallback);
    let edit_key = field_key.clone();
    let expected_project = project.to_owned();
    let expected_issue = issue_id.to_owned();
    col()
        .w_full()
        .min_w(0.0)
        .px(sp(3.0))
        .py(sp(1.5))
        .fill(theme.card)
        .border(size::LINE, theme.border)
        .radius(radius::CONTROL)
        .child(
            text_input(edit_ref, text_style(Type::BODY))
                .key("issue-triage-reason-input")
                .label("Block reason")
                .single_line()
                .w_full()
                .min_w(0.0)
                .color(theme.text)
                .placeholder("Reason for blocking (optional)", theme.dim)
                .on_edit(edit_access(move |s: &mut RuneShellState| {
                    let active_matches = s.with_workspace(|ws| {
                        ws.active_project_id()
                            .is_some_and(|id| id.0 == expected_project)
                            && matches!(
                                ws.route(),
                                Route::Issue { issue } if *issue == expected_issue
                            )
                    });
                    if !active_matches {
                        return s.client_editors.ignore();
                    }
                    s.plugin_inputs.entry(edit_key.clone()).or_default()
                })),
        )
}

pub(crate) fn draw_new_run_composer(
    state: &RuneShellState,
    layout: ShellLayout,
    theme: &Theme,
    installation: u64,
) -> Option<El> {
    let project = state.with_workspace(|ws| ws.active_project_id());
    let permits: crate::composer::ComposerAuthority = Rc::new(move |s| {
        matches!(
            &s.window_root,
            ActiveRoot::Installed {
                installation: active,
                ..
            } if *active == installation
        ) && s.with_workspace(|workspace| {
            workspace.route() == &Route::NewRun
                && workspace.active_project_id() == project
        })
    });
    crate::composer::draw_scoped_composer(state, layout, theme, permits)
}

pub(crate) fn draw_run_banners(
    state: &RuneShellState,
    run_id: &RunId,
    layout: ShellLayout,
) -> Option<El> {
    let Some(run) = state.with_workspace(|ws| {
        ws.synced.runs.iter().find(|r| &r.id == run_id).cloned()
    }) else {
        return Some(rune::el().key("run-plugin-banners-empty"));
    };
    let at_run = AtRun { run: run.info() };
    let banner_w = if layout.is_phone() {
        (state.screen_width() - sp(8.0)).max(240.0)
    } else {
        (state.screen_width() - size::SIDEBAR - sp(12.0))
            .clamp(320.0, size::THREAD)
    };
    let banner_els = crate::plugins::drawn_point(
        state,
        points::RUN_BANNER,
        &at_run,
        banner_w,
    );
    if banner_els.is_empty() {
        return Some(rune::el().key("run-plugin-banners-empty"));
    }
    Some(
        col()
            .key("run-plugin-banners")
            .w_full()
            .min_w(0.0)
            .gap(sp(2.0))
            .children(banner_els),
    )
}

pub(crate) fn draw_pair_flow(
    state: &RuneShellState,
    frame: &ContentFrame<'_>,
) -> Option<El> {
    let step = state.with_workspace(|ws| match ws.route() {
        Route::Pair(step) => Some(*step),
        _ => None,
    })?;
    Some(
        col()
            .w_full()
            .h_full()
            .min_h(0.)
            .scroll(Default::default())
            .child(pairing_screen::pairing_body(
                state,
                step,
                frame.layout,
                frame.theme,
            )),
    )
}
