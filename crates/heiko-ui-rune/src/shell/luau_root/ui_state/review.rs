//! Direct `window.state` projections for Review & ship and Compare forks.

use heiko_agent::tool::RunId;
use heiko_ui_state::{
    pull_request::{Checks, PrCommit, PrState, PullRequest, Review, Revisions},
    route::Route,
    ship::{
        Freshness as ShipFreshness,
        Pending,
        STEPS,
        ShipIntent,
        Stage,
        ValidationKind,
        short,
    },
    view::{CodeState, FileKind, FileStat, RunStatus, RunView},
    workspace::{headless::HeadlessWorkspace, replies},
};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::{
    shell::luau_root::{
        canonical_digest as digest,
        display_capped as display,
        native_diff,
    },
    state::RuneShellState,
};

pub(in crate::shell::luau_root) const MAX_REPOS: usize = 32;
const MAX_COMMITS: usize = 64;
const MAX_VALIDATIONS: usize = 64;
const MAX_BLOCKERS: usize = 32;
const MAX_BETWEEN_FILES: usize = 64;

/// Inserts `review_status`, `review_draft`, `review_open`, `review_merge`,
/// and `compare_forks` into `window.state` when their routes are active.
pub(super) fn insert(map: &mut Map<String, Value>, state: &RuneShellState) {
    let review_bundle = state.with_workspace(|workspace| {
        let Route::PullRequest(run_id) = workspace.route() else {
            return None;
        };
        let run_id = run_id.clone();
        let has_native_diff =
            native_diff::Projection::capture(state, workspace).is_some();
        let selected_repo = state
            .review_selected_repo
            .as_ref()
            .map(|(id, repo)| (id, repo.as_str()));
        let status = capture_review_status(
            workspace,
            &run_id,
            selected_repo,
            has_native_diff,
        );
        let draft = capture_review_draft(workspace, &run_id);
        let open = capture_review_open(workspace, &run_id);
        let merge = capture_review_merge(workspace, &run_id);
        Some((status, draft, open, merge))
    });

    if let Some((status, draft, open, merge)) = review_bundle {
        map.insert(
            "review_status".into(),
            serde_json::to_value(status).expect("ui_state review_status"),
        );
        map.insert(
            "review_draft".into(),
            serde_json::to_value(draft).expect("ui_state review_draft"),
        );
        map.insert(
            "review_open".into(),
            serde_json::to_value(open).expect("ui_state review_open"),
        );
        map.insert(
            "review_merge".into(),
            serde_json::to_value(merge).expect("ui_state review_merge"),
        );
    }

    if let Some(compare) = capture_compare_forks(state) {
        map.insert(
            "compare_forks".into(),
            serde_json::to_value(compare).expect("ui_state compare_forks"),
        );
    }
}

/// Returns true only for safe `http://` or `https://` external URLs with a
/// non-empty host and no whitespace or control characters.
pub(in crate::shell::luau_root) fn is_safe_external_url(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    let Some(rest) = rest else {
        return false;
    };
    if rest.is_empty() || url.len() > 2048 {
        return false;
    }
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty() && !host.starts_with('.')
}

pub(in crate::shell::luau_root) struct PrRepoEntry<'a> {
    pub repo: &'a str,
    pub name: &'a str,
    pub head: &'a str,
    pub base: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    pub state: &'a PrState,
    pub revisions: &'a Revisions,
    pub commits: &'a [PrCommit],
}

pub(in crate::shell::luau_root) fn collect_pr_repos(
    pr: &PullRequest,
    max_repos: usize,
) -> Vec<PrRepoEntry<'_>> {
    let mut entries = Vec::new();
    if !pr.repo.is_empty() && entries.len() < max_repos {
        entries.push(PrRepoEntry {
            repo: pr.repo.as_str(),
            name: if pr.repo_name.is_empty() {
                pr.repo.as_str()
            } else {
                pr.repo_name.as_str()
            },
            head: pr.head.as_str(),
            base: pr.base.as_str(),
            title: pr.title.as_str(),
            body: pr.body.as_str(),
            state: &pr.state,
            revisions: &pr.revisions,
            commits: &pr.commits,
        });
    }
    for sib in &pr.siblings {
        if entries.len() >= max_repos {
            break;
        }
        entries.push(PrRepoEntry {
            repo: sib.repo.as_str(),
            name: if sib.repo_name.is_empty() {
                sib.repo.as_str()
            } else {
                sib.repo_name.as_str()
            },
            head: sib.head.as_str(),
            base: sib.base.as_str(),
            title: sib.title.as_str(),
            body: sib.body.as_str(),
            state: &sib.state,
            revisions: &sib.revisions,
            commits: &sib.commits,
        });
    }
    entries
}

