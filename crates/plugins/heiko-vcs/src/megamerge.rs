//! Always-on project megamerge workspace engine (`docs/decisions/0078-always-on-project-megamerge-workspace.md`).
//!
//! Maintains per-repository multi-parent integration commit `M`
//! ([`Head::Megamerge`]) and empty-by-default working copy `@` above it inside
//! workspace `heiko-megamerge-<project-id>`, keeping every `Root` run's pull
//! request branch isolated while giving the person one live integrated working
//! tree with warm build caches and colocated Git status showing only `M..=@`.

#![allow(
    clippy::disallowed_methods,
    reason = "runs only inside a job in spawn_blocking (ADR 0028)"
)]

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use futures_util::{AsyncReadExt as _, StreamExt as _};
use heiko_agent::tool::RunId;
use heiko_ui_plugin::ProjectId;
pub use heiko_ui_plugin::vcs::{
    AttributedFileChange,
    ConflictResolutionState,
    ExtractToRunOutcome,
    ManualConflictChoice,
    MegamergeConflict,
    MegamergeStatus,
    MoveToRunOutcome,
    MoveToRunPreflight,
    OmittedLargeFile,
    PinnedPatch,
    UpdateFromMainOutcome,
    megamerge_workspace_name,
};
use jj_lib::{
    backend::{CommitId, TreeValue},
    commit::Commit,
    matchers::{EverythingMatcher, FilesMatcher},
    merge::Merge,
    merged_tree::MergedTree,
    merged_tree_builder::MergedTreeBuilder,
    object_id::ObjectId as _,
    ref_name::{WorkspaceName, WorkspaceNameBuf},
    repo::{ReadonlyRepo, Repo},
    repo_path::RepoPathBuf,
    rewrite::merge_commit_trees,
};
use pollster::block_on;

use crate::{
    Checkout,
    CheckoutRepo,
    diff,
    error::VcsError,
    graph,
    heads::{self, Head},
    land,
    ops,
    session,
};

const DEFAULT_ROUTE_MESSAGE: &str = "heiko: route workspace changes";

/// Directory names skipped during normal filesystem watching; tracked files
/// inside these directories are reported in [`MegamergeStatus::tracked_ignored_paths`]
/// so the watcher still stats them directly without scanning untracked churn.
const WATCHER_IGNORED_DIRS: &[&str] = &[
    "target",
    "node_modules",
    ".direnv",
    ".venv",
    "dist",
    "build",
    "__pycache__",
];

fn compute_remainder_wc_tree(
    new_m_tree: &MergedTree,
    old_m: &Commit,
    live_wc: &Commit,
    pinned_m: &Commit,
    pinned_wc: &Commit,
) -> Result<Result<MergedTree, Vec<String>>, VcsError> {
    if old_m.id() == pinned_m.id() && live_wc.id() == pinned_wc.id() {
        return Ok(Ok(new_m_tree.clone()));
    }
    let remainder = block_on(MergedTree::merge(Merge::from_vec(vec![
        (new_m_tree.clone(), "new megamerge".to_owned()),
        (old_m.tree(), "prior megamerge".to_owned()),
        (live_wc.tree(), "live workspace".to_owned()),
        (pinned_wc.tree(), "pinned workspace".to_owned()),
        (pinned_m.tree(), "pinned megamerge".to_owned()),
    ])))?;
    let conflicts = newly_conflicted_paths(new_m_tree, &remainder)?;
    if !conflicts.is_empty() {
        return Ok(Err(conflicts));
    }
    Ok(Ok(remainder))
}

fn parse_pinned_commits(
    repo: &ReadonlyRepo,
    pinned: &PinnedPatch,
) -> Result<(Commit, Commit), VcsError> {
    let pinned_m = graph::commit(repo, &pinned.m_commit_id)?;
    let pinned_wc = graph::commit(repo, &pinned.wc_commit_id)?;
    Ok((pinned_m, pinned_wc))
}

fn conflict_resolution_state(
    repo: &ReadonlyRepo,
    m: &Commit,
    wc: &Commit,
    path: &str,
) -> Result<ConflictResolutionState, VcsError> {
    let repo_path = RepoPathBuf::from_internal_string(path)
        .map_err(|err| VcsError::NotInRepo(format!("{path}: {err}")))?;
    let wc_val = block_on(wc.tree().path_value(&repo_path))?;
    if wc_val.is_resolved() {
        return Ok(ConflictResolutionState::ReadyToApply);
    }

    let m_val = block_on(m.tree().path_value(&repo_path))?;
    let mut expected_exec: Option<bool> = None;
    for side in m_val.adds() {
        let Some(TreeValue::File { id, executable, .. }) = side else {
            return Ok(ConflictResolutionState::MarkerlessNeedsChoice);
        };
        if let Some(prev) = expected_exec {
            if prev != *executable {
                return Ok(ConflictResolutionState::MarkerlessNeedsChoice);
            }
        } else {
            expected_exec = Some(*executable);
        }
        let is_binary = block_on(async {
            let mut reader = repo.store().read_file(&repo_path, id).await?;
            let mut buf = [0u8; 8192];
            let n = reader.read(&mut buf).await.unwrap_or(0);
            Ok::<_, VcsError>(buf[..n].contains(&0))
        })?;
        if is_binary {
            return Ok(ConflictResolutionState::MarkerlessNeedsChoice);
        }
    }
    for side in m_val.removes() {
        match side {
            None => {}
            Some(TreeValue::File { id, .. }) => {
                let is_binary = block_on(async {
                    let mut reader =
                        repo.store().read_file(&repo_path, id).await?;
                    let mut buf = [0u8; 8192];
                    let n = reader.read(&mut buf).await.unwrap_or(0);
                    Ok::<_, VcsError>(buf[..n].contains(&0))
                })?;
                if is_binary {
                    return Ok(ConflictResolutionState::MarkerlessNeedsChoice);
                }
            }
            Some(_) => {
                return Ok(ConflictResolutionState::MarkerlessNeedsChoice);
            }
        }
    }

    Ok(ConflictResolutionState::Unresolved)
}

fn collect_tracked_ignored_paths(tree: &MergedTree) -> Vec<String> {
    let mut out = block_on(async {
        let mut out = Vec::new();
        let mut stream = tree.entries();
        while let Some((repo_path, _)) = stream.next().await {
            let s = repo_path.as_internal_file_string();
            if s.split('/')
                .rev()
                .skip(1)
                .any(|dir| WATCHER_IGNORED_DIRS.contains(&dir))
            {
                out.push(s.to_owned());
            }
        }
        out
    });
    out.sort();
    out.dedup();
    out
}

struct DesiredParents {
    /// Active included runs ahead of `trunk`, in deterministic order.
    active_arms: Vec<(RunId, Commit)>,
    /// Minimal deduplicated parent commit IDs for `M`.
    parent_ids: Vec<CommitId>,
    parent_commits: Vec<Commit>,
}

struct ArmAttribution {
    run: RunId,
    head: Commit,
    base_tree: MergedTree,
    changed_paths: HashSet<String>,
}

fn route_description(message: &str) -> String {
    if message.trim().is_empty() {
        ops::description(DEFAULT_ROUTE_MESSAGE)
    } else {
        ops::description(message)
    }
}

fn dedup_runs(runs: &[RunId]) -> Vec<RunId> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for run in runs {
        if seen.insert(run.0.clone()) {
            out.push(run.clone());
        }
    }
    out
}

/// Computes the minimal parent commit set for `M` inside a held lock.
///
/// Omits runs with no committed head or whose head is already an ancestor of
/// `trunk` (`0` commits ahead of `trunk` or already merged into `trunk`).
/// Ensures `trunk` is always an ancestor of `M` so an advanced `trunk`
/// integrates and surfaces conflicts against un-rebased arms immediately.
fn compute_desired_parents(
    checkout: &CheckoutRepo,
    repo: &dyn Repo,
    base_repo: &ReadonlyRepo,
    included_runs: &[RunId],
    override_head: Option<(&RunId, &CommitId)>,
) -> Result<DesiredParents, VcsError> {
    let trunk_id = checkout.trunk_commit_id(base_repo);
    let trunk = repo.store().get_commit(&trunk_id)?;
    let unique_runs = dedup_runs(included_runs);

    let mut active_arms = Vec::new();
    for run in unique_runs {
        let head_id = match override_head {
            Some((overridden, id)) if overridden == &run => Some((*id).clone()),
            _ => heads::run_head_id(base_repo, &run.0)?,
        };
        let Some(head_id) = head_id else {
            continue;
        };
        if block_on(repo.index().is_ancestor(&head_id, &trunk_id))? {
            continue;
        }
        let head = repo.store().get_commit(&head_id)?;
        active_arms.push((run, head));
    }

    let mut any_descends_from_trunk = false;
    for (_, head) in &active_arms {
        if block_on(repo.index().is_ancestor(&trunk_id, head.id()))? {
            any_descends_from_trunk = true;
            break;
        }
    }

    let mut parent_ids = Vec::new();
    let mut parent_commits = Vec::new();
    if active_arms.is_empty() || !any_descends_from_trunk {
        parent_ids.push(trunk_id);
        parent_commits.push(trunk.clone());
    }
    for (_, head) in &active_arms {
        if !parent_ids.contains(head.id()) {
            parent_ids.push(head.id().clone());
            parent_commits.push(head.clone());
        }
    }

    Ok(DesiredParents {
        active_arms,
        parent_ids,
        parent_commits,
    })
}

/// Recomputes `M`'s tree using ADR 0078 §3's per-path resolution pruning rule.
fn recompute_megamerge_tree(
    repo: &dyn Repo,
    old_m: &Commit,
    desired: &DesiredParents,
    claim_semantic_runs: &[RunId],
) -> Result<(MergedTree, Vec<RunId>), VcsError> {
    let old_parents = block_on(old_m.parents())?;
    let old_base = block_on(merge_commit_trees(repo, &old_parents))?;
    recompute_megamerge_tree_from_old_base(
        repo,
        &old_base,
        &old_m.tree(),
        desired,
        claim_semantic_runs,
    )
}

fn recompute_megamerge_tree_from_old_base(
    repo: &dyn Repo,
    old_base: &MergedTree,
    old_m_tree: &MergedTree,
    desired: &DesiredParents,
    claim_semantic_runs: &[RunId],
) -> Result<(MergedTree, Vec<RunId>), VcsError> {
    let new_base = block_on(merge_commit_trees(repo, &desired.parent_commits))?;

    if old_m_tree.tree_ids() == old_base.tree_ids() {
        return Ok((new_base, Vec::new()));
    }

    let diffs = block_on(async {
        let mut stream = old_base.diff(old_m_tree, &EverythingMatcher);
        let mut out = Vec::new();
        while let Some(entry) = stream.next().await {
            let values = entry.values?;
            if diff::tree_values_match(&values.before, &values.after) {
                continue;
            }
            out.push((entry.path, values.before, values.after));
        }
        Ok::<_, VcsError>(out)
    })?;

    if diffs.is_empty() {
        return Ok((new_base, Vec::new()));
    }

    let active_run_set: BTreeSet<&RunId> =
        desired.active_arms.iter().map(|(r, _)| r).collect();
    let allow_semantic = !claim_semantic_runs.is_empty()
        && claim_semantic_runs
            .iter()
            .all(|run| active_run_set.contains(run));

    let mut builder = MergedTreeBuilder::new(new_base.clone());
    let mut rebased_full: Option<MergedTree> = None;
    let mut retained_any_semantic = false;

    for (path, old_base_val, old_m_val) in diffs {
        let new_base_val = block_on(new_base.path_value(&path))?;
        if !old_base_val.is_resolved() {
            // Textual conflict in `old_base` that was resolved/edited in `old_m`.
            if !old_m_val.is_resolved() || new_base_val.is_resolved() {
                // `new_base` is now conflict-free on `path`: snap cleanly back
                // to `new_base` so excluded runs never leave phantom conflicts.
                continue;
            }
            let rebased = ensure_rebased_full(
                &mut rebased_full,
                &new_base,
                old_base,
                old_m_tree,
            )?;
            let rebased_val = block_on(rebased.path_value(&path))?;
            if let Ok(resolved) = rebased_val.into_resolved() {
                builder.set_or_remove(path, resolved);
            }
        } else {
            // Semantic (non-textual) integration edit on a clean `old_base` path.
            if !allow_semantic || !old_m_val.is_resolved() {
                continue;
            }
            let rebased = ensure_rebased_full(
                &mut rebased_full,
                &new_base,
                old_base,
                old_m_tree,
            )?;
            let rebased_val = block_on(rebased.path_value(&path))?;
            if let Ok(resolved) = rebased_val.into_resolved() {
                builder.set_or_remove(path, resolved);
                retained_any_semantic = true;
            }
        }
    }

    let new_tree = block_on(builder.write_tree())?;
    let kept_semantic = if retained_any_semantic {
        claim_semantic_runs.to_vec()
    } else {
        Vec::new()
    };
    Ok((new_tree, kept_semantic))
}

