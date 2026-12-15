//! Direct `window.state` projections for Review & ship and Compare forks.

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_state::{
    pull_request::{Checks, PrCommit, PrState, PullRequest, Review, Revisions},
    route::Route,
    view::{CodeState, Ending, FileKind, FileStat, Origin, RunStatus, RunView},
    workspace::{headless::HeadlessWorkspace, replies},
};
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::{
    shell::luau_root::{
        canonical_digest as digest,
        display_capped as display,
        native_diff,
    },
    state::{RuneShellState, ShipPending, ShipRequest},
};

pub(in crate::shell::luau_root) const MAX_REPOS: usize = 32;
const MAX_COMMITS: usize = 64;
const MAX_VALIDATIONS: usize = 64;
const MAX_BLOCKERS: usize = 32;
const MAX_BETWEEN_FILES: usize = 64;
const STEPS: [&str; 4] = ["Review", "Open", "Checks", "Merge"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Working,
    Review,
    Writing,
    Draft,
    Outdated,
    Opening,
    InReview,
    Ready,
    Merging,
    Merged,
    Closed,
    Failed,
}

impl Stage {
    fn label(self) -> &'static str {
        match self {
            Self::Working => "Working",
            Self::Review => "Ready for review",
            Self::Writing => "Writing",
            Self::Draft => "Draft",
            Self::Outdated => "Draft out of date",
            Self::Opening => "Opening",
            Self::InReview => "In review",
            Self::Ready => "Ready to merge",
            Self::Merging => "Merging",
            Self::Merged => "Merged",
            Self::Closed => "Closed",
            Self::Failed => "Failed",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Review => "review",
            Self::Writing => "writing",
            Self::Draft => "draft",
            Self::Outdated => "outdated",
            Self::Opening => "opening",
            Self::InReview => "in_review",
            Self::Ready => "ready",
            Self::Merging => "merging",
            Self::Merged => "merged",
            Self::Closed => "closed",
            Self::Failed => "failed",
        }
    }

    fn step(self) -> usize {
        match self {
            Self::Working
            | Self::Review
            | Self::Writing
            | Self::Outdated
            | Self::Failed => 0,
            Self::Draft | Self::Opening => 1,
            Self::InReview | Self::Closed => 2,
            Self::Ready | Self::Merging => 3,
            Self::Merged => STEPS.len(),
        }
    }
}

struct ReviewSummary {
    stage: Stage,
    validations: Vec<Value>,
    blockers: Vec<String>,
    behind: Vec<String>,
    error: Option<String>,
    can_write: bool,
    can_open: bool,
    can_merge: bool,
}

fn short(revision: &str) -> &str {
    revision.get(..8).unwrap_or(revision)
}

fn freshness_json(on: Option<&str>, now: Option<&str>) -> (Value, bool) {
    match (on, now) {
        (Some(on), Some(now)) if on == now => {
            (json!({ "kind": "current" }), true)
        }
        (Some(_), Some(now)) => (
            json!({
                "kind": "stale",
                "now_revision": now,
                "now_short": short(now),
            }),
            false,
        ),
        _ => (json!({ "kind": "unknown" }), false),
    }
}