pub(in crate::shell::luau_root) fn head_revision_for(
    run: Option<&RunView>,
    repo: &str,
    name: &str,
) -> Option<String> {
    run.and_then(|r| r.heads.get(name).or_else(|| r.heads.get(repo)).cloned())
}

fn format_ship_error(error: Option<&str>) -> Option<String> {
    error.filter(|e| !e.is_empty()).map(|e| display(e, 320))
}

fn pr_state_label(state: &PrState) -> String {
    match state {
        PrState::Draft => "Draft".to_owned(),
        PrState::Creating => "Opening...".to_owned(),
        PrState::Opened { number, .. } => format!("Open #{number}"),
        PrState::Merging { number, .. } => format!("Merging #{number}"),
        PrState::Merged { number, .. } => format!("Merged #{number}"),
        PrState::Closed { number, .. } => format!("Closed #{number}"),
        PrState::Failed(msg) => format!("Failed: {}", display(msg, 120)),
    }
}

fn stage_key(stage: Stage) -> &'static str {
    match stage {
        Stage::Working => "working",
        Stage::Review => "review",
        Stage::Writing => "writing",
        Stage::Draft => "draft",
        Stage::Outdated => "outdated",
        Stage::Opening => "opening",
        Stage::InReview => "in_review",
        Stage::Ready => "ready",
        Stage::Merging => "merging",
        Stage::Merged => "merged",
        Stage::Closed => "closed",
        Stage::Failed => "failed",
    }
}

fn review_label(review: Review) -> &'static str {
    match review {
        Review::None => "Review: none",
        Review::Pending => "Review: pending",
        Review::Approved => "Review: approved",
        Review::ChangesRequested => "Review: changes requested",
    }
}

fn checks_outcome_label(checks: Checks) -> &'static str {
    match checks {
        Checks::Running => "running",
        Checks::Passed => "passed",
        Checks::Failed => "failed",
        Checks::None => "none",
    }
}

fn title_slot_name(run: &str, repo: &str) -> String {
    format!("native/pr-title/{run}/{repo}")
}