/// Captures `(old_base, old_m_tree, claim_semantic_runs)` before a run-rebasing
/// transaction (`update_megamerge_from_main` or `rebase_run_onto_main`) so
/// `jj`'s automatic descendant rebase of `M` cannot obscure the true pre-rebase
/// `old_base` during conflict/semantic pruning.
fn capture_pre_rebase_m(
    repo: &ReadonlyRepo,
    project: &ProjectId,
    dir: &Path,
) -> Result<Option<(MergedTree, MergedTree, Vec<RunId>)>, VcsError> {
    if !crate::workspace_init::is_made(dir) {
        return Ok(None);
    }
    let (Some(old_m), claim_semantic) = resolve_existing_m(repo, project, dir)?
    else {
        return Ok(None);
    };
    let old_parents = block_on(old_m.parents())?;
    let old_base = block_on(merge_commit_trees(repo, &old_parents))?;
    Ok(Some((old_base, old_m.tree(), claim_semantic)))
}

fn ensure_rebased_full<'a>(
    slot: &'a mut Option<MergedTree>,
    new_base: &MergedTree,
    old_base: &MergedTree,
    old_m_tree: &MergedTree,
) -> Result<&'a MergedTree, VcsError> {
    if slot.is_none() {
        let merged = block_on(MergedTree::merge(Merge::from_vec(vec![
            (new_base.clone(), "new megamerge base".to_owned()),
            (old_base.clone(), "old megamerge base".to_owned()),
            (old_m_tree.clone(), "prior megamerge resolution".to_owned()),
        ])))?;
        *slot = Some(merged);
    }
    Ok(slot.as_ref().expect("populated above"))
}

fn fork_base_tree(
    repo: &ReadonlyRepo,
    trunk: &Commit,
    head: &Commit,
) -> Result<MergedTree, VcsError> {
    let base_ids = block_on(repo.index().common_ancestors(
        std::slice::from_ref(trunk.id()),
        std::slice::from_ref(head.id()),
    ))?;
    Ok(match base_ids.as_slice() {
        [] => repo.store().empty_merged_tree(),
        [only] if only == trunk.id() => trunk.tree(),
        [only] => repo.store().get_commit(only)?.tree(),
        many => {
            let commits = many
                .iter()
                .map(|id| repo.store().get_commit(id))
                .collect::<Result<Vec<_>, _>>()?;
            block_on(merge_commit_trees(repo, &commits))?
        }
    })
}

fn arm_attributions(
    repo: &ReadonlyRepo,
    trunk: &Commit,
    arms: &[(RunId, Commit)],
) -> Result<Vec<ArmAttribution>, VcsError> {
    let mut out = Vec::with_capacity(arms.len());
    for (run, head) in arms {
        let base_tree = fork_base_tree(repo, trunk, head)?;
        let changed =
            diff::changed_paths(&base_tree, &head.tree(), &EverythingMatcher)?;
        let changed_paths: HashSet<String> =
            changed.into_iter().map(|c| c.path).collect();
        out.push(ArmAttribution {
            run: run.clone(),
            head: head.clone(),
            base_tree,
            changed_paths,
        });
    }
    Ok(out)
}

fn colliding_runs_for_path(
    trunk: &Commit,
    path: &str,
    arms: &[ArmAttribution],
) -> Result<Vec<RunId>, VcsError> {
    let touching: Vec<&ArmAttribution> = arms
        .iter()
        .filter(|arm| arm.changed_paths.contains(path))
        .collect();
    if touching.len() <= 1 {
        return Ok(touching.into_iter().map(|a| a.run.clone()).collect());
    }

    let repo_path = RepoPathBuf::from_internal_string(path)
        .map_err(|err| VcsError::NotInRepo(format!("{path}: {err}")))?;
    let matcher = FilesMatcher::new([&repo_path]);
    let trunk_f = block_on(trunk.tree().filtered(&matcher))?;

    let mut filtered_arms = Vec::with_capacity(touching.len());
    for arm in &touching {
        let base_f = block_on(arm.base_tree.filtered(&matcher))?;
        let head_f = block_on(arm.head.tree().filtered(&matcher))?;
        filtered_arms.push((*arm, base_f, head_f));
    }

    let mut colliding = BTreeSet::new();
    for (i, (arm_i, base_i, head_i)) in filtered_arms.iter().enumerate() {
        if !block_on(head_i.path_value(&repo_path))?.is_resolved() {
            colliding.insert(arm_i.run.clone());
        }
        if base_i.tree_ids() != trunk_f.tree_ids() {
            let vs_trunk = block_on(MergedTree::merge(Merge::from_vec(vec![
                (trunk_f.clone(), "trunk".to_owned()),
                (base_i.clone(), "arm base".to_owned()),
                (head_i.clone(), "arm head".to_owned()),
            ])))?;
            if !block_on(vs_trunk.path_value(&repo_path))?.is_resolved() {
                colliding.insert(arm_i.run.clone());
            }
        }
        for (arm_j, base_j, head_j) in filtered_arms.iter().skip(i + 1) {
            let pair = block_on(MergedTree::merge(Merge::from_vec(vec![
                (trunk_f.clone(), "trunk".to_owned()),
                (base_i.clone(), "arm i base".to_owned()),
                (head_i.clone(), "arm i head".to_owned()),
                (base_j.clone(), "arm j base".to_owned()),
                (head_j.clone(), "arm j head".to_owned()),
            ])))?;
            if !block_on(pair.path_value(&repo_path))?.is_resolved() {
                colliding.insert(arm_i.run.clone());
                colliding.insert(arm_j.run.clone());
            }
        }
    }

    if colliding.is_empty() {
        for arm in touching {
            colliding.insert(arm.run.clone());
        }
    }
    Ok(colliding.into_iter().collect())
}

fn build_status(
    checkout: &CheckoutRepo,
    repo: &ReadonlyRepo,
    m: &Commit,
    wc: &Commit,
    included_runs: &[RunId],
    too_large: &[crate::TooLarge],
) -> Result<MegamergeStatus, VcsError> {
    let trunk_id = checkout.trunk_commit_id(repo);
    let trunk = repo.store().get_commit(&trunk_id)?;

    let mut actual_arms = Vec::new();
    let mut included_parents = Vec::new();
    let mut un_rebased_runs = Vec::new();
    let mut behind_commits = 0usize;
    for run in dedup_runs(included_runs) {
        let Some(head_id) = heads::run_head_id(repo, &run.0)? else {
            continue;
        };
        if block_on(repo.index().is_ancestor(&head_id, &trunk_id))? {
            continue;
        };
        if !m.parent_ids().contains(&head_id) {
            continue;
        }
        let head = repo.store().get_commit(&head_id)?;
        if !block_on(repo.index().is_ancestor(&trunk_id, &head_id))? {
            un_rebased_runs.push(run.clone());
            let base_ids = block_on(repo.index().common_ancestors(
                std::slice::from_ref(&trunk_id),
                std::slice::from_ref(&head_id),
            ))?;
            let behind =
                graph::commits_between(repo, &base_ids, &trunk_id)?.len();
            behind_commits = behind_commits.max(behind);
        }
        included_parents.push((run.clone(), head_id.hex()));
        actual_arms.push((run, head));
    }

    let attributions = arm_attributions(repo, &trunk, &actual_arms)?;

    let mut conflicts = Vec::new();
    for path in graph::conflict_paths(m) {
        let colliding_runs =
            colliding_runs_for_path(&trunk, &path, &attributions)?;
        let resolution_state = conflict_resolution_state(repo, m, wc, &path)?;
        conflicts.push(MegamergeConflict {
            path,
            colliding_runs,
            resolution_state,
        });
    }

    let dirty_changes =
        diff::changed_paths(&m.tree(), &wc.tree(), &EverythingMatcher)?;

    let user_commits_above_m =
        if block_on(repo.index().is_ancestor(m.id(), wc.id()))? {
            graph::commits_between(repo, std::slice::from_ref(m.id()), wc.id())?
                .into_iter()
                .filter(|id| id != wc.id())
                .count()
        } else {
            0
        };

    let raw_combined =
        diff::changed_paths(&trunk.tree(), &m.tree(), &EverythingMatcher)?;
    let mut combined_changes = Vec::with_capacity(raw_combined.len());
    for change in raw_combined {
        let mut touched_by: Vec<RunId> = attributions
            .iter()
            .filter(|arm| arm.changed_paths.contains(&change.path))
            .map(|arm| arm.run.clone())
            .collect();
        touched_by.sort();
        touched_by.dedup();
        combined_changes.push(AttributedFileChange { change, touched_by });
    }

    let omitted: Vec<OmittedLargeFile> = too_large
        .iter()
        .map(|entry| OmittedLargeFile {
            path: entry.path.clone(),
            size: entry.size,
            max_size: entry.max_size,
        })
        .collect();
    let tracked_ignored_paths = collect_tracked_ignored_paths(&wc.tree());

    Ok(MegamergeStatus {
        megamerge_commit_id: m.id().hex(),
        megamerge_change_id: m.change_id().reverse_hex(),
        wc_commit_id: wc.id().hex(),
        trunk_commit_id: trunk_id.hex(),
        included_parents,
        conflicts,
        dirty_changes,
        user_commits_above_m,
        combined_changes,
        un_rebased_runs,
        behind_commits,
        too_large: omitted,
        tracked_ignored_paths,
    })
}

/// Resolves `M` in `repo`, healing/locating it from `Head::Megamerge` or
/// `wc`'s parent if needed.
fn resolve_existing_m(
    repo: &ReadonlyRepo,
    project: &ProjectId,
    dir: &Path,
) -> Result<(Option<Commit>, Vec<RunId>), VcsError> {
    let claim_semantic = heads::read_megamerge_claim(dir)?
        .filter(|claim| claim.project == project.0)
        .map(|claim| claim.semantic_runs)
        .unwrap_or_default();
    let m = match heads::megamerge_head(repo, &project.0)? {
        Some(id) => Some(repo.store().get_commit(&id)?),
        None => None,
    };
    Ok((m, claim_semantic))
}

/// Base commit for minting a routed commit onto `target_run`: `target_run`'s
/// committed head when it is ahead of `trunk`, else its workspace's `@-` when
/// ahead of `trunk` (e.g. a 0-commit `Fork` branched off a sibling run), else
/// `trunk` (including when a 0-commit `Root` run's workspace was opened on an
/// older `trunk` before `origin/main` advanced).
fn target_run_base_id(
    checkout: &CheckoutRepo,
    repo: &ReadonlyRepo,
    trunk_id: &CommitId,
    target_run: &RunId,
    target_run_dir: Option<&Path>,
) -> Result<CommitId, VcsError> {
    if let Some(head_id) = heads::run_head_id(repo, &target_run.0)?
        && !block_on(repo.index().is_ancestor(&head_id, trunk_id))?
    {
        return Ok(head_id);
    }
    if let Some((ws_name, _)) =
        find_run_workspace(checkout, repo, target_run, target_run_dir)?
        && let Some(wc_id) = repo.view().get_wc_commit_id(&ws_name)
    {
        let wc = repo.store().get_commit(wc_id)?;
        if let Some(parent_id) = wc.parent_ids().first()
            && *parent_id != *repo.store().root_commit_id()
            && !block_on(repo.index().is_ancestor(parent_id, trunk_id))?
        {
            return Ok(parent_id.clone());
        }
    }
    Ok(trunk_id.clone())
}