fn summarize_review(
    run: Option<&RunView>,
    pr: Option<&PullRequest>,
    req: Option<&ShipRequest>,
) -> ReviewSummary {
    let live = run.is_some_and(|r| r.status.is_live());
    let pending = req.and_then(|r| r.pending);
    let error = req.and_then(|r| r.error.clone());

    let mut validations = Vec::new();
    let mut behind = Vec::new();
    let mut checks_blockers = Vec::new();
    let mut all_checks_vouch = true;

    if let Some(pr) = pr {
        let primary_name = if pr.repo_name.is_empty() {
            pr.repo.as_str()
        } else {
            pr.repo_name.as_str()
        };
        let iter = std::iter::once((
            primary_name,
            pr.repo.as_str(),
            pr.draft,
            pr.tests.as_deref(),
            &pr.state,
            &pr.revisions,
        ))
        .chain(pr.siblings.iter().map(|s| {
            let name = if s.repo_name.is_empty() {
                s.repo.as_str()
            } else {
                s.repo_name.as_str()
            };
            (
                name,
                s.repo.as_str(),
                s.draft,
                s.tests.as_deref(),
                &s.state,
                &s.revisions,
            )
        }));

        for (name, repo, draft, tests, state, revisions) in iter {
            let settled = matches!(
                state,
                PrState::Merged { .. } | PrState::Closed { .. }
            );
            let head_rev = head_revision_for(run, repo, name);
            let head_str = head_rev.as_deref();

            if let Some(tests) = tests.filter(|t| !t.is_empty()) {
                let on = revisions.tests_on.as_deref();
                let (freshness, is_current) = freshness_json(on, head_str);
                if validations.len() < MAX_VALIDATIONS {
                    let mut item = Map::new();
                    item.insert("repo".into(), json!(display(name, 120)));
                    item.insert("kind".into(), json!("Tests"));
                    item.insert("outcome".into(), json!(display(tests, 160)));
                    insert_opt(&mut item, "on_revision", on.map(|v| json!(v)));
                    item.insert(
                        "on_short".into(),
                        json!(on.map_or("-", short)),
                    );
                    item.insert("freshness".into(), freshness);
                    item.insert("vouches".into(), json!(is_current));
                    validations.push(Value::Object(item));
                }
            }

            if let PrState::Opened { checks, number, .. } = state {
                let on = revisions.checks_on.as_deref();
                let pushed = revisions.pushed.as_deref();
                let (freshness, is_current) = freshness_json(on, pushed);
                let vouches = is_current
                    && matches!(checks, Checks::Passed | Checks::None);
                all_checks_vouch &= vouches;

                let at = format!("{name}#{number}");
                match (on, pushed) {
                    (Some(on), Some(pushed)) if on != pushed => {
                        checks_blockers.push(format!(
                            "{at}: checks ran on {}, the branch is at {}",
                            short(on),
                            short(pushed),
                        ));
                    }
                    (Some(_), Some(_)) if *checks == Checks::Running => {
                        checks_blockers.push(format!("{at}: checks running"));
                    }
                    (Some(_), Some(_)) => {}
                    (_, Some(pushed)) => {
                        checks_blockers.push(format!(
                            "{at}: no checks reported for {} yet",
                            short(pushed),
                        ));
                    }
                    (_, None) => {
                        checks_blockers
                            .push(format!("{at}: no checks reported yet"));
                    }
                }
                if draft {
                    checks_blockers
                        .push(format!("{at}: still a draft on the forge"));
                }
                if validations.len() < MAX_VALIDATIONS {
                    let mut item = Map::new();
                    item.insert("repo".into(), json!(display(name, 120)));
                    item.insert("kind".into(), json!("Checks"));
                    item.insert("outcome".into(), json!(checks.as_issue_str()));
                    insert_opt(&mut item, "on_revision", on.map(|v| json!(v)));
                    item.insert(
                        "on_short".into(),
                        json!(on.map_or("-", short)),
                    );
                    item.insert("freshness".into(), freshness);
                    item.insert("vouches".into(), json!(vouches));
                    validations.push(Value::Object(item));
                }
            }

            if !settled
                && let (Some(carried), Some(now)) =
                    (revisions.revision.as_deref(), head_str)
                && carried != now
            {
                behind.push(name.to_owned());
            }
        }
    }

    let merged = run
        .is_some_and(|r| matches!(r.ending, Some(Ending::Merged { .. })))
        || pr.is_some_and(|p| {
            p.all_merged()
                || (p.total_prs() == 0
                    && matches!(p.state, PrState::Merged { .. }))
        });

    let stage = if merged {
        Stage::Merged
    } else if let Some(pending) = pending {
        match pending {
            ShipPending::Writing => Stage::Writing,
            ShipPending::Opening => Stage::Opening,
            ShipPending::Merging => Stage::Merging,
        }
    } else {
        match pr {
            None if live => Stage::Working,
            None if error.is_some() => Stage::Failed,
            None => Stage::Review,
            Some(pr) if !pr.is_open() => match &pr.state {
                PrState::Creating => Stage::Opening,
                PrState::Failed(_) => Stage::Failed,
                _ if !behind.is_empty() => Stage::Outdated,
                _ => Stage::Draft,
            },
            Some(pr) => {
                let merging = matches!(pr.state, PrState::Merging { .. })
                    || pr
                        .siblings
                        .iter()
                        .any(|s| matches!(s.state, PrState::Merging { .. }));
                if merging {
                    Stage::Merging
                } else if !pr.has_live_prs() {
                    Stage::Closed
                } else if pr.ready_to_merge()
                    && !live
                    && behind.is_empty()
                    && checks_blockers.is_empty()
                    && all_checks_vouch
                {
                    Stage::Ready
                } else {
                    Stage::InReview
                }
            }
        }
    };

    let mut blockers = Vec::new();
    if matches!(
        stage,
        Stage::Draft | Stage::Outdated | Stage::InReview | Stage::Review
    ) && live
    {
        blockers.push("The run is still working".to_owned());
    }
    if stage == Stage::Outdated {
        blockers.push(format!(
            "The run changed in {} after the draft was written",
            behind.join(", ")
        ));
    }
    if stage == Stage::InReview {
        for repo in &behind {
            blockers.push(format!(
                "{repo} has commits the pull request does not carry"
            ));
        }
        if let Some(attention) = pr.and_then(PullRequest::needs_attention) {
            blockers.push(attention);
        }
        for blocker in checks_blockers {
            if !blockers.contains(&blocker) {
                blockers.push(blocker);
            }
        }
    }

    let can_write = matches!(
        stage,
        Stage::Review | Stage::Failed | Stage::Outdated | Stage::Draft
    ) && !live;
    let can_open = stage == Stage::Draft && !live;
    let can_merge = stage == Stage::Ready;

    ReviewSummary {
        stage,
        validations,
        blockers,
        behind,
        error,
        can_write,
        can_open,
        can_merge,
    }
}

