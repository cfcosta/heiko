//! Bounded host projection, trusted native `.envrc` review slot, and
//! digest-pinned action dispatch for `heiko-direnv` contributions (#374).
//!
//! Unifies `COMPOSER`, `RUN_BANNER`, `PROJECT_MENU`, and `INBOX` (`envrc:{repo}`,
//! deduped by minimum `run_id`) from live `heiko-direnv` state while keeping
//! raw `.envrc` file contents and environment values out of untrusted client
//! snapshots. Final `Load it` / `Run without it` approval happens exclusively
//! through [`REVIEW_SLOT`] under native control.

use std::collections::BTreeMap;

use heiko_ui_client::{
    direnv_contributions::{
        Action,
        BannerState,
        Binding,
        MAX_INBOX_PENDING,
        MAX_MENU_REPOS,
        MAX_OUTPUT_PREVIEW_BYTES,
        MenuRepo,
        PendingDecision,
        View,
    },
    operation::OperationId,
};
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{
        Theme,
        Type,
        Weight,
        mono_style,
        radius,
        size,
        sp,
        text_style,
        text_style_weighted,
    },
};
use heiko_ui_state::{
    route::Route,
    view::RunView,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use rune::{El, col, row, text};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{canonical_digest as digest, display_capped as display};
use crate::state::RuneShellState;

pub(super) const REVIEW_SLOT: &str =
    heiko_ui_client::direnv_contributions::REVIEW_SLOT;

const PLUGIN: &str = "heiko-direnv";
const UI_NAMESPACE: &str = "heiko-direnv-contributions";
const ACTIVE_REVIEW_KEY: &str = "active_review";
const DECIDED_PREFIX: &str = "decided:";

/// Mirror of `heiko_direnv::Record` for reading live run plugin state without
/// coupling `heiko-ui-rune` directly to the plugin crate.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum DirenvRecord {
    Asked { repo: String, envrc: String },
    Loading { since: u64 },
    Loaded,
    Failed { status: String, output: String },
    Denied,
    Off,
}

#[derive(Debug, Default, Deserialize)]
struct DirenvRunState {
    #[serde(default)]
    now: Option<DirenvRecord>,
}

#[derive(Debug, Default, Deserialize)]
struct DirenvProjectData {
    #[serde(default)]
    envrc: Vec<String>,
    #[serde(default)]
    direnv: bool,
}