/// Newly introduced conflicts on `merged` compared to `target_base`.
fn newly_conflicted_paths(
    target_base: &MergedTree,
    merged: &MergedTree,
) -> Result<Vec<String>, VcsError> {
    let merged_conflicts = graph::tree_conflict_paths(merged);
    if merged_conflicts.is_empty() {
        return Ok(Vec::new());
    }
    let existing: HashSet<String> = graph::tree_conflict_paths(target_base)
        .into_iter()
        .collect();
    if existing.is_empty() {
        return Ok(merged_conflicts);
    }
    let mut fresh = Vec::new();
    for path in merged_conflicts {
        if !existing.contains(&path) {
            fresh.push(path);
            continue;
        }
        let repo_path = RepoPathBuf::from_internal_string(&path)
            .map_err(|err| VcsError::NotInRepo(format!("{path}: {err}")))?;
        let before = block_on(target_base.path_value(&repo_path))?;
        let after = block_on(merged.path_value(&repo_path))?;
        if !diff::tree_values_match(&before, &after) {
            fresh.push(path);
        }
    }
    Ok(fresh)
}

/// Identifies active sibling runs (`!= excluded_target`) that touched any of
/// `conflict_paths` relative to their fork base (or differ from `base_tree`).
fn runs_blocking_paths(
    checkout: &CheckoutRepo,
    repo: &ReadonlyRepo,
    conflict_paths: &[String],
    included_runs: &[RunId],
    excluded_target: Option<&RunId>,
    base_tree: &MergedTree,
) -> Result<Vec<RunId>, VcsError> {
    let trunk_id = checkout.trunk_commit_id(repo);
    let trunk = repo.store().get_commit(&trunk_id)?;
    let mut arms = Vec::new();
    for run in dedup_runs(included_runs) {
        if excluded_target == Some(&run) {
            continue;
        }
        let Some(head_id) = heads::run_head_id(repo, &run.0)? else {
            continue;
        };
        if block_on(repo.index().is_ancestor(&head_id, &trunk_id))? {
            continue;
        }
        arms.push((run, repo.store().get_commit(&head_id)?));
    }
    let attributions = arm_attributions(repo, &trunk, &arms)?;
    let mut blocking = BTreeSet::new();
    for path in conflict_paths {
        let repo_path = RepoPathBuf::from_internal_string(path)
            .map_err(|err| VcsError::NotInRepo(format!("{path}: {err}")))?;
        let base_val = block_on(base_tree.path_value(&repo_path))?;
        for arm in &attributions {
            if arm.changed_paths.contains(path) {
                let arm_val = block_on(arm.head.tree().path_value(&repo_path))?;
                if !diff::tree_values_match(&base_val, &arm_val) {
                    blocking.insert(arm.run.clone());
                }
            }
        }
        // If `M` held a semantic or conflict edit where `arm_val == base_val`
        // wasn't the differentiator, fall back to any arm that modified `path`.
        if blocking.is_empty() {
            for arm in &attributions {
                if arm.changed_paths.contains(path) {
                    blocking.insert(arm.run.clone());
                }
            }
        }
    }
    Ok(blocking.into_iter().collect())
}

/// Ensures `dir`'s colocated Git `HEAD` matches `wc`'s first parent even when
/// another transaction rebased `wc` onto a new parent with an identical tree
/// (`WorkingCopyFreshness::check_stale` returns `Fresh` when `old_tree == wc.tree()`).
fn sync_git_head_if_moved(
    repo: &Arc<ReadonlyRepo>,
    ws_name: &WorkspaceName,
    dir: &Path,
    wc: &Commit,
    git: &crate::lock::GitLock,
) -> Result<Arc<ReadonlyRepo>, VcsError> {
    let desired_head = wc
        .parent_ids()
        .first()
        .filter(|id| *id != repo.store().root_commit_id());
    if repo.view().git_head(ws_name).as_normal() != desired_head {
        crate::colocate::reset(repo, ws_name, dir, wc, git)
    } else {
        Ok(repo.clone())
    }
}

/// Snapshots a workspace on disk and updates its checked-out files if another
/// transaction rewrote its `@` (`WorkingCopyStale`), holding only that one
/// working-copy lock under an already-held `GitLock`.
fn freshen_workspace_on_disk(
    checkout: &CheckoutRepo,
    ws_dir: &Path,
    git: &crate::lock::GitLock,
) -> Result<(), VcsError> {
    if !crate::workspace_init::is_made(ws_dir) {
        return Ok(());
    }
    let mut workspace = crate::vcs::load(checkout.identity(), ws_dir)?;
    let ws_name = workspace.workspace_name().to_owned();
    let (locked, snapshot) = session::lock_and_snapshot(
        &mut workspace,
        &checkout.identity().env,
        git,
    )?;
    let repo = sync_git_head_if_moved(
        &snapshot.repo,
        &ws_name,
        ws_dir,
        &snapshot.wc,
        git,
    )?;
    block_on(locked.finish(repo.op_id().clone()))?;
    Ok(())
}

/// Locates `target_run`'s workspace name and directory in `repo`, if it has one
/// (including 0-commit workspaces created before their first turn claimed `.jj/heiko-run`).
fn find_run_workspace(
    checkout: &CheckoutRepo,
    repo: &ReadonlyRepo,
    target_run: &RunId,
    target_run_dir: Option<&Path>,
) -> Result<Option<(WorkspaceNameBuf, PathBuf)>, VcsError> {
    if let Some(found) = heads::claimed_workspace_of_run(repo, &target_run.0)? {
        return Ok(Some(found));
    }
    if let Some(td) = target_run_dir
        && crate::workspace_init::is_made(td)
    {
        let ws = crate::vcs::load(checkout.identity(), td)?;
        let name = ws.workspace_name().to_owned();
        if name.as_str() != checkout.main_workspace()
            && repo.view().get_wc_commit_id(&name).is_some()
            && heads::read_megamerge_claim(td)?.is_none()
        {
            return Ok(Some((name, td.to_path_buf())));
        }
    }
    let by_id = WorkspaceName::new(&target_run.0);
    if by_id.as_str() != checkout.main_workspace()
        && repo.view().get_wc_commit_id(by_id).is_some()
        && let Some(root) =
            repo.loader().workspace_store().get_workspace_path(by_id)?
        && !root.join(".jj").join(heads::CLAIM).exists()
        && heads::read_megamerge_claim(&root)?.is_none()
    {
        return Ok(Some((by_id.to_owned(), root)));
    }
    Ok(None)
}

/// Brings up to date on disk every workspace whose `@` an operation
/// moved from where `wc_before` had it, but the main workspace and the
/// megamerge's, which is refreshed after.
fn freshen_moved_workspaces(
    checkout: &CheckoutRepo,
    after_repo: &ReadonlyRepo,
    wc_before: &BTreeMap<WorkspaceNameBuf, CommitId>,
    megamerge_ws_name: &str,
    git: &crate::lock::GitLock,
) -> Result<(), VcsError> {
    let mut stale_dirs = Vec::new();
    for (ws_name, new_wc_id) in after_repo.view().wc_commit_ids() {
        if ws_name.as_str() == checkout.main_workspace()
            || ws_name.as_str() == megamerge_ws_name
        {
            continue;
        }
        if wc_before.get(ws_name) != Some(new_wc_id)
            && let Some(ws_dir) = after_repo
                .loader()
                .workspace_store()
                .get_workspace_path(ws_name)?
        {
            stale_dirs.push(ws_dir);
        }
    }
    stale_dirs.sort();
    stale_dirs.dedup();
    for ws_dir in stale_dirs {
        freshen_workspace_on_disk(checkout, &ws_dir, git)?;
    }
    Ok(())
}

/// Records that `run` now starts at `trunk_id`: `refs/heiko/bases/<run>`
/// and, in its workspace if it has one, `.jj/heiko-moved-onto`, matching
/// `land::move_onto`. Called before the rebase's operation is committed.
fn record_run_moved_onto(
    checkout: &CheckoutRepo,
    repo: &Arc<ReadonlyRepo>,
    run: &RunId,
    trunk_id: &CommitId,
) -> Result<(), VcsError> {
    heads::set_run_base(repo, run, trunk_id)?;
    if let Some((_, ws_dir)) = find_run_workspace(checkout, repo, run, None)?
        && crate::workspace_init::is_made(&ws_dir)
    {
        land::save_moved_onto_at(&ws_dir, trunk_id)?;
        if trunk_id != repo.store().root_commit_id() {
            heads::record_workspace_base(&ws_dir, trunk_id)?;
        }
    }
    Ok(())
}

/// The patch a route moves, `pinned` or else `m..=wc`: its base, its tip
/// and the paths it changes, none when there is nothing to move.
fn route_source(
    repo: &Arc<ReadonlyRepo>,
    m: &Commit,
    wc: &Commit,
    pinned: Option<&PinnedPatch>,
) -> Result<(Commit, Commit, Vec<String>), VcsError> {
    let (src_m, src_wc) = match pinned {
        Some(p) => parse_pinned_commits(repo, p)?,
        None => (m.clone(), wc.clone()),
    };
    let changes =
        diff::changed_paths(&src_m.tree(), &src_wc.tree(), &EverythingMatcher)?;
    let paths = changes.into_iter().map(|c| c.path).collect();
    Ok((src_m, src_wc, paths))
}

/// The patch `src_m..=src_wc` put onto `base`: the tree it gives, and
/// the paths that conflict in it and did not in `base`.
fn route_onto(
    base: &Commit,
    base_label: &str,
    src_m: &Commit,
    src_wc: &Commit,
) -> Result<(MergedTree, Vec<String>), VcsError> {
    let merged = block_on(MergedTree::merge(Merge::from_vec(vec![
        (base.tree(), base_label.to_owned()),
        (src_m.tree(), "megamerge base".to_owned()),
        (src_wc.tree(), "workspace changes".to_owned()),
    ])))?;
    let conflict_paths = newly_conflicted_paths(&base.tree(), &merged)?;
    Ok((merged, conflict_paths))
}

/// What a rewrite of the megamerge workspace gives: the repository after
/// it, `M`, and the workspace's `@`.
type Rewritten = (Arc<ReadonlyRepo>, Commit, Commit);

/// Ends a rewrite made under `locked`, snapshotted at `before`. A failed
/// one leaves the working copy at the operation it was snapshotted at
/// and gives its error. Else `@` is checked out if it moved, and the
/// working copy is left at the rewrite's operation.
fn finish_rewrite(
    mut locked: jj_lib::workspace::LockedWorkspace<'_>,
    before: &session::Snapshot,
    written: Result<Rewritten, VcsError>,
) -> Result<Rewritten, VcsError> {
    let (repo, m, wc) = match written {
        Ok(res) => res,
        Err(err) => {
            block_on(locked.finish(before.repo.op_id().clone()))?;
            return Err(err);
        }
    };
    if wc.id() != before.wc.id() {
        block_on(locked.locked_wc().check_out(&wc))?;
    }
    block_on(locked.finish(repo.op_id().clone()))?;
    Ok((repo, m, wc))
}

impl CheckoutRepo {
    /// Snapshots the megamerge workspace of `project` at `dir`, and lets
    /// go of its locks.
    fn snapshot_megamerge_workspace(
        &self,
        project: &ProjectId,
        dir: &Path,
    ) -> Result<session::Snapshot, VcsError> {
        let ws_name = megamerge_workspace_name(project);
        self.link_worktree_at(&ws_name, dir)?;
        let lock = self.lock()?;
        let git = lock.git()?;
        let mut workspace = crate::vcs::load(self.identity(), dir)?;
        let (locked, snapshot) = session::lock_and_snapshot(
            &mut workspace,
            &self.identity().env,
            &git,
        )?;
        block_on(locked.finish(snapshot.repo.op_id().clone()))?;
        Ok(snapshot)
    }