/// Whether `run` has a Review & ship screen to offer: a top-level run that is
/// not live and did not end, or one with a pull request set.
pub(in crate::shell::luau_root) fn offers_review(
    run: &RunView,
    pr: Option<&PullRequest>,
) -> bool {
    pr.is_some()
        || (matches!(run.origin, Origin::Root)
            && !run.status.is_live()
            && !matches!(
                run.ending,
                Some(Ending::Landed { .. } | Ending::Dropped)
            ))
}

/// Compact `{ stage, unpushed }` summary for `run_chrome.review`.
pub(in crate::shell::luau_root) fn review_chrome(
    run: &RunView,
    pr: Option<&PullRequest>,
    req: Option<&ShipRequest>,
) -> Option<Value> {
    offers_review(run, pr).then(|| {
        let summary = summarize_review(Some(run), pr, req);
        let unpushed: u32 = pr
            .map(|pr| {
                if !pr.is_open() {
                    pr.commits.len()
                        + pr.siblings
                            .iter()
                            .map(|sib| sib.commits.len())
                            .sum::<usize>()
                } else {
                    summary.behind.len()
                }
            })
            .unwrap_or(0)
            .try_into()
            .unwrap_or(u32::MAX);
        json!({
            "stage": summary.stage.label(),
            "unpushed": unpushed,
        })
    })
}

/// `repo`'s title and description as drafted in `pr`.
pub(crate) fn drafted_text<'a>(
    pr: &'a PullRequest,
    repo: &str,
) -> Option<(&'a str, &'a str)> {
    if pr.repo == repo {
        return Some((pr.title.as_str(), pr.body.as_str()));
    }
    pr.siblings
        .iter()
        .find(|sib| sib.repo == repo)
        .map(|sib| (sib.title.as_str(), sib.body.as_str()))
}

