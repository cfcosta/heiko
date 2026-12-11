//! Shared jj-lib commit, change-id, revset-range, and conflict helpers
//! used across checkouts, run heads, landings, and workspace operations.

#![allow(
    clippy::disallowed_methods,
    reason = "runs only inside a job in spawn_blocking (ADR 0028)"
)]

use std::collections::HashSet;

use futures_util::StreamExt as _;
use jj_lib::{
    backend::{ChangeId, CommitId},
    commit::Commit,
    merged_tree::MergedTree,
    repo::Repo,
    revset::ResolvedRevsetExpression,
};
use pollster::block_on;

use crate::error::VcsError;

/// Parses a full commit id in hex.
pub(crate) fn commit_id(hex: &str) -> Result<CommitId, VcsError> {
    CommitId::try_from_hex(hex.trim())
        .ok_or_else(|| VcsError::NotCommitId(hex.to_owned()))
}

/// The commit a full hex id names in `repo`.
pub(crate) fn commit(repo: &dyn Repo, hex: &str) -> Result<Commit, VcsError> {
    let id = commit_id(hex)?;
    repo.store()
        .get_commit(&id)
        .map_err(|source| VcsError::MissingCommit {
            hex: hex.to_owned(),
            source,
        })
}

/// What visible commits a change id resolves to in a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ChangeResolution {
    /// The repository has no record of this change id.
    Missing,
    /// The change id is known, but none of its commits are visible.
    Hidden,
    /// Exactly one visible commit has this change id.
    Single(CommitId),
    /// Multiple visible commits share this change id.
    Divergent(Vec<CommitId>),
}

/// Resolves `change_id` to its visible commit(s) in `repo`.
pub(crate) fn resolve_change(
    repo: &dyn Repo,
    change_id: &ChangeId,
) -> Result<ChangeResolution, VcsError> {
    let Some(targets) = block_on(repo.resolve_change_id(change_id))? else {
        return Ok(ChangeResolution::Missing);
    };
    let mut visible: Vec<CommitId> = targets
        .visible_with_offsets()
        .map(|(_, id)| id.clone())
        .collect();
    Ok(match visible.len() {
        0 => ChangeResolution::Hidden,
        1 => {
            ChangeResolution::Single(visible.pop().expect("one visible commit"))
        }
        _ => ChangeResolution::Divergent(visible),
    })
}

/// Every visible commit id `change_id` names in `repo`.
pub(crate) fn visible_change_commits(
    repo: &dyn Repo,
    change_id: &ChangeId,
) -> Result<Vec<CommitId>, VcsError> {
    Ok(match resolve_change(repo, change_id)? {
        ChangeResolution::Missing | ChangeResolution::Hidden => Vec::new(),
        ChangeResolution::Single(id) => vec![id],
        ChangeResolution::Divergent(ids) => ids,
    })
}

/// Whether `commit` itself is currently visible under its change id.
pub(crate) fn is_visible(
    repo: &dyn Repo,
    commit: &Commit,
) -> Result<bool, VcsError> {
    Ok(visible_change_commits(repo, commit.change_id())?.contains(commit.id()))
}

/// Whether multiple visible commits share `change_id` in `repo`.
pub(crate) fn is_divergent(
    repo: &dyn Repo,
    change_id: &ChangeId,
) -> Result<bool, VcsError> {
    Ok(matches!(
        resolve_change(repo, change_id)?,
        ChangeResolution::Divergent(_)
    ))
}

/// The one visible commit `commit`'s change id names now: itself, or what
/// it was rewritten into; `None` when hidden, missing, or divergent.
pub(crate) fn unique_visible_commit(
    repo: &dyn Repo,
    commit: &Commit,
) -> Result<Option<Commit>, VcsError> {
    match resolve_change(repo, commit.change_id())? {
        ChangeResolution::Single(id) => Ok(Some(repo.store().get_commit(&id)?)),
        ChangeResolution::Missing
        | ChangeResolution::Hidden
        | ChangeResolution::Divergent(_) => Ok(None),
    }
}

/// Where `commit_id`'s change is now in `repo`: `commit_id` while it is
/// visible (even if divergent), else the one visible commit its change
/// names; `None` when hidden with no successor, divergent after rewrite,
/// or unknown to `repo`.
pub(crate) fn follow_commit(
    repo: &dyn Repo,
    commit_id: &CommitId,
) -> Result<Option<CommitId>, VcsError> {
    if !block_on(repo.index().has_id(commit_id))? {
        return Ok(None);
    }
    let Ok(commit) = repo.store().get_commit(commit_id) else {
        return Ok(None);
    };
    match resolve_change(repo, commit.change_id())? {
        ChangeResolution::Single(id) => Ok(Some(id)),
        ChangeResolution::Divergent(ids) if ids.contains(commit.id()) => {
            Ok(Some(commit.id().clone()))
        }
        ChangeResolution::Missing
        | ChangeResolution::Hidden
        | ChangeResolution::Divergent(_) => Ok(None),
    }
}

/// Evaluates `::head ~ ::bases` in `repo`, newest first (excluding the
/// root commit when `bases` is empty).
pub(crate) fn commits_between(
    repo: &dyn Repo,
    bases: &[CommitId],
    head: &CommitId,
) -> Result<Vec<CommitId>, VcsError> {
    let excluded = if bases.is_empty() {
        ResolvedRevsetExpression::root()
    } else {
        ResolvedRevsetExpression::commits(bases.to_vec()).ancestors()
    };
    let revset = ResolvedRevsetExpression::commit(head.clone())
        .ancestors()
        .minus(&excluded)
        .evaluate(repo)?;
    Ok(block_on(revset.stream().collect::<Vec<_>>())
        .into_iter()
        .collect::<Result<_, _>>()?)
}

/// The root commits of `range` (a newest-first slice from
/// [`commits_between`]), oldest first: the commits in `range` none of
/// whose parents are in `range`.
pub(crate) fn roots_of_range(
    repo: &dyn Repo,
    range: &[CommitId],
) -> Result<Vec<Commit>, VcsError> {
    let set: HashSet<&CommitId> = range.iter().collect();
    let mut roots = Vec::new();
    for id in range.iter().rev() {
        let commit = repo.store().get_commit(id)?;
        if commit
            .parent_ids()
            .iter()
            .all(|parent| !set.contains(parent))
        {
            roots.push(commit);
        }
    }
    Ok(roots)
}

/// The paths `tree` holds in conflict, in path order.
pub(crate) fn tree_conflict_paths(tree: &MergedTree) -> Vec<String> {
    block_on(
        tree.conflicts()
            .map(|(path, _)| path.as_internal_file_string().to_owned())
            .collect(),
    )
}

/// The paths `commit` holds in conflict, in path order.
pub(crate) fn conflict_paths(commit: &Commit) -> Vec<String> {
    tree_conflict_paths(&commit.tree())
}