    /// Rewrites the megamerge workspace of `project` at `dir` under the
    /// repository's locks and gives its status after: snapshots `@`,
    /// runs `rewrite` on the snapshot, and ends as [`finish_rewrite`]
    /// does. A workspace not made yet is refreshed instead.
    fn rewrite_megamerge(
        &self,
        project: &ProjectId,
        dir: &Path,
        included_runs: &[RunId],
        rewrite: impl FnOnce(
            &session::Snapshot,
            &crate::lock::GitLock,
            &WorkspaceNameBuf,
        ) -> Result<Rewritten, VcsError>,
    ) -> Result<MegamergeStatus, VcsError> {
        if !crate::workspace_init::is_made(dir) {
            return self.refresh_megamerge(project, dir, included_runs);
        }
        let ws_name = megamerge_workspace_name(project);
        let ws_name_buf = WorkspaceNameBuf::from(&ws_name);
        self.link_worktree_at(&ws_name, dir)?;

        let lock = self.lock()?;
        let git = lock.git()?;
        let _ = self.load_to_write(&git)?;
        let mut workspace = crate::vcs::load(self.identity(), dir)?;
        let (locked, before) = session::lock_and_snapshot(
            &mut workspace,
            &self.identity().env,
            &git,
        )?;
        let written = rewrite(&before, &git, &ws_name_buf);
        let (repo, m, wc) = finish_rewrite(locked, &before, written)?;
        build_status(self, &repo, &m, &wc, included_runs, &before.too_large)
    }

    /// Provisions (if missing) or incrementally updates `project`'s always-on
    /// megamerge workspace at `dir` over the minimal committed-head parent set
    /// of `included_runs`.
    ///
    /// Strictly idempotent: when `M` and `@` are unchanged, writes zero jj
    /// operations and touches zero files on disk.
    pub fn refresh_megamerge(
        &self,
        project: &ProjectId,
        dir: &Path,
        included_runs: &[RunId],
    ) -> Result<MegamergeStatus, VcsError> {
        self.refresh_megamerge_with_prior(project, dir, included_runs, None)
    }

    fn refresh_megamerge_with_prior(
        &self,
        project: &ProjectId,
        dir: &Path,
        included_runs: &[RunId],
        prior_m: Option<&(MergedTree, MergedTree, Vec<RunId>)>,
    ) -> Result<MegamergeStatus, VcsError> {
        let ws_name = megamerge_workspace_name(project);
        let ws_name_buf = WorkspaceNameBuf::from(&ws_name);

        if !crate::workspace_init::is_made(dir) {
            let mut provisioned_m_id = None;
            self.create_workspace_at(&ws_name, dir, |repo, tx| {
                let desired = compute_desired_parents(
                    self,
                    tx.repo(),
                    repo,
                    included_runs,
                    None,
                )?;
                let (existing_m, claim_semantic) =
                    resolve_existing_m(repo, project, dir)?;
                let (m, kept_semantic) = match existing_m {
                    Some(old_m)
                        if graph::is_visible(repo.as_ref(), &old_m)? =>
                    {
                        let (new_tree, kept) = recompute_megamerge_tree(
                            tx.repo(),
                            &old_m,
                            &desired,
                            &claim_semantic,
                        )?;
                        let rewritten = session::write_commit(tx, |r| {
                            r.rewrite_commit(&old_m)
                                .set_parents(desired.parent_ids.clone())
                                .set_tree(new_tree.clone())
                        })?;
                        (rewritten, kept)
                    }
                    _ => {
                        let tree = block_on(merge_commit_trees(
                            tx.repo(),
                            &desired.parent_commits,
                        ))?;
                        let fresh = session::write_commit(tx, |r| {
                            r.new_commit(
                                desired.parent_ids.clone(),
                                tree.clone(),
                            )
                        })?;
                        (fresh, Vec::new())
                    }
                };
                heads::claim_megamerge(
                    dir,
                    project,
                    m.change_id(),
                    &kept_semantic,
                )?;
                provisioned_m_id = Some(m.id().clone());

                // Preserve any existing snapshotted `M..=@` stack if `dir` was
                // deleted on disk while the workspace view remained in `repo`.
                if let Some(old_wc_id) =
                    repo.view().get_wc_commit_id(&ws_name_buf).cloned()
                    && block_on(
                        tx.repo().index().is_ancestor(m.id(), &old_wc_id),
                    )
                    .unwrap_or(false)
                {
                    return Ok(tx.repo().store().get_commit(&old_wc_id)?);
                }
                Ok(block_on(tx.repo_mut().check_out(ws_name_buf.clone(), &m))?)
            })?;

            let lock = self.lock()?;
            let _git = lock.git()?;
            let repo = self.load()?;
            if let Some(m_id) = &provisioned_m_id {
                heads::set_megamerge(&repo, project, m_id)?;
            }
            heads::settle(&repo)?;
            let m_id = heads::megamerge_head(&repo, &project.0)?
                .or(provisioned_m_id)
                .ok_or(VcsError::NoParent)?;
            let m = repo.store().get_commit(&m_id)?;
            let wc = session::wc_commit(&repo, &ws_name_buf)?;
            return build_status(self, &repo, &m, &wc, included_runs, &[]);
        }

        self.link_worktree_at(&ws_name, dir)?;
        let lock = self.lock()?;
        let git = lock.git()?;
        let _ = self.load_to_write(&git)?;
        let mut workspace = crate::vcs::load(self.identity(), dir)?;
        let (mut locked, before) = session::lock_and_snapshot(
            &mut workspace,
            &self.identity().env,
            &git,
        )?;

        let written =
            (|| -> Result<(Arc<ReadonlyRepo>, Commit, bool), VcsError> {
                let desired = compute_desired_parents(
                    self,
                    before.repo.as_ref(),
                    &before.repo,
                    included_runs,
                    None,
                )?;
                let (existing_m, claim_semantic) =
                    resolve_existing_m(&before.repo, project, dir)?;

                if let Some(old_m) = existing_m
                    && block_on(
                        before
                            .repo
                            .index()
                            .is_ancestor(old_m.id(), before.wc.id()),
                    )?
                {
                    let (new_m_tree, kept_semantic) = match prior_m {
                        Some((prior_base, prior_m_tree, prior_semantic)) => {
                            recompute_megamerge_tree_from_old_base(
                                before.repo.as_ref(),
                                prior_base,
                                prior_m_tree,
                                &desired,
                                prior_semantic,
                            )?
                        }
                        None => recompute_megamerge_tree(
                            before.repo.as_ref(),
                            &old_m,
                            &desired,
                            &claim_semantic,
                        )?,
                    };
                    let effective_claim_semantic = prior_m
                        .map_or(claim_semantic.as_slice(), |(_, _, s)| {
                            s.as_slice()
                        });
                    if old_m.parent_ids() == desired.parent_ids.as_slice()
                        && old_m.tree().tree_ids() == new_m_tree.tree_ids()
                    {
                        if kept_semantic.as_slice() != effective_claim_semantic
                        {
                            heads::claim_megamerge(
                                dir,
                                project,
                                old_m.change_id(),
                                &kept_semantic,
                            )?;
                        }
                        let repo = sync_git_head_if_moved(
                            &before.repo,
                            &ws_name_buf,
                            dir,
                            &before.wc,
                            &git,
                        )?;
                        let _ = heads::settle(&repo);
                        return Ok((repo, old_m, false));
                    }

                    let mut tx = before.repo.start_transaction();
                    tx.set_workspace_name(&ws_name_buf);
                    let new_m = session::write_commit(&mut tx, |r| {
                        r.rewrite_commit(&old_m)
                            .set_parents(desired.parent_ids.clone())
                            .set_tree(new_m_tree.clone())
                    })?;
                    block_on(tx.repo_mut().rebase_descendants())?;
                    heads::claim_megamerge(
                        dir,
                        project,
                        new_m.change_id(),
                        &kept_semantic,
                    )?;
                    let repo = crate::colocate::commit_in(
                        tx,
                        "refresh megamerge",
                        &git,
                        &ws_name_buf,
                        dir,
                    )?;
                    return Ok((repo, new_m, true));
                }

                // Heal if `M` was externally abandoned or detached from `@`.
                let mut tx = before.repo.start_transaction();
                tx.set_workspace_name(&ws_name_buf);
                let m_tree = block_on(merge_commit_trees(
                    tx.repo(),
                    &desired.parent_commits,
                ))?;
                let new_m = session::write_commit(&mut tx, |r| {
                    r.new_commit(desired.parent_ids.clone(), m_tree.clone())
                })?;
                let new_wc = session::write_commit(&mut tx, |r| {
                    r.new_commit(vec![new_m.id().clone()], new_m.tree())
                })?;
                tx.repo_mut()
                    .set_wc_commit(ws_name_buf.clone(), new_wc.id().clone())?;
                block_on(tx.repo_mut().rebase_descendants())?;
                heads::claim_megamerge(dir, project, new_m.change_id(), &[])?;
                let repo = crate::colocate::commit_in(
                    tx,
                    "refresh megamerge",
                    &git,
                    &ws_name_buf,
                    dir,
                )?;
                Ok((repo, new_m, true))
            })();

        let (repo, m, mutated) = match written {
            Ok(res) => res,
            Err(err) => {
                block_on(locked.finish(before.repo.op_id().clone()))?;
                return Err(err);
            }
        };

        let wc = session::wc_commit(&repo, &ws_name_buf)?;
        if mutated && wc.id() != before.wc.id() {
            block_on(locked.locked_wc().check_out(&wc))?;
        }
        block_on(locked.finish(repo.op_id().clone()))?;
        build_status(self, &repo, &m, &wc, included_runs, &before.too_large)
    }

    /// Snapshots `dir`'s working copy (`WorkingCopyStale`-safe) and returns
    /// the current [`MegamergeStatus`] without rewriting `M`.
    pub fn snapshot_megamerge(
        &self,
        project: &ProjectId,
        dir: &Path,
        included_runs: &[RunId],
    ) -> Result<MegamergeStatus, VcsError> {
        if !crate::workspace_init::is_made(dir) {
            return self.refresh_megamerge(project, dir, included_runs);
        }
        let snapshot = self.snapshot_megamerge_workspace(project, dir)?;

        let (existing_m, _) = resolve_existing_m(&snapshot.repo, project, dir)?;
        let Some(m) = existing_m else {
            return self.refresh_megamerge(project, dir, included_runs);
        };
        build_status(
            self,
            &snapshot.repo,
            &m,
            &snapshot.wc,
            included_runs,
            &snapshot.too_large,
        )
    }