/// `repo`'s pull request title and description in `run`: the user's edit, else
/// the drafted text.
pub(crate) fn pull_request_text(
    workspace: &HeadlessWorkspace,
    ship_requests: &BTreeMap<RunId, ShipRequest>,
    run: &RunId,
    repo: &str,
) -> Option<(String, String)> {
    let pr = workspace.synced.pull_requests.get(run)?;
    if let Some(edit) = ship_requests
        .get(run)
        .and_then(|req| req.edits.iter().find(|e| e.repo == repo))
    {
        return Some((edit.title.clone(), edit.body.clone()));
    }
    drafted_text(pr, repo).map(|(t, b)| (t.to_owned(), b.to_owned()))
}

pub(crate) fn can_edit_pull_request(
    workspace: &HeadlessWorkspace,
    run_id: &RunId,
    req: Option<&ShipRequest>,
) -> bool {
    let run = workspace.synced.runs.iter().find(|r| &r.id == run_id);
    let pr = workspace.synced.pull_requests.get(run_id);
    summarize_review(run, pr, req).can_open
}

pub(in crate::shell::luau_root) fn can_write_review(
    workspace: &HeadlessWorkspace,
    run_id: &RunId,
    req: Option<&ShipRequest>,
) -> bool {
    let run = workspace.synced.runs.iter().find(|r| &r.id == run_id);
    let pr = workspace.synced.pull_requests.get(run_id);
    let pending_write =
        matches!(req.and_then(|r| r.pending), Some(ShipPending::Writing));
    let summary = summarize_review(run, pr, req);
    summary.can_write && summary.stage != Stage::Writing && !pending_write
}