fn body_slot_name(run: &str, repo: &str) -> String {
    format!("native/pr-body/{run}/{repo}")
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Freshness {
    Current {},
    Stale {
        now_revision: String,
        now_short: String,
    },
    Unknown {},
}

#[derive(Serialize)]
struct Link {
    label: String,
    target: String,
}

#[derive(Serialize)]
struct RepoStatus {
    repo: String,
    name: String,
    head_branch: String,
    base_branch: String,
    state_label: String,
    selected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pushed: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    head_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    link: Option<Link>,
}

#[derive(Serialize)]
struct ValidationItem {
    repo: String,
    kind: String,
    outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    on_revision: Option<String>,
    on_short: String,
    freshness: Freshness,
    vouches: bool,
}

#[derive(Serialize)]
struct CommitItem {
    title: String,
    added: u32,
    removed: u32,
}

#[derive(Serialize)]
struct ReviewStatusState {
    run: String,
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    summary: Option<String>,
    stage: String,
    stage_key: String,
    step: usize,
    steps: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    review_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    blockers: Vec<String>,
    behind: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    selected_repo: Option<String>,
    repos: Vec<RepoStatus>,
    validations: Vec<ValidationItem>,
    commits: Vec<CommitItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diff_slot: Option<String>,
}

fn capture_review_status(
    workspace: &HeadlessWorkspace,
    run_id: &RunId,
    selected_repo: Option<(&RunId, &str)>,
    has_native_diff: bool,
) -> ReviewStatusState {
    let run = workspace.synced.runs.iter().find(|r| &r.id == run_id);
    let pr = workspace.synced.pull_requests.get(run_id);
    let ship = workspace.review_ship(run_id);

    let title_raw = pr
        .map(|p| p.title.as_str())
        .filter(|t| !t.is_empty())
        .or_else(|| run.map(|r| r.title.as_str()))
        .filter(|t| !t.is_empty())
        .unwrap_or("Run");
    let title = display(title_raw, 200);
    let summary = pr
        .map(|p| p.summary.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| display(s, 320));

    let raw_repos = pr
        .map(|p| collect_pr_repos(p, MAX_REPOS))
        .unwrap_or_default();
    let requested_repo = selected_repo
        .filter(|(id, _)| *id == run_id)
        .map(|(_, repo)| repo);
    let chosen_repo = requested_repo
        .filter(|wanted| raw_repos.iter().any(|entry| entry.repo == *wanted))
        .map(str::to_owned)
        .or_else(|| raw_repos.first().map(|entry| entry.repo.to_owned()));

    let mut repos = Vec::with_capacity(raw_repos.len());
    let mut commits = Vec::new();
    let mut active_review = None;

    for entry in &raw_repos {
        let selected = chosen_repo.as_deref() == Some(entry.repo);
        let link = entry.state.number_and_url().and_then(|(_, url)| {
            is_safe_external_url(url).then(|| Link {
                label: "Open on GitHub".to_owned(),
                target: url.to_owned(),
            })
        });
        let head_revision = head_revision_for(run, entry.repo, entry.name);
        if selected {
            commits = entry
                .commits
                .iter()
                .take(MAX_COMMITS)
                .map(|c| CommitItem {
                    title: display(&c.title, 200),
                    added: c.added,
                    removed: c.removed,
                })
                .collect();
            if let PrState::Opened { review, .. } = entry.state {
                active_review = Some(review_label(*review).to_owned());
            }
        }
        repos.push(RepoStatus {
            repo: entry.repo.to_owned(),
            name: display(entry.name, 120),
            head_branch: display(entry.head, 120),
            base_branch: display(entry.base, 120),
            state_label: pr_state_label(entry.state),
            selected,
            revision: entry.revisions.revision.clone(),
            pushed: entry.revisions.pushed.clone(),
            head_revision,
            link,
        });
    }

    if active_review.is_none()
        && let Some(pr) = pr
        && let PrState::Opened { review, .. } = &pr.state
    {
        active_review = Some(review_label(*review).to_owned());
    }

    let validations: Vec<ValidationItem> = ship
        .validations
        .iter()
        .take(MAX_VALIDATIONS)
        .map(|v| {
            let outcome = match v.kind {
                ValidationKind::Tests => {
                    display(v.summary.as_deref().unwrap_or(""), 160)
                }
                ValidationKind::Checks => {
                    checks_outcome_label(v.outcome).to_owned()
                }
            };
            let on_short =
                v.on.as_deref()
                    .map_or_else(|| "-".to_owned(), |r| short(r).to_owned());
            let freshness = match &v.freshness {
                ShipFreshness::Current => Freshness::Current {},
                ShipFreshness::Stale { now } => Freshness::Stale {
                    now_revision: now.clone(),
                    now_short: short(now).to_owned(),
                },
                ShipFreshness::Unknown => Freshness::Unknown {},
            };
            ValidationItem {
                repo: display(&v.repo, 120),
                kind: v.kind.label().to_owned(),
                outcome,
                on_revision: v.on.clone(),
                on_short,
                freshness,
                vouches: v.vouches(),
            }
        })
        .collect();

    let blockers: Vec<String> = ship
        .blockers
        .iter()
        .take(MAX_BLOCKERS)
        .map(|b| display(b, 320))
        .collect();
    let behind: Vec<String> = ship
        .behind
        .iter()
        .take(MAX_REPOS)
        .map(|r| display(r, 120))
        .collect();
    let error = format_ship_error(ship.error.as_deref());
    let diff_slot = has_native_diff.then(|| native_diff::SLOT.to_owned());

    ReviewStatusState {
        run: run_id.0.to_string(),
        title,
        summary,
        stage: ship.stage.label().to_owned(),
        stage_key: stage_key(ship.stage).to_owned(),
        step: ship.stage.step(),
        steps: STEPS.iter().map(|s| (*s).to_owned()).collect(),
        review_label: active_review,
        error,
        blockers,
        behind,
        selected_repo: chosen_repo,
        repos,
        validations,
        commits,
        diff_slot,
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum WriteState {
    Unavailable {},
    Ready {},
    Writing {},
    Failed { message: String },
}

#[derive(Serialize)]
struct RepoDraft {
    repo: String,
    name: String,
    head_branch: String,
    base_branch: String,
    editable: bool,
    title_slot: String,
    body_slot: String,
    title: String,
    body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    state_label: Option<String>,
}

#[derive(Serialize)]
struct ReviewDraftState {
    run: String,
    write_state: WriteState,
    can_write: bool,
    write_label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    repos: Vec<RepoDraft>,
}

fn capture_review_draft(
    workspace: &HeadlessWorkspace,
    run_id: &RunId,
) -> ReviewDraftState {
    let run_str = run_id.0.to_string();
    let pr = workspace.synced.pull_requests.get(run_id);
    let ship = workspace.review_ship(run_id);
    let editable = workspace.can_edit_pull_request(run_id);
    let can_write = ship.actions.contains(&ShipIntent::Write);
    let pending_write = matches!(
        workspace.ship.get(run_id).and_then(|flow| flow.pending),
        Some(Pending::Writing)
    );
    let error = format_ship_error(ship.error.as_deref());

    let write_state = if ship.stage == Stage::Writing || pending_write {
        WriteState::Writing {}
    } else if ship.stage == Stage::Failed {
        WriteState::Failed {
            message: error
                .clone()
                .unwrap_or_else(|| "Pull request write failed.".to_owned()),
        }
    } else if can_write {
        WriteState::Ready {}
    } else {
        WriteState::Unavailable {}
    };

    let write_label = match ship.stage {
        Stage::Draft | Stage::Outdated | Stage::Failed => {
            "Write again".to_owned()
        }
        _ => "Write".to_owned(),
    };

    let raw_repos = pr
        .map(|p| collect_pr_repos(p, MAX_REPOS))
        .unwrap_or_default();
    let mut repos = Vec::with_capacity(raw_repos.len());

    for entry in &raw_repos {
        let (title, body) = workspace
            .pull_request_text(run_id, entry.repo)
            .unwrap_or_else(|| (entry.title.to_owned(), entry.body.to_owned()));
        repos.push(RepoDraft {
            repo: entry.repo.to_owned(),
            name: display(entry.name, 120),
            head_branch: display(entry.head, 120),
            base_branch: display(entry.base, 120),
            editable,
            title_slot: title_slot_name(&run_str, entry.repo),
            body_slot: body_slot_name(&run_str, entry.repo),
            title,
            body,
            state_label: Some(pr_state_label(entry.state)),
        });
    }

    ReviewDraftState {
        run: run_str,
        write_state,
        can_write,
        write_label,
        error,
        repos,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub(in crate::shell::luau_root) struct OpenRepoSnapshot {
    pub repo: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_revision: Option<String>,
    pub base: String,
    pub title: String,
    pub body: String,
}

impl OpenRepoSnapshot {
    fn is_openable(&self) -> bool {
        !self.repo.is_empty()
            && !self.base.is_empty()
            && self
                .head_revision
                .as_deref()
                .is_some_and(|rev| !rev.is_empty())
    }
}

pub(in crate::shell::luau_root) fn evaluate_review_open(
    workspace: &HeadlessWorkspace,
    run_id: &RunId,
) -> (Vec<OpenRepoSnapshot>, bool, String) {
    let run = workspace.synced.runs.iter().find(|r| &r.id == run_id);
    let pr = workspace.synced.pull_requests.get(run_id);
    let ship = workspace.review_ship(run_id);

    let (repos, all_current) = pr
        .map(|p| {
            let mut all_current = p.total_prs() <= MAX_REPOS;
            let mut entries = Vec::new();
            for entry in collect_pr_repos(p, MAX_REPOS) {
                let head_revision =
                    head_revision_for(run, entry.repo, entry.name);
                let head_matches_draft = match (
                    head_revision.as_deref(),
                    entry.revisions.revision.as_deref(),
                ) {
                    (Some(head), Some(draft_rev)) => {
                        !head.is_empty()
                            && !draft_rev.is_empty()
                            && head == draft_rev
                    }
                    _ => false,
                };
                let (title, body) = workspace
                    .pull_request_text(run_id, entry.repo)
                    .unwrap_or_else(|| {
                        (entry.title.to_owned(), entry.body.to_owned())
                    });
                let snapshot = OpenRepoSnapshot {
                    repo: entry.repo.to_owned(),
                    head_revision,
                    base: entry.base.to_owned(),
                    title,
                    body,
                };
                all_current &= head_matches_draft && snapshot.is_openable();
                entries.push(snapshot);
            }
            entries.sort();
            let ready = !entries.is_empty() && all_current;
            (entries, ready)
        })
        .unwrap_or_else(|| (Vec::new(), false));

    let host_allows_open = ship.stage == Stage::Draft
        && ship.actions.contains(&ShipIntent::Open)
        && ship.behind.is_empty()
        && all_current;

    let proposal_version = digest((
        run_id.0.as_ref(),
        pr.map(|p| (p.draft, p.keep_pushing)),
        &repos,
    ));

    (repos, host_allows_open, proposal_version)
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum OpenState {
    Unavailable,
    Ready,
    Opening,
    Failed,
    Opened,
}

#[derive(Serialize)]
struct ReviewOpenState {
    run: String,
    proposal_version: String,
    state: OpenState,
    can_open: bool,
    can_retry: bool,
    label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    outcome: Option<String>,
}

fn capture_review_open(
    workspace: &HeadlessWorkspace,
    run_id: &RunId,
) -> ReviewOpenState {
    let pr = workspace.synced.pull_requests.get(run_id);
    let ship = workspace.review_ship(run_id);
    let (repos, host_allows_open, proposal_version) =
        evaluate_review_open(workspace, run_id);

    let pr_open = pr.is_some_and(PullRequest::is_open);
    let run_error =
        format_ship_error(ship.error.as_deref()).or_else(|| {
            match pr.map(|p| &p.state) {
                Some(PrState::Failed(msg)) if !msg.is_empty() => {
                    Some(display(msg, 320))
                }
                _ => None,
            }
        });

    let (state, can_open, can_retry, label, error, outcome) =
        if matches!(ship.stage, Stage::Merging | Stage::Merged | Stage::Closed)
        {
            (
                OpenState::Unavailable,
                false,
                false,
                "Open pull request".to_owned(),
                None,
                None,
            )
        } else if pr_open {
            let count = repos.len().max(1);
            let text = if count > 1 {
                format!("Opened {count} pull requests")
            } else {
                "Opened pull request".to_owned()
            };
            (
                OpenState::Opened,
                false,
                false,
                "Opened".to_owned(),
                None,
                Some(text),
            )
        } else if ship.stage == Stage::Opening {
            (
                OpenState::Opening,
                false,
                false,
                "Opening...".to_owned(),
                None,
                None,
            )
        } else if pr.is_some() && run_error.is_some() {
            if host_allows_open {
                (
                    OpenState::Failed,
                    true,
                    true,
                    "Retry open".to_owned(),
                    run_error,
                    None,
                )
            } else {
                (
                    OpenState::Failed,
                    false,
                    false,
                    "Open pull request".to_owned(),
                    run_error,
                    None,
                )
            }
        } else if host_allows_open {
            (
                OpenState::Ready,
                true,
                false,
                "Open pull request".to_owned(),
                None,
                None,
            )
        } else {
            (
                OpenState::Unavailable,
                false,
                false,
                "Open pull request".to_owned(),
                None,
                None,
            )
        };

    ReviewOpenState {
        run: run_id.0.to_string(),
        proposal_version,
        state,
        can_open,
        can_retry,
        label,
        error,
        outcome,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub(in crate::shell::luau_root) struct MergeRepoRevision {
    pub repo: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pushed_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checks_on: Option<String>,
}

impl MergeRepoRevision {
    fn is_validated_current(&self) -> bool {
        let (Some(head), Some(pr), Some(pushed), Some(checks)) = (
            self.head_revision.as_deref(),
            self.pr_revision.as_deref(),
            self.pushed_revision.as_deref(),
            self.checks_on.as_deref(),
        ) else {
            return false;
        };
        !head.is_empty()
            && !pr.is_empty()
            && !pushed.is_empty()
            && !checks.is_empty()
            && head == pr
            && checks == pushed
    }
}

pub(in crate::shell::luau_root) fn evaluate_review_merge(
    workspace: &HeadlessWorkspace,
    run_id: &RunId,
) -> (Vec<MergeRepoRevision>, bool, String) {
    let run = workspace.synced.runs.iter().find(|r| &r.id == run_id);
    let pr = workspace.synced.pull_requests.get(run_id);
    let ship = workspace.review_ship(run_id);

    let mut revisions: Vec<MergeRepoRevision> = pr
        .map(|p| {
            collect_pr_repos(p, MAX_REPOS)
                .into_iter()
                .map(|entry| MergeRepoRevision {
                    repo: entry.repo.to_owned(),
                    head_revision: head_revision_for(
                        run, entry.repo, entry.name,
                    ),
                    pr_revision: entry.revisions.revision.clone(),
                    pushed_revision: entry.revisions.pushed.clone(),
                    checks_on: entry.revisions.checks_on.clone(),
                })
                .collect()
        })
        .unwrap_or_default();
    revisions.sort();
    let all_validated = !revisions.is_empty()
        && revisions
            .iter()
            .all(MergeRepoRevision::is_validated_current);
    let host_allows_merge = ship.stage == Stage::Ready
        && ship.actions.contains(&ShipIntent::Merge)
        && all_validated;
    let revisions_digest = digest((run_id.0.as_ref(), &revisions));
    (revisions, host_allows_merge, revisions_digest)
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum MergeState {
    Unavailable,
    Ready,
    Merging,
    Failed,
    Merged,
}

#[derive(Serialize)]
struct ReviewMergeState {
    run: String,
    revisions_digest: String,
    state: MergeState,
    can_merge: bool,
    can_retry: bool,
    label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    outcome: Option<String>,
}

fn capture_review_merge(
    workspace: &HeadlessWorkspace,
    run_id: &RunId,
) -> ReviewMergeState {
    let pr = workspace.synced.pull_requests.get(run_id);
    let ship = workspace.review_ship(run_id);
    let (revisions, host_allows_merge, revisions_digest) =
        evaluate_review_merge(workspace, run_id);

    let pr_open = pr.is_some_and(PullRequest::is_open);
    let run_error = format_ship_error(ship.error.as_deref());

    let (state, can_merge, can_retry, label, error, outcome) =
        if ship.stage == Stage::Merged {
            let count = revisions.len().max(1);
            let text = if count > 1 {
                format!("Merged {count} pull requests")
            } else {
                "Merged pull request".to_owned()
            };
            (
                MergeState::Merged,
                false,
                false,
                "Merged".to_owned(),
                None,
                Some(text),
            )
        } else if ship.stage == Stage::Merging {
            (
                MergeState::Merging,
                false,
                false,
                "Merging...".to_owned(),
                None,
                None,
            )
        } else if pr_open && run_error.is_some() {
            if host_allows_merge {
                (
                    MergeState::Failed,
                    true,
                    true,
                    "Retry merge".to_owned(),
                    run_error,
                    None,
                )
            } else {
                (
                    MergeState::Failed,
                    false,
                    false,
                    "Merge".to_owned(),
                    run_error,
                    None,
                )
            }
        } else if host_allows_merge {
            (
                MergeState::Ready,
                true,
                false,
                "Merge".to_owned(),
                None,
                None,
            )
        } else {
            (
                MergeState::Unavailable,
                false,
                false,
                "Merge".to_owned(),
                None,
                None,
            )
        };

    ReviewMergeState {
        run: run_id.0.to_string(),
        revisions_digest,
        state,
        can_merge,
        can_retry,
        label,
        error,
        outcome,
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum BranchRole {
    Main,
    Fork,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum FileChangeKind {
    Added,
    Modified,
    Removed,
}

#[derive(Serialize)]
struct FileDiffSummary {
    path: String,
    kind: FileChangeKind,
    added: usize,
    removed: usize,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum DiffState {
    Idle,
    Loading,
    Unavailable { reason: String },
    Ready { between: Vec<FileDiffSummary> },
}

#[derive(Serialize)]
struct BranchCard {
    role: BranchRole,
    run_id: String,
    title: String,
    status: String,
    model: String,
    turn_summary: String,
    diff_summary: String,
}

#[derive(Serialize)]
struct ConfirmDrop {
    main_id: String,
    fork_id: String,
}

#[derive(Serialize)]
struct CompareForksState {
    main_id: String,
    fork_id: String,
    main_card: BranchCard,
    fork_card: BranchCard,
    diff_state: DiffState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pending_confirm: Option<ConfirmDrop>,
    can_back: bool,
}

fn run_status_label(status: &RunStatus) -> &'static str {
    match status {
        RunStatus::Planning => "Planning",
        RunStatus::Running => "Running",
        RunStatus::Finished(_) => "Finished",
        RunStatus::Interrupted => "Interrupted",
    }
}

fn map_file_kind(kind: FileKind) -> FileChangeKind {
    match kind {
        FileKind::Added => FileChangeKind::Added,
        FileKind::Modified => FileChangeKind::Modified,
        FileKind::Removed => FileChangeKind::Removed,
    }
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

fn build_branch_card(
    state: &RuneShellState,
    role: BranchRole,
    run_id: &RunId,
    run_view: Option<&RunView>,
    diff_summary: String,
) -> BranchCard {
    let summary = state.runs.iter().find(|r| r.id == run_id.0.as_ref());
    let fallback_title = summary
        .map(|r| r.title.as_str())
        .unwrap_or(run_id.0.as_ref());
    let fallback_model = summary.map(|r| r.model.as_str()).unwrap_or("");
    let fallback_status = summary.map(|r| r.status.label()).unwrap_or("Ready");
    let title = run_view
        .map(|r| r.title.as_str())
        .filter(|t| !t.is_empty())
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

    BranchCard {
        role,
        run_id: run_id.0.to_string(),
        title: display(title, 200),
        status: display(status, 60),
        model: display(model, 120),
        turn_summary: display(&turn_summary, 120),
        diff_summary: display(&diff_summary, 240),
    }
}

fn capture_compare_forks(state: &RuneShellState) -> Option<CompareForksState> {
    let (main_id, fork_id, main_view, fork_view, code_state, can_back) = state
        .with_workspace(|ws| {
            let Route::Compare { main, fork } = ws.route() else {
                return None;
            };
            let main_id = main.clone();
            let fork_id = fork.clone();
            let main_view =
                ws.synced.runs.iter().find(|r| r.id == main_id).cloned();
            let fork_view =
                ws.synced.runs.iter().find(|r| r.id == fork_id).cloned();
            let code_state = ws
                .synced
                .branch_code
                .get(&(main_id.clone(), fork_id.clone()))
                .cloned();
            let can_back = ws.can_go_back();
            Some((main_id, fork_id, main_view, fork_view, code_state, can_back))
        })?;

    let both_active = main_id != fork_id
        && main_view.as_ref().is_some_and(|r| r.ending.is_none())
        && fork_view.as_ref().is_some_and(|r| r.ending.is_none());

    let pending_confirm = (both_active
        && state.compare_drop_confirm.as_ref()
            == Some(&(main_id.clone(), fork_id.clone())))
    .then(|| ConfirmDrop {
        main_id: main_id.0.to_string(),
        fork_id: fork_id.0.to_string(),
    });

    let (main_diff, fork_diff, diff_state) = match code_state {
        Some(CodeState::Ready(code)) => {
            let between = code
                .between
                .iter()
                .take(MAX_BETWEEN_FILES)
                .map(|change| FileDiffSummary {
                    path: display(&change.stat.path, 240),
                    kind: map_file_kind(change.stat.kind),
                    added: change.stat.added,
                    removed: change.stat.removed,
                })
                .collect();
            (
                branch_files_summary(&code.main),
                branch_files_summary(&code.fork),
                DiffState::Ready { between },
            )
        }
        Some(CodeState::Loading) => (
            "Loading main branch diff...".to_owned(),
            "Loading fork branch diff...".to_owned(),
            DiffState::Loading,
        ),
        Some(CodeState::Unavailable(reason)) => (
            "Diff unavailable.".to_owned(),
            "Diff unavailable.".to_owned(),
            DiffState::Unavailable {
                reason: display(&reason, 240),
            },
        ),
        None => (
            "Main branch ready for comparison.".to_owned(),
            "Fork branch ready for comparison.".to_owned(),
            DiffState::Idle,
        ),
    };

    let main_card = build_branch_card(
        state,
        BranchRole::Main,
        &main_id,
        main_view.as_ref(),
        main_diff,
    );
    let fork_card = build_branch_card(
        state,
        BranchRole::Fork,
        &fork_id,
        fork_view.as_ref(),
        fork_diff,
    );

    Some(CompareForksState {
        main_id: main_id.0.to_string(),
        fork_id: fork_id.0.to_string(),
        main_card,
        fork_card,
        diff_state,
        pending_confirm,
        can_back,
    })
}