    /// Snapshots `@`, folds ONLY the conflicted paths in `paths` that are now
    /// resolved in `@` (or resolved via an explicit `choice` for markerless
    /// conflicts) into `M`, rewrites `M` in place, and calls
    /// `rebase_descendants()` so unrelated dirty bytes, unresolved conflicts,
    /// and intermediate user commits in `M..=@` are preserved intact.
    pub fn resolve_megamerge_from_working_copy(
        &self,
        project: &ProjectId,
        dir: &Path,
        included_runs: &[RunId],
        paths: &[String],
        choice: Option<ManualConflictChoice>,
    ) -> Result<MegamergeStatus, VcsError> {
        self.rewrite_megamerge(
            project,
            dir,
            included_runs,
            |before, git, ws_name_buf| {
                let (Some(old_m), claim_semantic) =
                    resolve_existing_m(&before.repo, project, dir)?
                else {
                    return Err(VcsError::NoParent);
                };
                if paths.is_empty() {
                    return Ok((before.repo.clone(), old_m, before.wc.clone()));
                }

                let old_m_tree = old_m.tree();
                let wc_tree = before.wc.tree();
                let mut builder = MergedTreeBuilder::new(old_m_tree.clone());
                let mut folded_paths: Vec<(RepoPathBuf, Option<TreeValue>)> =
                    Vec::new();
                let mut seen = HashSet::new();

                for path_str in paths {
                    if !seen.insert(path_str.as_str()) {
                        continue;
                    }
                    let repo_path = RepoPathBuf::from_internal_string(path_str)
                        .map_err(|err| {
                            VcsError::NotInRepo(format!("{path_str}: {err}"))
                        })?;
                    let old_m_val =
                        block_on(old_m_tree.path_value(&repo_path))?;
                    // Only fold paths that are actually conflicted in `old_m`;
                    // never fold unrelated clean-in-base edits into `M`.
                    if old_m_val.is_resolved() {
                        continue;
                    }
                    let resolved: Option<TreeValue> = match choice {
                        None | Some(ManualConflictChoice::WorkingCopy) => {
                            let wc_val =
                                block_on(wc_tree.path_value(&repo_path))?;
                            let Ok(resolved) = wc_val.into_resolved() else {
                                continue;
                            };
                            resolved
                        }
                        Some(ManualConflictChoice::Delete) => None,
                        Some(ManualConflictChoice::KeepPresent) => {
                            let wc_val =
                                block_on(wc_tree.path_value(&repo_path))?;
                            match wc_val.into_resolved().ok().flatten().or_else(
                                || old_m_val.adds().flatten().next().cloned(),
                            ) {
                                Some(tv) => Some(tv),
                                None => continue,
                            }
                        }
                    };
                    builder.set_or_remove(repo_path.clone(), resolved.clone());
                    folded_paths.push((repo_path, resolved));
                }

                if folded_paths.is_empty() {
                    return Ok((before.repo.clone(), old_m, before.wc.clone()));
                }

                let target_m_tree = block_on(builder.write_tree())?;
                if target_m_tree.tree_ids() == old_m_tree.tree_ids() {
                    return Ok((before.repo.clone(), old_m, before.wc.clone()));
                }

                let mut tx = before.repo.start_transaction();
                tx.set_workspace_name(ws_name_buf);
                let new_m = session::write_commit(&mut tx, |r| {
                    r.rewrite_commit(&old_m).set_tree(target_m_tree.clone())
                })?;
                block_on(tx.repo_mut().rebase_descendants())?;

                // When a descendant commit in `M..=@` already held the resolved
                // bytes `R` for a conflict `C` that we just folded into `new_m`,
                // jj's 3-way rebase computes `merge(R, C, R)` which remains a
                // conflict. Snap any rebased descendant's unresolved folded
                // path cleanly to `R` (oldest-first) while preserving every
                // unrelated edit and intermediate user commit.
                if let Some(rebased_wc_id) =
                    tx.repo().view().get_wc_commit_id(ws_name_buf).cloned()
                {
                    let desc_ids = graph::commits_between(
                        tx.repo(),
                        std::slice::from_ref(new_m.id()),
                        &rebased_wc_id,
                    )?;
                    let desc_commits: Vec<Commit> = desc_ids
                        .into_iter()
                        .rev()
                        .map(|id| tx.repo().store().get_commit(&id))
                        .collect::<Result<_, _>>()?;
                    for desc in desc_commits {
                        let Some(current) =
                            graph::unique_visible_commit(tx.repo(), &desc)?
                        else {
                            continue;
                        };
                        let cur_tree = current.tree();
                        let mut fix_builder =
                            MergedTreeBuilder::new(cur_tree.clone());
                        let mut needs_fix = false;
                        for (repo_path, resolved) in &folded_paths {
                            let val = block_on(cur_tree.path_value(repo_path))?;
                            if !val.is_resolved() {
                                fix_builder.set_or_remove(
                                    repo_path.clone(),
                                    resolved.clone(),
                                );
                                needs_fix = true;
                            }
                        }
                        if needs_fix {
                            let fixed_tree =
                                block_on(fix_builder.write_tree())?;
                            session::write_commit(&mut tx, |r| {
                                r.rewrite_commit(&current)
                                    .set_tree(fixed_tree.clone())
                            })?;
                            block_on(tx.repo_mut().rebase_descendants())?;
                        }
                    }
                }

                heads::claim_megamerge(
                    dir,
                    project,
                    new_m.change_id(),
                    &claim_semantic,
                )?;
                let repo = crate::colocate::commit_in(
                    tx,
                    "resolve megamerge",
                    git,
                    ws_name_buf,
                    dir,
                )?;
                let wc = session::wc_commit(&repo, ws_name_buf)?;
                Ok((repo, new_m, wc))
            },
        )
    }

    /// Snapshots `@`, abandons any intermediate `M..@` user commits, and
    /// checks out a fresh empty `@` on top of `M`, restoring disk files to `M`.
    pub fn discard_megamerge_edits(
        &self,
        project: &ProjectId,
        dir: &Path,
        included_runs: &[RunId],
    ) -> Result<MegamergeStatus, VcsError> {
        self.rewrite_megamerge(
            project,
            dir,
            included_runs,
            |before, git, ws_name_buf| {
                let (Some(m), _) =
                    resolve_existing_m(&before.repo, project, dir)?
                else {
                    return Err(VcsError::NoParent);
                };
                let range = graph::commits_between(
                    before.repo.as_ref(),
                    std::slice::from_ref(m.id()),
                    before.wc.id(),
                )?;
                let user_commits =
                    range.iter().filter(|id| *id != before.wc.id()).count();
                let changes = diff::changed_paths(
                    &m.tree(),
                    &before.wc.tree(),
                    &EverythingMatcher,
                )?;
                if changes.is_empty()
                    && user_commits == 0
                    && before.wc.description().is_empty()
                {
                    return Ok((before.repo.clone(), m, before.wc.clone()));
                }

                let mut tx = before.repo.start_transaction();
                tx.set_workspace_name(ws_name_buf);
                for id in &range {
                    let commit = before.repo.store().get_commit(id)?;
                    tx.repo_mut().record_abandoned_commit(&commit);
                }
                let new_wc = session::write_commit(&mut tx, |r| {
                    r.new_commit(vec![m.id().clone()], m.tree())
                })?;
                tx.repo_mut()
                    .set_wc_commit(ws_name_buf.clone(), new_wc.id().clone())?;
                block_on(tx.repo_mut().rebase_descendants())?;
                let repo = crate::colocate::commit_in(
                    tx,
                    "discard megamerge edits",
                    git,
                    ws_name_buf,
                    dir,
                )?;
                let wc = session::wc_commit(&repo, ws_name_buf)?;
                Ok((repo, m, wc))
            },
        )
    }

    /// Preflights routing `M..=@` (or an explicit `pinned` patch) onto
    /// `target_run` without mutating any commits or refs (other than
    /// snapshotting unrecorded disk bytes in `dir`).
    pub fn preflight_move_to_run(
        &self,
        project: &ProjectId,
        dir: &Path,
        target_run: &RunId,
        included_runs: &[RunId],
        pinned: Option<&PinnedPatch>,
    ) -> Result<MoveToRunPreflight, VcsError> {
        if !crate::workspace_init::is_made(dir) {
            let status = self.refresh_megamerge(project, dir, included_runs)?;
            return Ok(MoveToRunPreflight::Empty { status });
        }
        let before = self.snapshot_megamerge_workspace(project, dir)?;

        let (Some(m), _) = resolve_existing_m(&before.repo, project, dir)?
        else {
            let status = self.refresh_megamerge(project, dir, included_runs)?;
            return Ok(MoveToRunPreflight::Empty { status });
        };

        let status = build_status(
            self,
            &before.repo,
            &m,
            &before.wc,
            included_runs,
            &before.too_large,
        )?;
        let (src_m, src_wc, paths) = match pinned {
            Some(p) => {
                let (pm, pwc) = parse_pinned_commits(&before.repo, p)?;
                let changes = diff::changed_paths(
                    &pm.tree(),
                    &pwc.tree(),
                    &EverythingMatcher,
                )?;
                if changes.is_empty() {
                    return Ok(MoveToRunPreflight::Empty { status });
                }
                let paths = changes.into_iter().map(|c| c.path).collect();
                (pm, pwc, paths)
            }
            None => {
                if status.dirty_changes.is_empty() {
                    return Ok(MoveToRunPreflight::Empty { status });
                }
                let paths = status
                    .dirty_changes
                    .iter()
                    .map(|c| c.path.clone())
                    .collect();
                (m.clone(), before.wc.clone(), paths)
            }
        };

        let trunk_id = self.trunk_commit_id(&before.repo);
        let target_base_id = target_run_base_id(
            self,
            &before.repo,
            &trunk_id,
            target_run,
            None,
        )?;
        let target_base = before.repo.store().get_commit(&target_base_id)?;

        let (_, conflict_paths) =
            route_onto(&target_base, "target run head", &src_m, &src_wc)?;
        if !conflict_paths.is_empty() {
            let blocking_runs = runs_blocking_paths(
                self,
                &before.repo,
                &conflict_paths,
                included_runs,
                Some(target_run),
                &target_base.tree(),
            )?;
            return Ok(MoveToRunPreflight::Conflicted {
                paths: conflict_paths,
                blocking_runs,
            });
        }

        Ok(MoveToRunPreflight::Clean { paths, status })
    }