/// Inserts `review_status`, `review_draft`, `review_open`, `review_merge`,
/// and `compare_forks` into `window.state` when their routes are active.
pub(super) fn insert(map: &mut Map<String, Value>, state: &RuneShellState) {
    let review_bundle = state.with_workspace(|workspace| {
        let Route::PullRequest(run_id) = workspace.route() else {
            return None;
        };
        let run_id = run_id.clone();
        let run = workspace.synced.runs.iter().find(|r| r.id == run_id);
        let pr = workspace.synced.pull_requests.get(&run_id);
        let req = state.ship_requests.get(&run_id);
        let summary = summarize_review(run, pr, req);
        let has_native_diff =
            native_diff::Projection::capture(state, workspace).is_some();
        let selected_repo = state
            .review_selected_repo
            .as_ref()
            .filter(|(id, _)| *id == run_id)
            .map(|(_, repo)| repo.as_str());

        let status = build_review_status(
            &run_id,
            run,
            pr,
            &summary,
            selected_repo,
            has_native_diff,
        );
        let draft = build_review_draft(
            workspace,
            &state.ship_requests,
            &run_id,
            pr,
            req,
            &summary,
        );
        let open = build_review_open(
            workspace,
            &state.ship_requests,
            &run_id,
            pr,
            &summary,
        );
        let merge = build_review_merge(workspace, &run_id, pr, &summary);
        Some((status, draft, open, merge))
    });

    if let Some((status, draft, open, merge)) = review_bundle {
        map.insert("review_status".into(), status);
        map.insert("review_draft".into(), draft);
        map.insert("review_open".into(), open);
        map.insert("review_merge".into(), merge);
    }

    if let Some(compare) = capture_compare_forks(state) {
        map.insert("compare_forks".into(), compare);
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

fn head_revision_for(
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

fn review_label(review: Review) -> &'static str {
    match review {
        Review::None => "Review: none",
        Review::Pending => "Review: pending",
        Review::Approved => "Review: approved",
        Review::ChangesRequested => "Review: changes requested",
    }
}

fn insert_opt(map: &mut Map<String, Value>, key: &str, val: Option<Value>) {
    if let Some(v) = val {
        map.insert(key.into(), v);
    }
}

fn build_review_status(
    run_id: &RunId,
    run: Option<&RunView>,
    pr: Option<&PullRequest>,
    summary: &ReviewSummary,
    requested_repo: Option<&str>,
    has_native_diff: bool,
) -> Value {
    let title_raw = pr
        .map(|p| p.title.as_str())
        .filter(|t| !t.is_empty())
        .or_else(|| run.map(|r| r.title.as_str()))
        .filter(|t| !t.is_empty())
        .unwrap_or("Run");
    let title = display(title_raw, 200);
    let pr_summary = pr
        .map(|p| p.summary.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| display(s, 320));

    let raw_repos = pr
        .map(|p| collect_pr_repos(p, MAX_REPOS))
        .unwrap_or_default();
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
            is_safe_external_url(url)
                .then(|| json!({ "label": "Open on GitHub", "target": url }))
        });
        let head_revision = head_revision_for(run, entry.repo, entry.name);
        if selected {
            commits = entry
                .commits
                .iter()
                .take(MAX_COMMITS)
                .map(|c| {
                    json!({
                        "title": display(&c.title, 200),
                        "added": c.added,
                        "removed": c.removed,
                    })
                })
                .collect();
            if let PrState::Opened { review, .. } = entry.state {
                active_review = Some(review_label(*review));
            }
        }
        let mut obj = Map::new();
        obj.insert("repo".into(), json!(entry.repo));
        obj.insert("name".into(), json!(display(entry.name, 120)));
        obj.insert("head_branch".into(), json!(display(entry.head, 120)));
        obj.insert("base_branch".into(), json!(display(entry.base, 120)));
        obj.insert("state_label".into(), json!(pr_state_label(entry.state)));
        obj.insert("selected".into(), json!(selected));
        insert_opt(
            &mut obj,
            "revision",
            entry.revisions.revision.as_ref().map(|v| json!(v)),
        );
        insert_opt(
            &mut obj,
            "pushed",
            entry.revisions.pushed.as_ref().map(|v| json!(v)),
        );
        insert_opt(&mut obj, "head_revision", head_revision.map(|v| json!(v)));
        insert_opt(&mut obj, "link", link);
        repos.push(Value::Object(obj));
    }

    if active_review.is_none()
        && let Some(pr) = pr
        && let PrState::Opened { review, .. } = &pr.state
    {
        active_review = Some(review_label(*review));
    }

    let blockers: Vec<String> = summary
        .blockers
        .iter()
        .take(MAX_BLOCKERS)
        .map(|b| display(b, 320))
        .collect();
    let behind: Vec<String> = summary
        .behind
        .iter()
        .take(MAX_REPOS)
        .map(|r| display(r, 120))
        .collect();

    let mut out = Map::new();
    out.insert("run".into(), json!(run_id.0.as_ref()));
    out.insert("title".into(), json!(title));
    insert_opt(&mut out, "summary", pr_summary.map(|v| json!(v)));
    out.insert("stage".into(), json!(summary.stage.label()));
    out.insert("stage_key".into(), json!(summary.stage.key()));
    out.insert("step".into(), json!(summary.stage.step()));
    out.insert("steps".into(), json!(STEPS));
    insert_opt(&mut out, "review_label", active_review.map(|v| json!(v)));
    insert_opt(
        &mut out,
        "error",
        format_ship_error(summary.error.as_deref()).map(|v| json!(v)),
    );
    out.insert("blockers".into(), json!(blockers));
    out.insert("behind".into(), json!(behind));
    insert_opt(&mut out, "selected_repo", chosen_repo.map(|v| json!(v)));
    out.insert("repos".into(), Value::Array(repos));
    out.insert(
        "validations".into(),
        Value::Array(summary.validations.clone()),
    );
    out.insert("commits".into(), Value::Array(commits));
    insert_opt(
        &mut out,
        "diff_slot",
        has_native_diff.then(|| json!(native_diff::SLOT)),
    );
    Value::Object(out)
}