#[derive(Debug, Default, Deserialize)]
struct DirenvSettings {
    #[serde(default)]
    repos: BTreeMap<String, bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ActiveReview {
    project_id: String,
    repo: String,
    content_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct DecidedRecord {
    content_digest: String,
    load: bool,
}

/// Private host-side review target holding the actual `.envrc` text for
/// [`REVIEW_SLOT`]. Never serialized into [`View`].
#[derive(Clone, Debug, PartialEq, Eq)]
struct ReviewTarget {
    project_id: String,
    repo: String,
    content_digest: String,
    envrc: String,
}

fn decided_key(project_id: &str, repo: &str) -> String {
    format!("{DECIDED_PREFIX}{project_id}\u{1f}{repo}")
}

fn envrc_item_id(repo: &str) -> String {
    format!("envrc:{repo}")
}

pub(crate) fn envrc_content_digest(
    project_id: &str,
    repo: &str,
    envrc: &str,
) -> String {
    digest((project_id, repo, envrc))
}

fn read_run_record(run: &RunView) -> Option<DirenvRecord> {
    let raw = run.plugin_states.get(PLUGIN)?;
    let parsed: DirenvRunState =
        serde_json::from_value(raw.json().clone()).ok()?;
    parsed.now
}

fn read_project_data(
    workspace: &HeadlessWorkspace,
    project_id: &str,
) -> Option<DirenvProjectData> {
    let raw = workspace
        .synced
        .catalog
        .projects
        .iter()
        .find(|project| !project.hidden && project.id.as_str() == project_id)
        .and_then(|project| project.plugins.get(PLUGIN))?;
    serde_json::from_value(raw.json().clone()).ok()
}

fn read_settings(workspace: &HeadlessWorkspace) -> DirenvSettings {
    workspace
        .synced
        .catalog
        .settings_in(PLUGIN, None)
        .and_then(|raw| serde_json::from_value(raw.json().clone()).ok())
        .unwrap_or_default()
}

fn read_active_review(state: &RuneShellState) -> Option<ActiveReview> {
    state
        .local_plugin_ui
        .get(UI_NAMESPACE)
        .and_then(|map| map.get(ACTIVE_REVIEW_KEY))
        .and_then(|value| serde_json::from_value(value.clone()).ok())
}

fn write_active_review(state: &mut RuneShellState, review: &ActiveReview) {
    if let Ok(value) = serde_json::to_value(review) {
        state
            .local_plugin_ui
            .entry(UI_NAMESPACE)
            .or_default()
            .insert(ACTIVE_REVIEW_KEY.to_owned(), value);
    }
}

fn clear_active_review(state: &mut RuneShellState) {
    if let Some(map) = state.local_plugin_ui.get_mut(UI_NAMESPACE) {
        map.remove(ACTIVE_REVIEW_KEY);
    }
}

fn read_decided(
    state: &RuneShellState,
    project_id: &str,
    repo: &str,
) -> Option<DecidedRecord> {
    state
        .local_plugin_ui
        .get(UI_NAMESPACE)
        .and_then(|map| map.get(&decided_key(project_id, repo)))
        .and_then(|value| serde_json::from_value(value.clone()).ok())
}

fn write_decided(
    state: &mut RuneShellState,
    project_id: &str,
    repo: &str,
    record: &DecidedRecord,
) {
    if let Ok(value) = serde_json::to_value(record) {
        state
            .local_plugin_ui
            .entry(UI_NAMESPACE)
            .or_default()
            .insert(decided_key(project_id, repo), value);
    }
}

fn clear_decided(state: &mut RuneShellState, project_id: &str, repo: &str) {
    if let Some(map) = state.local_plugin_ui.get_mut(UI_NAMESPACE) {
        map.remove(&decided_key(project_id, repo));
    }
}

fn is_already_decided(
    state: &RuneShellState,
    project_id: &str,
    repo: &str,
    content_digest: &str,
) -> bool {
    read_decided(state, project_id, repo)
        .is_some_and(|record| record.content_digest == content_digest)
}

#[derive(PartialEq)]
pub(super) struct DirenvContributions {
    pub(super) view: View,
    review: Option<ReviewTarget>,
}

impl DirenvContributions {
    pub(super) fn capture(state: &RuneShellState) -> Option<Self> {
        let active_review = read_active_review(state);
        state.with_workspace(|workspace| {
            let active_project =
                workspace.active_project_id().map(|id| id.0.clone());

            let mut banner = BannerState::None;
            let mut composer_pending = None;
            let mut composer_target: Option<ReviewTarget> = None;

            if let Route::Run(run_id) = workspace.route()
                && let Some(run) =
                    workspace.synced.runs.iter().find(|r| r.id == *run_id)
                && let Some(record) = read_run_record(run)
            {
                let live = run.status.is_live();
                let run_str = run.id.0.to_string();
                let run_project = run.project.0.clone();
                match record {
                    DirenvRecord::Loading { since } if live => {
                        banner = BannerState::Loading {
                            run_id: run_str,
                            since_ms: i64::try_from(since).unwrap_or(i64::MAX),
                        };
                    }
                    DirenvRecord::Failed { status, output } => {
                        banner = BannerState::Failed {
                            run_id: run_str,
                            exit_code: display(&status, 64),
                            output_preview: display(
                                &output,
                                MAX_OUTPUT_PREVIEW_BYTES,
                            ),
                        };
                    }
                    DirenvRecord::Asked { repo, envrc }
                        if live
                            && !repo.trim().is_empty()
                            && active_project
                                .as_deref()
                                .is_none_or(|proj| proj == run_project) =>
                    {
                        let content_digest =
                            envrc_content_digest(&run_project, &repo, &envrc);
                        if !is_already_decided(
                            state,
                            &run_project,
                            &repo,
                            &content_digest,
                        ) {
                            let inbox_item_id = envrc_item_id(&repo);
                            let revision = digest((
                                &run_project,
                                &repo,
                                &run_str,
                                &content_digest,
                                &inbox_item_id,
                            ));
                            composer_pending = Some(PendingDecision {
                                project_id: run_project.clone(),
                                repo: repo.clone(),
                                run_id: run_str,
                                content_digest: content_digest.clone(),
                                revision,
                                inbox_item_id,
                            });
                            composer_target = Some(ReviewTarget {
                                project_id: run_project,
                                repo,
                                content_digest,
                                envrc,
                            });
                        }
                    }
                    _ => {}
                }
            }

            // Collect live `Asked` runs in the active project for Inbox,
            // deduplicated by repository keeping the minimum `run_id`.
            let mut asked_by_repo: BTreeMap<String, (String, String)> =
                BTreeMap::new();
            if let Some(project_id) = active_project.as_deref() {
                for run in &workspace.synced.runs {
                    if !run.status.is_live()
                        || run.project.as_str() != project_id
                    {
                        continue;
                    }
                    let Some(DirenvRecord::Asked { repo, envrc }) =
                        read_run_record(run)
                    else {
                        continue;
                    };
                    if repo.trim().is_empty() {
                        continue;
                    }
                    let run_str = run.id.0.to_string();
                    match asked_by_repo.get_mut(&repo) {
                        Some((best_run, best_envrc)) => {
                            if run_str < *best_run {
                                *best_run = run_str;
                                *best_envrc = envrc;
                            }
                        }
                        None => {
                            asked_by_repo.insert(repo, (run_str, envrc));
                        }
                    }
                }
            }

            let mut inbox_pending = Vec::new();
            let mut inbox_targets: Vec<ReviewTarget> = Vec::new();
            if let Some(project_id) = active_project.as_deref() {
                for (repo, (run_id, envrc)) in asked_by_repo {
                    if inbox_pending.len() >= MAX_INBOX_PENDING {
                        break;
                    }
                    let content_digest =
                        envrc_content_digest(project_id, &repo, &envrc);
                    if is_already_decided(
                        state,
                        project_id,
                        &repo,
                        &content_digest,
                    ) {
                        continue;
                    }
                    let inbox_item_id = envrc_item_id(&repo);
                    let revision = digest((
                        project_id,
                        &repo,
                        &run_id,
                        &content_digest,
                        &inbox_item_id,
                    ));
                    inbox_pending.push(PendingDecision {
                        project_id: project_id.to_owned(),
                        repo: repo.clone(),
                        run_id,
                        content_digest: content_digest.clone(),
                        revision,
                        inbox_item_id,
                    });
                    inbox_targets.push(ReviewTarget {
                        project_id: project_id.to_owned(),
                        repo,
                        content_digest,
                        envrc,
                    });
                }
            }

            // Project menu toggles for the active project.
            let settings = read_settings(workspace);
            let mut menu_project = None;
            let mut direnv_installed = false;
            let mut menu_repos = Vec::new();
            if let Some(project_id) = active_project.as_deref()
                && let Some(data) = read_project_data(workspace, project_id)
            {
                direnv_installed = data.direnv;
                if !data.envrc.is_empty() {
                    menu_project = Some(project_id.to_owned());
                    for repo in data.envrc.into_iter().take(MAX_MENU_REPOS) {
                        let enabled = settings.repos.get(&repo) == Some(&true);
                        let revision = digest((
                            project_id,
                            &repo,
                            enabled,
                            direnv_installed,
                        ));
                        menu_repos.push(MenuRepo {
                            project_id: project_id.to_owned(),
                            repo,
                            enabled,
                            revision,
                        });
                    }
                }
            }

            // Resolve the trusted native review target strictly against live
            // undecided state in the current active project.
            let review = active_review
                .as_ref()
                .and_then(|active| {
                    if active_project
                        .as_deref()
                        .is_some_and(|proj| proj != active.project_id)
                    {
                        return None;
                    }
                    composer_target
                        .iter()
                        .chain(inbox_targets.iter())
                        .find(|target| {
                            target.project_id == active.project_id
                                && target.repo == active.repo
                                && target.content_digest
                                    == active.content_digest
                        })
                        .cloned()
                })
                .or(composer_target);

            let has_review_slot = review.is_some();

            let has_any = banner != BannerState::None
                || composer_pending.is_some()
                || !inbox_pending.is_empty()
                || menu_project.is_some();
            if !has_any {
                return None;
            }

            let revision = digest((
                &banner,
                &composer_pending,
                &inbox_pending,
                &menu_project,
                direnv_installed,
                &menu_repos,
                has_review_slot,
            ));

            Some(Self {
                view: View {
                    revision,
                    banner,
                    composer_pending,
                    inbox_pending,
                    menu_project,
                    direnv_installed,
                    menu_repos,
                    has_review_slot,
                },
                review,
            })
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(&self, state: &mut RuneShellState, binding: &Binding) {
        let Some(live) = Self::capture(state) else {
            return;
        };
        if !live.admits(binding) {
            return;
        }
        match &binding.action {
            Action::OpenReview {
                project_id,
                repo,
                content_digest,
            } => {
                write_active_review(
                    state,
                    &ActiveReview {
                        project_id: project_id.clone(),
                        repo: repo.clone(),
                        content_digest: content_digest.clone(),
                    },
                );
            }
            Action::Reload { run_id } => {
                state.pending_workspace_events.push(
                    WorkspaceEvent::PluginAct {
                        plugin: PLUGIN.to_owned(),
                        action: json!({
                            "act": "reload",
                            "run": run_id,
                        }),
                        asker: None,
                        setup_scope: None,
                        request: Some(OperationId::new().to_string()),
                    },
                );
            }
            Action::ToggleMenuRepo {
                project_id,
                repo,
                load,
            } => {
                clear_decided(state, project_id, repo);
                state.pending_workspace_events.push(
                    WorkspaceEvent::PluginAct {
                        plugin: PLUGIN.to_owned(),
                        action: json!({
                            "act": "decide",
                            "repo": repo,
                            "load": load,
                        }),
                        asker: None,
                        setup_scope: None,
                        request: Some(OperationId::new().to_string()),
                    },
                );
            }
        }
    }

    /// Renders the trusted native `.envrc` file review card (`REVIEW_SLOT`).
    ///
    /// Both `Load it` and `Run without it` are bound directly to the reviewed
    /// `(project_id, repo, content_digest)` and re-validated against live host
    /// state before emitting `Act::Decide`.
    pub(super) fn draw_review(&self, theme: &Theme) -> Option<El> {
        let target = self.review.as_ref()?;
        let load_project = target.project_id.clone();
        let load_repo = target.repo.clone();
        let load_digest = target.content_digest.clone();
        let decline_project = target.project_id.clone();
        let decline_repo = target.repo.clone();
        let decline_digest = target.content_digest.clone();

        let code = col()
            .key("direnv-review-envrc")
            .w_full()
            .padding(sp(2.0))
            .fill(theme.well)
            .radius(radius::CARD)
            .border(size::LINE, theme.border)
            .gap(sp(1.0))
            .child(
                text(".envrc")
                    .font(mono_style(12.0, Weight::SEMIBOLD))
                    .color(theme.muted),
            )
            .child(
                text(target.envrc.trim_end().to_owned())
                    .font(mono_style(13.0, Weight::NORMAL))
                    .color(theme.text),
            );

        let buttons = row()
            .gap(sp(2.0))
            .child(
                pieces::btn(
                    "Load it",
                    BtnKind::Primary,
                    BtnSize::Medium,
                    theme,
                )
                .key("direnv-review-load")
                .on_press(move |state: &mut RuneShellState| {
                    submit_reviewed_decision(
                        state,
                        &load_project,
                        &load_repo,
                        &load_digest,
                        true,
                    );
                }),
            )
            .child(
                pieces::btn(
                    "Run without it",
                    BtnKind::Secondary,
                    BtnSize::Medium,
                    theme,
                )
                .key("direnv-review-decline")
                .on_press(move |state: &mut RuneShellState| {
                    submit_reviewed_decision(
                        state,
                        &decline_project,
                        &decline_repo,
                        &decline_digest,
                        false,
                    );
                }),
            );

        Some(
            col()
                .key("direnv-review-slot")
                .w_full()
                .padding(sp(3.0))
                .fill(theme.card)
                .radius(radius::CARD)
                .border(size::LINE, theme.border)
                .gap(sp(2.0))
                .child(
                    row()
                        .gap(sp(2.0))
                        .child(
                            text(format!("Load {}'s .envrc?", target.repo))
                                .font(text_style_weighted(
                                    Type::BODY,
                                    Weight::SEMIBOLD,
                                ))
                                .color(theme.text),
                        )
                        .child(
                            text("asked once")
                                .font(text_style(Type::CAPTION))
                                .color(theme.muted),
                        ),
                )
                .child(code)
                .child(buttons),
        )
    }
}

/// Validates and dispatches a reviewed `.envrc` decision against live host
/// state.
///
/// Rejects (returns `false`, emits zero events) when:
/// - the active project switched since review opened,
/// - the `.envrc` content mutated (`content_digest` mismatch),
/// - no live `Asked` request exists for `(project_id, repo)`, or
/// - this exact `(project_id, repo, content_digest)` was already decided from
///   another surface.
pub(crate) fn submit_reviewed_decision(
    state: &mut RuneShellState,
    project_id: &str,
    repo: &str,
    content_digest: &str,
    load: bool,
) -> bool {
    if project_id.is_empty() || repo.is_empty() || content_digest.is_empty() {
        return false;
    }
    if is_already_decided(state, project_id, repo, content_digest) {
        clear_active_review(state);
        return false;
    }
    let live_matches = state.with_workspace(|workspace| {
        if workspace
            .active_project_id()
            .is_some_and(|active| active.as_str() != project_id)
        {
            return false;
        }
        workspace.synced.runs.iter().any(|run| {
            run.status.is_live()
                && run.project.as_str() == project_id
                && matches!(
                    read_run_record(run),
                    Some(DirenvRecord::Asked {
                        repo: ref live_repo,
                        ref envrc,
                    }) if live_repo == repo
                        && envrc_content_digest(project_id, live_repo, envrc)
                            == content_digest
                )
        })
    });
    if !live_matches {
        clear_active_review(state);
        return false;
    }

    write_decided(
        state,
        project_id,
        repo,
        &DecidedRecord {
            content_digest: content_digest.to_owned(),
            load,
        },
    );
    clear_active_review(state);
    state
        .pending_workspace_events
        .push(WorkspaceEvent::PluginAct {
            plugin: PLUGIN.to_owned(),
            action: json!({
                "act": "decide",
                "repo": repo,
                "load": load,
            }),
            asker: None,
            setup_scope: None,
            request: Some(OperationId::new().to_string()),
        });
    true
}