    /// Folds all of `M..=@` (or an explicit `pinned` patch, preserving any
    /// later live edits in `Your changes`) into a newly minted commit on top of
    /// `target_run`'s committed head (or `trunk` when `target_run` has 0
    /// commits), refreshes `M`, and brings `target_run`'s working copy on disk
    /// up to date.
    #[allow(
        clippy::too_many_arguments,
        reason = "explicit target run, message, and optional pinned patch"
    )]
    pub fn move_megamerge_to_run(
        &self,
        project: &ProjectId,
        dir: &Path,
        target_run: &RunId,
        target_run_dir: Option<&Path>,
        message: &str,
        included_runs: &[RunId],
        pinned: Option<&PinnedPatch>,
    ) -> Result<MoveToRunOutcome, VcsError> {
        if !crate::workspace_init::is_made(dir) {
            let status = self.refresh_megamerge(project, dir, included_runs)?;
            return Ok(MoveToRunOutcome::Empty { status });
        }
        let ws_name = megamerge_workspace_name(project);
        let ws_name_buf = WorkspaceNameBuf::from(&ws_name);
        self.link_worktree_at(&ws_name, dir)?;

        let lock = self.lock()?;
        let git = lock.git()?;
        let initial_repo = self.load_to_write(&git)?;

        // Snapshot target run's workspace first (if present on disk) and
        // drop its lock before taking megamerge's working-copy lock.
        if let Some((_, existing_target_dir)) =
            find_run_workspace(self, &initial_repo, target_run, target_run_dir)?
        {
            freshen_workspace_on_disk(self, &existing_target_dir, &git)?;
        } else if let Some(td) = target_run_dir {
            freshen_workspace_on_disk(self, td, &git)?;
        }

        let mut workspace = crate::vcs::load(self.identity(), dir)?;
        let (mut locked, before) = session::lock_and_snapshot(
            &mut workspace,
            &self.identity().env,
            &git,
        )?;

        enum Step {
            Empty(MegamergeStatus),
            Conflicted {
                paths: Vec<String>,
                blocking_runs: Vec<RunId>,
            },
            Moved {
                repo: Arc<ReadonlyRepo>,
                m_id: CommitId,
                wc: Commit,
                minted_id: String,
                minted_change_id: String,
                paths: Vec<String>,
                target_disk_dir: Option<PathBuf>,
            },
        }

        let step = (|| -> Result<Step, VcsError> {
            let (Some(old_m), claim_semantic) =
                resolve_existing_m(&before.repo, project, dir)?
            else {
                return Err(VcsError::NoParent);
            };
            let (src_m, src_wc, paths) =
                route_source(&before.repo, &old_m, &before.wc, pinned)?;
            if paths.is_empty() {
                let status = build_status(
                    self,
                    &before.repo,
                    &old_m,
                    &before.wc,
                    included_runs,
                    &before.too_large,
                )?;
                return Ok(Step::Empty(status));
            }

            let trunk_id = self.trunk_commit_id(&before.repo);
            let target_base_id = target_run_base_id(
                self,
                &before.repo,
                &trunk_id,
                target_run,
                target_run_dir,
            )?;
            let target_base =
                before.repo.store().get_commit(&target_base_id)?;

            let (merged_onto_target, conflict_paths) =
                route_onto(&target_base, "target run head", &src_m, &src_wc)?;
            if !conflict_paths.is_empty() {
                let blocking_runs = runs_blocking_paths(
                    self,
                    &before.repo,
                    &conflict_paths,
                    included_runs,
                    Some(target_run),
                    &target_base.tree(),
                )?;
                return Ok(Step::Conflicted {
                    paths: conflict_paths,
                    blocking_runs,
                });
            }

            let target_ws = find_run_workspace(
                self,
                &before.repo,
                target_run,
                target_run_dir,
            )?;

            let mut tx = before.repo.start_transaction();
            tx.set_workspace_name(&ws_name_buf);

            // 1. Mint a clean commit on `[target_base.id()]`.
            let formatted = route_description(message);
            let minted = session::write_commit(&mut tx, |r| {
                r.new_commit(
                    vec![target_base.id().clone()],
                    merged_onto_target.clone(),
                )
                .set_description(formatted.clone())
            })?;

            // 2. Compute refreshed `M` and remainder `@` before committing so
            //    any conflict between later live edits and `new_m` aborts cleanly
            //    with zero mutation.
            let desired = compute_desired_parents(
                self,
                tx.repo(),
                &before.repo,
                included_runs,
                Some((target_run, minted.id())),
            )?;
            let (new_m_tree, kept_semantic) = recompute_megamerge_tree(
                tx.repo(),
                &old_m,
                &desired,
                &claim_semantic,
            )?;
            let new_wc_tree = match compute_remainder_wc_tree(
                &new_m_tree,
                &old_m,
                &before.wc,
                &src_m,
                &src_wc,
            )? {
                Ok(tree) => tree,
                Err(remainder_conflicts) => {
                    return Ok(Step::Conflicted {
                        paths: remainder_conflicts,
                        blocking_runs: vec![target_run.clone()],
                    });
                }
            };

            // 3. Advance `target_run`'s workspace `@` (preserving any WIP) and claim.
            let target_disk_dir =
                if let Some((target_ws_name, ws_dir)) = &target_ws {
                    let target_wc =
                        session::wc_commit(&before.repo, target_ws_name)?;
                    let target_dirty =
                        !block_on(target_wc.is_empty(tx.repo().index()))?
                            || !target_wc.description().is_empty();
                    if target_dirty {
                        land::rebase_roots_onto(
                            &mut tx,
                            vec![target_wc],
                            minted.id(),
                        )?;
                    } else {
                        block_on(
                            tx.repo_mut()
                                .check_out(target_ws_name.clone(), &minted),
                        )?;
                    }
                    heads::point(
                        &mut tx,
                        &Head::Run(target_run.clone()),
                        target_ws_name,
                        minted.id(),
                    )?;
                    Some(ws_dir.clone())
                } else {
                    target_run_dir.map(Path::to_path_buf)
                };

            // 4. Abandon `old_m..=before.wc` and refresh `M` + `megamerge@`
            //    (holding any later live edits above `new_m`).
            let range = graph::commits_between(
                before.repo.as_ref(),
                std::slice::from_ref(old_m.id()),
                before.wc.id(),
            )?;
            for id in &range {
                let commit = before.repo.store().get_commit(id)?;
                tx.repo_mut().record_abandoned_commit(&commit);
            }

            let new_m = if old_m.parent_ids() == desired.parent_ids.as_slice()
                && old_m.tree().tree_ids() == new_m_tree.tree_ids()
            {
                old_m.clone()
            } else {
                session::write_commit(&mut tx, |r| {
                    r.rewrite_commit(&old_m)
                        .set_parents(desired.parent_ids.clone())
                        .set_tree(new_m_tree.clone())
                })?
            };
            let new_wc = session::write_commit(&mut tx, |r| {
                r.new_commit(vec![new_m.id().clone()], new_wc_tree.clone())
            })?;
            tx.repo_mut()
                .set_wc_commit(ws_name_buf.clone(), new_wc.id().clone())?;
            block_on(tx.repo_mut().rebase_descendants())?;
            heads::claim_megamerge(
                dir,
                project,
                new_m.change_id(),
                &kept_semantic,
            )?;

            let repo = crate::colocate::commit_in(
                tx,
                "move megamerge edits to run",
                &git,
                &ws_name_buf,
                dir,
            )?;
            if target_ws.is_none() {
                heads::set_run_ref(&repo, target_run, minted.id())?;
            }
            let wc = session::wc_commit(&repo, &ws_name_buf)?;
            Ok(Step::Moved {
                repo,
                m_id: new_m.id().clone(),
                wc,
                minted_id: minted.id().hex(),
                minted_change_id: minted.change_id().reverse_hex(),
                paths,
                target_disk_dir,
            })
        })();

        match step {
            Ok(Step::Empty(status)) => {
                block_on(locked.finish(before.repo.op_id().clone()))?;
                Ok(MoveToRunOutcome::Empty { status })
            }
            Ok(Step::Conflicted {
                paths,
                blocking_runs,
            }) => {
                block_on(locked.finish(before.repo.op_id().clone()))?;
                Ok(MoveToRunOutcome::Conflicted {
                    paths,
                    blocking_runs,
                })
            }
            Ok(Step::Moved {
                repo,
                m_id,
                wc,
                minted_id,
                minted_change_id,
                paths,
                target_disk_dir,
            }) => {
                if wc.id() != before.wc.id() {
                    block_on(locked.locked_wc().check_out(&wc))?;
                }
                // `finish` consumes `locked`, releasing megamerge's working-copy
                // lock before we touch `target_run`'s disk working copy.
                block_on(locked.finish(repo.op_id().clone()))?;
                drop(workspace);

                if let Some(td) = target_disk_dir {
                    freshen_workspace_on_disk(self, &td, &git)?;
                }
                let final_repo = self.load()?;
                let final_m = final_repo.store().get_commit(&m_id)?;
                let final_wc = session::wc_commit(&final_repo, &ws_name_buf)?;
                let status = build_status(
                    self,
                    &final_repo,
                    &final_m,
                    &final_wc,
                    included_runs,
                    &before.too_large,
                )?;
                Ok(MoveToRunOutcome::Moved {
                    commit_id: minted_id,
                    change_id: minted_change_id,
                    paths,
                    status,
                })
            }
            Err(err) => {
                block_on(locked.finish(before.repo.op_id().clone()))?;
                Err(err)
            }
        }
    }

    /// Extracts `M..=@` (or an explicit `pinned` patch, preserving any later
    /// live edits in `Your changes`) onto `trunk` into a brand-new run
    /// workspace at `new_workspace_dir` (refusing with
    /// [`ExtractToRunOutcome::DependsOnRuns`] and zero mutation if the edits
    /// depend on an active sibling run), then refreshes `M` with `new_run`
    /// included.
    #[allow(
        clippy::too_many_arguments,
        reason = "explicit workspace path, run identity, and optional pinned patch"
    )]
    pub fn extract_megamerge_to_new_run(
        &self,
        project: &ProjectId,
        dir: &Path,
        new_run: &RunId,
        new_workspace_name: &str,
        new_workspace_dir: &Path,
        message: &str,
        included_runs: &[RunId],
        pinned: Option<&PinnedPatch>,
    ) -> Result<ExtractToRunOutcome, VcsError> {
        if !crate::workspace_init::is_made(dir) {
            let status = self.refresh_megamerge(project, dir, included_runs)?;
            return Ok(ExtractToRunOutcome::Empty { status });
        }
        let ws_name = megamerge_workspace_name(project);
        let ws_name_buf = WorkspaceNameBuf::from(&ws_name);
        self.link_worktree_at(&ws_name, dir)?;

        let preflight = {
            let lock = self.lock()?;
            let git = lock.git()?;
            let _ = self.load_to_write(&git)?;
            let mut workspace = crate::vcs::load(self.identity(), dir)?;
            let (locked, before) = session::lock_and_snapshot(
                &mut workspace,
                &self.identity().env,
                &git,
            )?;
            block_on(locked.finish(before.repo.op_id().clone()))?;

            let (Some(m), _) = resolve_existing_m(&before.repo, project, dir)?
            else {
                return Err(VcsError::NoParent);
            };
            let (src_m, src_wc, paths) =
                route_source(&before.repo, &m, &before.wc, pinned)?;
            if paths.is_empty() {
                let status = build_status(
                    self,
                    &before.repo,
                    &m,
                    &before.wc,
                    included_runs,
                    &before.too_large,
                )?;
                return Ok(ExtractToRunOutcome::Empty { status });
            }
            let trunk_id = self.trunk_commit_id(&before.repo);
            let trunk = before.repo.store().get_commit(&trunk_id)?;
            let (extracted_tree, conflict_paths) =
                route_onto(&trunk, "trunk", &src_m, &src_wc)?;
            if !conflict_paths.is_empty() {
                let runs = runs_blocking_paths(
                    self,
                    &before.repo,
                    &conflict_paths,
                    included_runs,
                    None,
                    &trunk.tree(),
                )?;
                return Ok(ExtractToRunOutcome::DependsOnRuns {
                    paths: conflict_paths,
                    runs,
                });
            }
            let (tree_ids, labels) = extracted_tree.into_tree_ids_and_labels();
            let effective_pinned = PinnedPatch {
                m_commit_id: src_m.id().hex(),
                wc_commit_id: src_wc.id().hex(),
            };
            (trunk_id, tree_ids, labels, paths, effective_pinned)
        };

        let (trunk_id, tree_ids, labels, paths, effective_pinned) = preflight;
        let formatted = route_description(message);
        let mut minted_ids: Option<(CommitId, String)> = None;

        self.create_workspace_at(
            new_workspace_name,
            new_workspace_dir,
            |repo, tx| {
                let extracted_tree = MergedTree::new(
                    tx.repo().store().clone(),
                    tree_ids.clone(),
                    labels.clone(),
                );
                let minted = session::write_commit(tx, |r| {
                    r.new_commit(vec![trunk_id.clone()], extracted_tree.clone())
                        .set_description(formatted.clone())
                })?;
                heads::claim_run_dir(
                    repo,
                    WorkspaceName::new(new_workspace_name),
                    new_workspace_dir,
                    new_run,
                )?;
                if &trunk_id != repo.store().root_commit_id() {
                    heads::record_workspace_base(new_workspace_dir, &trunk_id)?;
                }
                let wc = block_on(tx.repo_mut().check_out(
                    WorkspaceNameBuf::from(new_workspace_name),
                    &minted,
                ))?;
                minted_ids = Some((
                    minted.id().clone(),
                    minted.change_id().reverse_hex(),
                ));
                Ok(wc)
            },
        )?;

        let (minted_id, minted_change_id) =
            minted_ids.ok_or(VcsError::NoParent)?;

        let mut with_new_run = included_runs.to_vec();
        if !with_new_run.contains(new_run) {
            with_new_run.push(new_run.clone());
        }

        // Refresh `M` with `new_run` included and preserve any later live edits
        // made after `effective_pinned` in `megamerge@`.
        let lock = self.lock()?;
        let git = lock.git()?;
        let mut workspace = crate::vcs::load(self.identity(), dir)?;
        let (locked, before) = session::lock_and_snapshot(
            &mut workspace,
            &self.identity().env,
            &git,
        )?;

        let written =
            (|| -> Result<(Arc<ReadonlyRepo>, Commit, Commit), VcsError> {
                heads::set_run_ref(&before.repo, new_run, &minted_id)?;
                let (Some(old_m), claim_semantic) =
                    resolve_existing_m(&before.repo, project, dir)?
                else {
                    return Err(VcsError::NoParent);
                };
                let (src_m, src_wc) =
                    parse_pinned_commits(&before.repo, &effective_pinned)?;
                let range = graph::commits_between(
                    before.repo.as_ref(),
                    std::slice::from_ref(old_m.id()),
                    before.wc.id(),
                )?;

                let mut tx = before.repo.start_transaction();
                tx.set_workspace_name(&ws_name_buf);
                for id in &range {
                    let commit = before.repo.store().get_commit(id)?;
                    tx.repo_mut().record_abandoned_commit(&commit);
                }
                let desired = compute_desired_parents(
                    self,
                    tx.repo(),
                    &before.repo,
                    &with_new_run,
                    Some((new_run, &minted_id)),
                )?;
                let (new_m_tree, kept_semantic) = recompute_megamerge_tree(
                    tx.repo(),
                    &old_m,
                    &desired,
                    &claim_semantic,
                )?;
                let new_wc_tree = match compute_remainder_wc_tree(
                    &new_m_tree,
                    &old_m,
                    &before.wc,
                    &src_m,
                    &src_wc,
                )? {
                    Ok(tree) => tree,
                    Err(_) => new_m_tree.clone(),
                };
                let new_m = session::write_commit(&mut tx, |r| {
                    r.rewrite_commit(&old_m)
                        .set_parents(desired.parent_ids.clone())
                        .set_tree(new_m_tree.clone())
                })?;
                let new_wc = session::write_commit(&mut tx, |r| {
                    r.new_commit(vec![new_m.id().clone()], new_wc_tree.clone())
                })?;
                tx.repo_mut()
                    .set_wc_commit(ws_name_buf.clone(), new_wc.id().clone())?;
                block_on(tx.repo_mut().rebase_descendants())?;
                heads::claim_megamerge(
                    dir,
                    project,
                    new_m.change_id(),
                    &kept_semantic,
                )?;
                let repo = crate::colocate::commit_in(
                    tx,
                    "extract megamerge edits to new run",
                    &git,
                    &ws_name_buf,
                    dir,
                )?;
                let wc = session::wc_commit(&repo, &ws_name_buf)?;
                Ok((repo, new_m, wc))
            })();

        let (repo, m, wc) = finish_rewrite(locked, &before, written)?;
        let status = build_status(
            self,
            &repo,
            &m,
            &wc,
            &with_new_run,
            &before.too_large,
        )?;
        Ok(ExtractToRunOutcome::Extracted {
            commit_id: minted_id.hex(),
            change_id: minted_change_id,
            paths,
            status,
        })
    }

    /// Preflights each run in `idle_runs` onto `trunk`, rebases all clean
    /// idle arms atomically (updating `Head::Run`, `MovedOnto`, `@`, and any
    /// `Fork` descendants while leaving conflicted arms untouched on their
    /// prior base), freshens rebased workspaces on disk, and refreshes `M`.
    pub fn update_megamerge_from_main(
        &self,
        project: &ProjectId,
        dir: &Path,
        idle_runs: &[RunId],
        included_runs: &[RunId],
    ) -> Result<UpdateFromMainOutcome, VcsError> {
        let megamerge_ws_name = megamerge_workspace_name(project);
        let mut rebased_runs = Vec::new();
        let mut conflicted_runs = Vec::new();
        let mut prior_m = None;

        {
            let lock = self.lock()?;
            let git = lock.git()?;
            let initial_repo = self.load_to_write(&git)?;

            // Snapshot any open idle run workspaces on disk before rebasing
            // so pending disk edits ride along cleanly with `@`.
            for run in dedup_runs(idle_runs) {
                if let Some((_, ws_dir)) =
                    find_run_workspace(self, &initial_repo, &run, None)?
                {
                    freshen_workspace_on_disk(self, &ws_dir, &git)?;
                }
            }

            let repo = self.load()?;
            let trunk_id = self.trunk_commit_id(&repo);
            let mut clean_roots: Vec<Commit> = Vec::new();
            let mut seen_root_ids: HashSet<CommitId> = HashSet::new();

            for run in dedup_runs(idle_runs) {
                let Some(head_id) = heads::run_head_id(&repo, &run.0)? else {
                    continue;
                };
                let mut bases = vec![trunk_id.clone()];
                if let Some(run_base) = heads::run_base_id(&repo, &run.0)?
                    && !bases.contains(&run_base)
                {
                    bases.push(run_base);
                }
                let range =
                    graph::commits_between(repo.as_ref(), &bases, &head_id)?;
                if range.is_empty() {
                    continue;
                }
                let roots = graph::roots_of_range(repo.as_ref(), &range)?;
                let already_on_trunk = roots.iter().all(|root| {
                    root.parent_ids() == std::slice::from_ref(&trunk_id)
                });
                if already_on_trunk {
                    continue;
                }

                // Trial rebase in an uncommitted scratch transaction.
                let mut trial_tx = repo.start_transaction();
                land::rebase_roots_onto(
                    &mut trial_tx,
                    roots.clone(),
                    &trunk_id,
                )?;
                let mut new_conflicts = BTreeSet::new();
                for old_id in range.iter().rev() {
                    let old_commit = repo.store().get_commit(old_id)?;
                    let old_conflict_set: HashSet<String> =
                        graph::conflict_paths(&old_commit)
                            .into_iter()
                            .collect();
                    if let Some(rebased) = graph::unique_visible_commit(
                        trial_tx.repo(),
                        &old_commit,
                    )? {
                        for path in graph::conflict_paths(&rebased) {
                            if !old_conflict_set.contains(&path) {
                                new_conflicts.insert(path);
                            }
                        }
                    }
                }
                drop(trial_tx);

                if !new_conflicts.is_empty() {
                    conflicted_runs
                        .push((run, new_conflicts.into_iter().collect()));
                } else {
                    for root in roots {
                        if seen_root_ids.insert(root.id().clone()) {
                            clean_roots.push(root);
                        }
                    }
                    rebased_runs.push(run);
                }
            }

            if !clean_roots.is_empty() {
                prior_m = capture_pre_rebase_m(&repo, project, dir)?;
                let wc_before: BTreeMap<WorkspaceNameBuf, CommitId> =
                    repo.view().wc_commit_ids().clone();
                let mut tx = repo.start_transaction();
                land::rebase_roots_onto(&mut tx, clean_roots, &trunk_id)?;

                // Record `.jj/heiko-moved-onto` and `refs/heiko/bases/<run>`
                // for rebased runs before committing the operation, matching
                // `land::move_onto`.
                for run in &rebased_runs {
                    record_run_moved_onto(self, &repo, run, &trunk_id)?;
                }

                let after_repo =
                    crate::colocate::commit(tx, "update runs from main", &git)?;

                // Sequentially bring every rebased run/fork workspace on disk
                // up to date (excluding `main` and `megamerge`, which refreshes next).
                freshen_moved_workspaces(
                    self,
                    &after_repo,
                    &wc_before,
                    &megamerge_ws_name,
                    &git,
                )?;
            }
        }

        let status = self.refresh_megamerge_with_prior(
            project,
            dir,
            included_runs,
            prior_m.as_ref(),
        )?;
        Ok(UpdateFromMainOutcome {
            rebased_runs,
            conflicted_runs,
            status,
        })
    }

    /// Force-rebases a single idle `run` onto `trunk`, freshening `run`'s
    /// workspace (materializing any Jujutsu conflict markers on disk so `run`
    /// can resolve them) and refreshing `M`.
    pub fn rebase_run_onto_main(
        &self,
        project: &ProjectId,
        dir: &Path,
        run: &RunId,
        included_runs: &[RunId],
    ) -> Result<(Vec<String>, MegamergeStatus), VcsError> {
        let megamerge_ws_name = megamerge_workspace_name(project);
        let mut conflicts = Vec::new();
        let mut prior_m = None;
        {
            let lock = self.lock()?;
            let git = lock.git()?;
            let initial_repo = self.load_to_write(&git)?;
            if let Some((_, ws_dir)) =
                find_run_workspace(self, &initial_repo, run, None)?
            {
                freshen_workspace_on_disk(self, &ws_dir, &git)?;
            }

            let repo = self.load()?;
            let trunk_id = self.trunk_commit_id(&repo);
            if let Some(head_id) = heads::run_head_id(&repo, &run.0)? {
                let mut bases = vec![trunk_id.clone()];
                if let Some(run_base) = heads::run_base_id(&repo, &run.0)?
                    && !bases.contains(&run_base)
                {
                    bases.push(run_base);
                }
                let range =
                    graph::commits_between(repo.as_ref(), &bases, &head_id)?;
                if !range.is_empty() {
                    let roots = graph::roots_of_range(repo.as_ref(), &range)?;
                    let already_on_trunk = roots.iter().all(|root| {
                        root.parent_ids() == std::slice::from_ref(&trunk_id)
                    });
                    if !already_on_trunk {
                        prior_m = capture_pre_rebase_m(&repo, project, dir)?;
                        let wc_before: BTreeMap<WorkspaceNameBuf, CommitId> =
                            repo.view().wc_commit_ids().clone();
                        let mut tx = repo.start_transaction();
                        land::rebase_roots_onto(&mut tx, roots, &trunk_id)?;
                        record_run_moved_onto(self, &repo, run, &trunk_id)?;
                        let after_repo = crate::colocate::commit(
                            tx,
                            "rebase run onto main",
                            &git,
                        )?;
                        freshen_moved_workspaces(
                            self,
                            &after_repo,
                            &wc_before,
                            &megamerge_ws_name,
                            &git,
                        )?;
                        let final_repo = self.load()?;
                        if let Some((ws_name, _)) =
                            find_run_workspace(self, &final_repo, run, None)?
                        {
                            let wc = session::wc_commit(&final_repo, &ws_name)?;
                            conflicts = graph::conflict_paths(&wc);
                        } else if let Some(new_head_id) =
                            heads::run_head_id(&final_repo, &run.0)?
                        {
                            let commit =
                                final_repo.store().get_commit(&new_head_id)?;
                            conflicts = graph::conflict_paths(&commit);
                        }
                    }
                }
            }
        }
        let status = self.refresh_megamerge_with_prior(
            project,
            dir,
            included_runs,
            prior_m.as_ref(),
        )?;
        Ok((conflicts, status))
    }

    /// Detaches `dropping_run` from `project`'s megamerge parents *before*
    /// `abandon_beyond` runs so `M` never descends from an abandoned run.
    /// Returns `Ok(None)` when `heiko-megamerge-<project>` does not exist.
    pub fn detach_run_from_megamerge(
        &self,
        project: &ProjectId,
        dir: &Path,
        dropping_run: &RunId,
        remaining_included_runs: &[RunId],
    ) -> Result<Option<MegamergeStatus>, VcsError> {
        let ws_name = megamerge_workspace_name(project);
        if self.workspace_head(&ws_name)?.is_none()
            && !crate::workspace_init::is_made(dir)
        {
            return Ok(None);
        }
        let filtered: Vec<RunId> = remaining_included_runs
            .iter()
            .filter(|&run| run != dropping_run)
            .cloned()
            .collect();
        self.refresh_megamerge(project, dir, &filtered).map(Some)
    }

    /// Forgets `project`'s megamerge workspace at `dir` and removes its
    /// [`Head::Megamerge`] ref.
    pub fn forget_megamerge(
        &self,
        project: &ProjectId,
        dir: &Path,
    ) -> Result<(), VcsError> {
        let ws_name = megamerge_workspace_name(project);
        if let Some(ws_name) = crate::RunWorkspaceName::new(&ws_name) {
            self.forget_workspace_at(&ws_name, dir)?;
        }
        self.remove_head(&Head::Megamerge(project.clone()))
    }
}