fn build_review_draft(
    workspace: &HeadlessWorkspace,
    ship_requests: &BTreeMap<RunId, ShipRequest>,
    run_id: &RunId,
    pr: Option<&PullRequest>,
    req: Option<&ShipRequest>,
    summary: &ReviewSummary,
) -> Value {
    let run_str = run_id.0.as_ref();
    let pending_write =
        matches!(req.and_then(|r| r.pending), Some(ShipPending::Writing));
    let error = format_ship_error(summary.error.as_deref());

    let write_state = if summary.stage == Stage::Writing || pending_write {
        json!({ "kind": "writing" })
    } else if summary.stage == Stage::Failed {
        json!({
            "kind": "failed",
            "message": error.as_deref().unwrap_or("Pull request write failed."),
        })
    } else if summary.can_write {
        json!({ "kind": "ready" })
    } else {
        json!({ "kind": "unavailable" })
    };

    let write_label = match summary.stage {
        Stage::Draft | Stage::Outdated | Stage::Failed => "Write again",
        _ => "Write",
    };

    let repos: Vec<Value> = pr
        .map(|p| collect_pr_repos(p, MAX_REPOS))
        .unwrap_or_default()
        .into_iter()
        .map(|entry| {
            let (title, body) =
                pull_request_text(workspace, ship_requests, run_id, entry.repo)
                    .unwrap_or_else(|| {
                        (entry.title.to_owned(), entry.body.to_owned())
                    });
            json!({
                "repo": entry.repo,
                "name": display(entry.name, 120),
                "head_branch": display(entry.head, 120),
                "base_branch": display(entry.base, 120),
                "editable": summary.can_open,
                "title_slot": format!("native/pr-title/{run_str}/{}", entry.repo),
                "body_slot": format!("native/pr-body/{run_str}/{}", entry.repo),
                "title": title,
                "body": body,
                "state_label": pr_state_label(entry.state),
            })
        })
        .collect();

    let mut out = Map::new();
    out.insert("run".into(), json!(run_str));
    out.insert("write_state".into(), write_state);
    out.insert("can_write".into(), json!(summary.can_write));
    out.insert("write_label".into(), json!(write_label));
    insert_opt(&mut out, "error", error.map(|v| json!(v)));
    out.insert("repos".into(), Value::Array(repos));
    Value::Object(out)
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
    ship_requests: &BTreeMap<RunId, ShipRequest>,
    run_id: &RunId,
) -> (Vec<OpenRepoSnapshot>, bool, String) {
    let run = workspace.synced.runs.iter().find(|r| &r.id == run_id);
    let pr = workspace.synced.pull_requests.get(run_id);
    let summary = summarize_review(run, pr, ship_requests.get(run_id));
    evaluate_review_open_with(
        workspace,
        ship_requests,
        run_id,
        run,
        pr,
        &summary,
    )
}

fn evaluate_review_open_with(
    workspace: &HeadlessWorkspace,
    ship_requests: &BTreeMap<RunId, ShipRequest>,
    run_id: &RunId,
    run: Option<&RunView>,
    pr: Option<&PullRequest>,
    summary: &ReviewSummary,
) -> (Vec<OpenRepoSnapshot>, bool, String) {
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
                let (title, body) = pull_request_text(
                    workspace,
                    ship_requests,
                    run_id,
                    entry.repo,
                )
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

    let host_allows_open =
        summary.can_open && summary.behind.is_empty() && all_current;
    let proposal_version = digest((
        run_id.0.as_ref(),
        pr.map(|p| (p.draft, p.keep_pushing)),
        &repos,
    ));

    (repos, host_allows_open, proposal_version)
}

fn build_review_open(
    workspace: &HeadlessWorkspace,
    ship_requests: &BTreeMap<RunId, ShipRequest>,
    run_id: &RunId,
    pr: Option<&PullRequest>,
    summary: &ReviewSummary,
) -> Value {
    let run = workspace.synced.runs.iter().find(|r| &r.id == run_id);
    let (repos, host_allows_open, proposal_version) = evaluate_review_open_with(
        workspace,
        ship_requests,
        run_id,
        run,
        pr,
        summary,
    );

    let pr_open = pr.is_some_and(PullRequest::is_open);
    let run_error = format_ship_error(summary.error.as_deref()).or_else(|| {
        match pr.map(|p| &p.state) {
            Some(PrState::Failed(msg)) if !msg.is_empty() => {
                Some(display(msg, 320))
            }
            _ => None,
        }
    });

    let (state, can_open, can_retry, label, error, outcome) = if matches!(
        summary.stage,
        Stage::Merging | Stage::Merged | Stage::Closed
    ) {
        ("unavailable", false, false, "Open pull request", None, None)
    } else if pr_open {
        let count = repos.len().max(1);
        let text = if count > 1 {
            format!("Opened {count} pull requests")
        } else {
            "Opened pull request".to_owned()
        };
        ("opened", false, false, "Opened", None, Some(text))
    } else if summary.stage == Stage::Opening {
        ("opening", false, false, "Opening...", None, None)
    } else if pr.is_some() && run_error.is_some() {
        if host_allows_open {
            ("failed", true, true, "Retry open", run_error, None)
        } else {
            ("failed", false, false, "Open pull request", run_error, None)
        }
    } else if host_allows_open {
        ("ready", true, false, "Open pull request", None, None)
    } else {
        ("unavailable", false, false, "Open pull request", None, None)
    };

    let mut out = Map::new();
    out.insert("run".into(), json!(run_id.0.as_ref()));
    out.insert("proposal_version".into(), json!(proposal_version));
    out.insert("state".into(), json!(state));
    out.insert("can_open".into(), json!(can_open));
    out.insert("can_retry".into(), json!(can_retry));
    out.insert("label".into(), json!(label));
    insert_opt(&mut out, "error", error.map(|v| json!(v)));
    insert_opt(&mut out, "outcome", outcome.map(|v| json!(v)));
    Value::Object(out)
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
    req: Option<&ShipRequest>,
    run_id: &RunId,
) -> (Vec<MergeRepoRevision>, bool, String) {
    let run = workspace.synced.runs.iter().find(|r| &r.id == run_id);
    let pr = workspace.synced.pull_requests.get(run_id);
    let summary = summarize_review(run, pr, req);
    evaluate_review_merge_with(run_id, run, pr, &summary)
}

fn evaluate_review_merge_with(
    run_id: &RunId,
    run: Option<&RunView>,
    pr: Option<&PullRequest>,
    summary: &ReviewSummary,
) -> (Vec<MergeRepoRevision>, bool, String) {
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
    let host_allows_merge = summary.can_merge && all_validated;
    let revisions_digest = digest((run_id.0.as_ref(), &revisions));
    (revisions, host_allows_merge, revisions_digest)
}

fn build_review_merge(
    workspace: &HeadlessWorkspace,
    run_id: &RunId,
    pr: Option<&PullRequest>,
    summary: &ReviewSummary,
) -> Value {
    let run = workspace.synced.runs.iter().find(|r| &r.id == run_id);
    let (revisions, host_allows_merge, revisions_digest) =
        evaluate_review_merge_with(run_id, run, pr, summary);

    let pr_open = pr.is_some_and(PullRequest::is_open);
    let run_error = format_ship_error(summary.error.as_deref());

    let (state, can_merge, can_retry, label, error, outcome) =
        if summary.stage == Stage::Merged {
            let count = revisions.len().max(1);
            let text = if count > 1 {
                format!("Merged {count} pull requests")
            } else {
                "Merged pull request".to_owned()
            };
            ("merged", false, false, "Merged", None, Some(text))
        } else if summary.stage == Stage::Merging {
            ("merging", false, false, "Merging...", None, None)
        } else if pr_open && run_error.is_some() {
            if host_allows_merge {
                ("failed", true, true, "Retry merge", run_error, None)
            } else {
                ("failed", false, false, "Merge", run_error, None)
            }
        } else if host_allows_merge {
            ("ready", true, false, "Merge", None, None)
        } else {
            ("unavailable", false, false, "Merge", None, None)
        };

    let mut out = Map::new();
    out.insert("run".into(), json!(run_id.0.as_ref()));
    out.insert("revisions_digest".into(), json!(revisions_digest));
    out.insert("state".into(), json!(state));
    out.insert("can_merge".into(), json!(can_merge));
    out.insert("can_retry".into(), json!(can_retry));
    out.insert("label".into(), json!(label));
    insert_opt(&mut out, "error", error.map(|v| json!(v)));
    insert_opt(&mut out, "outcome", outcome.map(|v| json!(v)));
    Value::Object(out)
}