impl Checkout {
    /// Async wrapper around [`CheckoutRepo::refresh_megamerge`].
    pub async fn refresh_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
    ) -> Result<MegamergeStatus, VcsError> {
        self.run(move |checkout| {
            checkout.refresh_megamerge(&project, &dir, &included_runs)
        })
        .await
    }

    /// Async wrapper around [`CheckoutRepo::snapshot_megamerge`].
    pub async fn snapshot_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
    ) -> Result<MegamergeStatus, VcsError> {
        self.run(move |checkout| {
            checkout.snapshot_megamerge(&project, &dir, &included_runs)
        })
        .await
    }

    /// Async wrapper around [`CheckoutRepo::resolve_megamerge_from_working_copy`].
    pub async fn resolve_megamerge_from_working_copy(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
        paths: Vec<String>,
        choice: Option<ManualConflictChoice>,
    ) -> Result<MegamergeStatus, VcsError> {
        self.run(move |checkout| {
            checkout.resolve_megamerge_from_working_copy(
                &project,
                &dir,
                &included_runs,
                &paths,
                choice,
            )
        })
        .await
    }

    /// Async wrapper around [`CheckoutRepo::discard_megamerge_edits`].
    pub async fn discard_megamerge_edits(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
    ) -> Result<MegamergeStatus, VcsError> {
        self.run(move |checkout| {
            checkout.discard_megamerge_edits(&project, &dir, &included_runs)
        })
        .await
    }

    /// Async wrapper around [`CheckoutRepo::preflight_move_to_run`].
    pub async fn preflight_move_to_run(
        &self,
        project: ProjectId,
        dir: PathBuf,
        target_run: RunId,
        included_runs: Vec<RunId>,
        pinned: Option<PinnedPatch>,
    ) -> Result<MoveToRunPreflight, VcsError> {
        self.run(move |checkout| {
            checkout.preflight_move_to_run(
                &project,
                &dir,
                &target_run,
                &included_runs,
                pinned.as_ref(),
            )
        })
        .await
    }

    /// Async wrapper around [`CheckoutRepo::move_megamerge_to_run`].
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors CheckoutRepo::move_megamerge_to_run"
    )]
    pub async fn move_megamerge_to_run(
        &self,
        project: ProjectId,
        dir: PathBuf,
        target_run: RunId,
        target_run_dir: Option<PathBuf>,
        message: String,
        included_runs: Vec<RunId>,
        pinned: Option<PinnedPatch>,
    ) -> Result<MoveToRunOutcome, VcsError> {
        self.run(move |checkout| {
            checkout.move_megamerge_to_run(
                &project,
                &dir,
                &target_run,
                target_run_dir.as_deref(),
                &message,
                &included_runs,
                pinned.as_ref(),
            )
        })
        .await
    }

    /// Async wrapper around [`CheckoutRepo::extract_megamerge_to_new_run`].
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors CheckoutRepo::extract_megamerge_to_new_run"
    )]
    pub async fn extract_megamerge_to_new_run(
        &self,
        project: ProjectId,
        dir: PathBuf,
        new_run: RunId,
        new_workspace_name: String,
        new_workspace_dir: PathBuf,
        message: String,
        included_runs: Vec<RunId>,
        pinned: Option<PinnedPatch>,
    ) -> Result<ExtractToRunOutcome, VcsError> {
        self.run(move |checkout| {
            checkout.extract_megamerge_to_new_run(
                &project,
                &dir,
                &new_run,
                &new_workspace_name,
                &new_workspace_dir,
                &message,
                &included_runs,
                pinned.as_ref(),
            )
        })
        .await
    }

    /// Async wrapper around [`CheckoutRepo::update_megamerge_from_main`].
    pub async fn update_megamerge_from_main(
        &self,
        project: ProjectId,
        dir: PathBuf,
        idle_runs: Vec<RunId>,
        included_runs: Vec<RunId>,
    ) -> Result<UpdateFromMainOutcome, VcsError> {
        self.run(move |checkout| {
            checkout.update_megamerge_from_main(
                &project,
                &dir,
                &idle_runs,
                &included_runs,
            )
        })
        .await
    }

    /// Async wrapper around [`CheckoutRepo::rebase_run_onto_main`].
    pub async fn rebase_run_onto_main(
        &self,
        project: ProjectId,
        dir: PathBuf,
        run: RunId,
        included_runs: Vec<RunId>,
    ) -> Result<(Vec<String>, MegamergeStatus), VcsError> {
        self.run(move |checkout| {
            checkout.rebase_run_onto_main(&project, &dir, &run, &included_runs)
        })
        .await
    }

    /// Async wrapper around [`CheckoutRepo::detach_run_from_megamerge`].
    pub async fn detach_run_from_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
        dropping_run: RunId,
        remaining_included_runs: Vec<RunId>,
    ) -> Result<Option<MegamergeStatus>, VcsError> {
        self.run(move |checkout| {
            checkout.detach_run_from_megamerge(
                &project,
                &dir,
                &dropping_run,
                &remaining_included_runs,
            )
        })
        .await
    }

    /// Async wrapper around [`CheckoutRepo::forget_megamerge`].
    pub async fn forget_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
    ) -> Result<(), VcsError> {
        self.run(move |checkout| checkout.forget_megamerge(&project, &dir))
            .await
    }
}