fn run_status_label(status: &RunStatus) -> &'static str {
    match status {
        RunStatus::Planning => "Planning",
        RunStatus::Running => "Running",
        RunStatus::Finished(_) => "Finished",
        RunStatus::Interrupted => "Interrupted",
    }
}

fn file_kind_str(kind: FileKind) -> &'static str {
    match kind {
        FileKind::Added => "added",
        FileKind::Modified => "modified",
        FileKind::Removed => "removed",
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
    role: &'static str,
    run_id: &RunId,
    run_view: Option<&RunView>,
    diff_summary: &str,
) -> Value {
    let summary = state.runs.iter().find(|r| r.id == run_id.0.as_ref());
    let title = run_view
        .map(|r| r.title.as_str())
        .filter(|t| !t.is_empty())
        .or_else(|| summary.map(|r| r.title.as_str()))
        .unwrap_or(run_id.0.as_ref());
    let status = run_view
        .map(|r| run_status_label(&r.status))
        .or_else(|| summary.map(|r| r.status.label()))
        .unwrap_or("Ready");
    let model = run_view
        .map(|r| r.model.as_str())
        .filter(|m| !m.is_empty())
        .or_else(|| summary.map(|r| r.model.as_str()))
        .unwrap_or("");
    let turn_summary = match run_view {
        Some(r) => {
            let reply_count = replies(r);
            let turn_noun = if r.turn == 1 { "turn" } else { "turns" };
            let reply_noun = if reply_count == 1 { "reply" } else { "replies" };
            format!("{} {turn_noun} · {reply_count} {reply_noun}", r.turn)
        }
        None => format!("Run {}", run_id.0),
    };

    json!({
        "role": role,
        "run_id": run_id.0.as_ref(),
        "title": display(title, 200),
        "status": display(status, 60),
        "model": display(model, 120),
        "turn_summary": display(&turn_summary, 120),
        "diff_summary": display(diff_summary, 240),
    })
}

fn capture_compare_forks(state: &RuneShellState) -> Option<Value> {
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
    .then(|| {
        json!({
            "main_id": main_id.0.as_ref(),
            "fork_id": fork_id.0.as_ref(),
        })
    });

    let (main_diff, fork_diff, diff_state) = match code_state {
        Some(CodeState::Ready(code)) => {
            let between: Vec<Value> = code
                .between
                .iter()
                .take(MAX_BETWEEN_FILES)
                .map(|change| {
                    json!({
                        "path": display(&change.stat.path, 240),
                        "kind": file_kind_str(change.stat.kind),
                        "added": change.stat.added,
                        "removed": change.stat.removed,
                    })
                })
                .collect();
            (
                branch_files_summary(&code.main),
                branch_files_summary(&code.fork),
                json!({ "kind": "ready", "between": between }),
            )
        }
        Some(CodeState::Loading) => (
            "Loading main branch diff...".to_owned(),
            "Loading fork branch diff...".to_owned(),
            json!({ "kind": "loading" }),
        ),
        Some(CodeState::Unavailable(reason)) => (
            "Diff unavailable.".to_owned(),
            "Diff unavailable.".to_owned(),
            json!({ "kind": "unavailable", "reason": display(&reason, 240) }),
        ),
        None => (
            "Main branch ready for comparison.".to_owned(),
            "Fork branch ready for comparison.".to_owned(),
            json!({ "kind": "idle" }),
        ),
    };

    let mut out = Map::new();
    out.insert("main_id".into(), json!(main_id.0.as_ref()));
    out.insert("fork_id".into(), json!(fork_id.0.as_ref()));
    out.insert(
        "main_card".into(),
        build_branch_card(
            state,
            "main",
            &main_id,
            main_view.as_ref(),
            &main_diff,
        ),
    );
    out.insert(
        "fork_card".into(),
        build_branch_card(
            state,
            "fork",
            &fork_id,
            fork_view.as_ref(),
            &fork_diff,
        ),
    );
    out.insert("diff_state".into(), diff_state);
    insert_opt(&mut out, "pending_confirm", pending_confirm);
    out.insert("can_back".into(), json!(can_back));
    Some(Value::Object(out))
}