/// Directory names skipped at `read_dir` entry time by the workspace
/// fingerprint scanner so build/VCS churn never wakes the megamerge worker.
pub const IGNORED_WATCH_DIRS: &[&str] = &[
    ".jj",
    ".git",
    "target",
    "node_modules",
    ".direnv",
    ".venv",
    "dist",
    "build",
    "__pycache__",
];

/// Computes a deterministic 64-bit FNV-1a tree fingerprint over all non-ignored
/// entries inside `repo_dir`, plus any tracked files living under ignored-name
/// directories (`tracked_ignored`), hashing Unix executable bits and exact
/// symlink target bytes.
pub fn fingerprint_repo_tree(
    repo_dir: &Path,
    tracked_ignored: &[String],
) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;

    fn hash_bytes(hash: &mut u64, bytes: &[u8]) {
        for &byte in bytes {
            *hash ^= u64::from(byte);
            *hash = hash.wrapping_mul(FNV_PRIME);
        }
    }

    fn hash_u64(hash: &mut u64, val: u64) {
        hash_bytes(hash, &val.to_le_bytes());
    }

    #[cfg(unix)]
    fn exec_bits(meta: &std::fs::Metadata) -> u32 {
        use std::os::unix::fs::PermissionsExt as _;
        meta.permissions().mode() & 0o111
    }

    #[cfg(not(unix))]
    fn exec_bits(_meta: &std::fs::Metadata) -> u32 {
        0
    }

    type FingerprintEntry = (String, u8, u32, u64, u128, Vec<u8>);

    fn stat_entry(
        rel: String,
        path: &Path,
        ft: std::fs::FileType,
        out: &mut Vec<FingerprintEntry>,
    ) {
        if ft.is_symlink() {
            let target_bytes = std::fs::read_link(path)
                .map(|t| t.as_os_str().as_encoded_bytes().to_vec())
                .unwrap_or_default();
            out.push((rel, 2, 0, target_bytes.len() as u64, 0, target_bytes));
        } else if let Ok(meta) = std::fs::symlink_metadata(path) {
            let mtime_nanos = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            out.push((
                rel,
                0,
                exec_bits(&meta),
                meta.len(),
                mtime_nanos,
                Vec::new(),
            ));
        }
    }

    fn walk_dir(base: &Path, dir: &Path, out: &mut Vec<FingerprintEntry>) {
        let Ok(read_dir) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = read_dir.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let file_name = entry.file_name();
            let name_str = file_name.to_string_lossy();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() && IGNORED_WATCH_DIRS.contains(&name_str.as_ref()) {
                continue;
            }
            let path = entry.path();
            let rel = path
                .strip_prefix(base)
                .unwrap_or(&path)
                .to_string_lossy()
                .into_owned();
            if ft.is_dir() {
                out.push((rel, 1, 0, 0, 0, Vec::new()));
                walk_dir(base, &path, out);
            } else {
                stat_entry(rel, &path, ft, out);
            }
        }
    }

    let mut hash = FNV_OFFSET;
    if !repo_dir.exists() {
        hash_bytes(&mut hash, &[0x00]);
        return hash;
    }
    let mut items = Vec::new();
    walk_dir(repo_dir, repo_dir, &mut items);
    if !tracked_ignored.is_empty() {
        let mut sorted_tracked = tracked_ignored.to_vec();
        sorted_tracked.sort();
        sorted_tracked.dedup();
        for rel in sorted_tracked {
            // Never inspect `.jj` or `.git` metadata.
            if rel.split('/').any(|c| c == ".jj" || c == ".git") {
                continue;
            }
            let full = repo_dir.join(&rel);
            if let Ok(meta) = std::fs::symlink_metadata(&full) {
                stat_entry(rel, &full, meta.file_type(), &mut items);
            } else {
                // Tracked file was deleted on disk.
                items.push((rel, 3, 0, 0, 0, Vec::new()));
            }
        }
    }
    for (rel, kind, mode_bits, len, mtime, target) in items {
        hash_bytes(&mut hash, rel.as_bytes());
        hash_bytes(&mut hash, &[0x00, kind]);
        hash_bytes(&mut hash, &mode_bits.to_le_bytes());
        hash_u64(&mut hash, len);
        hash_bytes(&mut hash, &mtime.to_le_bytes());
        if !target.is_empty() {
            hash_bytes(&mut hash, &[0xfe]);
            hash_bytes(&mut hash, &target);
        }
    }
    hash
}

#[cfg(test)]
mod fingerprint_tests {
    use super::*;

    #[test]
    fn fingerprint_detects_source_edits_and_skips_ignored_build_and_vcs_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let api = tmp.path().join("api");
        std::fs::create_dir_all(api.join("src")).unwrap();
        std::fs::write(api.join("src/lib.rs"), "pub fn v() -> u32 { 1 }\n")
            .unwrap();

        let fp1 = fingerprint_repo_tree(&api, &[]);
        assert_eq!(fp1, fingerprint_repo_tree(&api, &[]));

        // Churn inside every ignored directory must produce zero fingerprint delta.
        for ignored in IGNORED_WATCH_DIRS {
            let dir = api.join(ignored).join("nested");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("blob.bin"), vec![42u8; 256]).unwrap();
        }
        assert_eq!(
            fp1,
            fingerprint_repo_tree(&api, &[]),
            "ignored VCS/build churn must not alter workspace fingerprint"
        );

        // Saving a real source file changes the fingerprint immediately.
        std::fs::write(api.join("src/lib.rs"), "pub fn v() -> u32 { 222 }\n")
            .unwrap();
        assert_ne!(fp1, fingerprint_repo_tree(&api, &[]));
    }

    #[test]
    fn fingerprint_detects_chmod_symlink_retarget_and_tracked_ignored_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let api = tmp.path().join("api");
        std::fs::create_dir_all(api.join("build")).unwrap();
        std::fs::write(api.join("run.sh"), "#!/bin/sh\necho hi\n").unwrap();
        std::fs::write(api.join("build/config.toml"), "mode = 1\n").unwrap();
        std::fs::write(api.join("build/untracked.o"), vec![0u8; 64]).unwrap();

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("target_a", api.join("link")).unwrap();
        }

        let tracked = vec!["build/config.toml".to_owned()];
        let fp_base = fingerprint_repo_tree(&api, &tracked);

        // 1. Untracked artifact in build/ must NOT alter fingerprint.
        std::fs::write(api.join("build/untracked.o"), vec![9u8; 128]).unwrap();
        assert_eq!(fp_base, fingerprint_repo_tree(&api, &tracked));

        // 2. Tracked file in build/ MUST alter fingerprint.
        std::fs::write(api.join("build/config.toml"), "mode = 2\n").unwrap();
        let fp_tracked_edit = fingerprint_repo_tree(&api, &tracked);
        assert_ne!(fp_base, fp_tracked_edit);

        // 3. Executable bit chmod MUST alter fingerprint on Unix.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mut perms =
                std::fs::metadata(api.join("run.sh")).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(api.join("run.sh"), perms).unwrap();
            let fp_chmod = fingerprint_repo_tree(&api, &tracked);
            assert_ne!(fp_tracked_edit, fp_chmod);

            // 4. Same-length symlink retarget (`target_a` -> `target_b`) MUST alter fingerprint.
            std::fs::remove_file(api.join("link")).unwrap();
            std::os::unix::fs::symlink("target_b", api.join("link")).unwrap();
            let fp_symlink = fingerprint_repo_tree(&api, &tracked);
            assert_ne!(fp_chmod, fp_symlink);
        }
    }
}
