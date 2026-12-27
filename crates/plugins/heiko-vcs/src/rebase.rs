//! Rebase a workspace onto an updated upstream. The workspace records
//! the last upstream revision so a rewrite cannot resurrect commits.

#![allow(
    clippy::disallowed_methods,
    reason = "runs only inside a job in spawn_blocking (ADR 0028)"
)]

use jj_lib::{
    backend::CommitId,
    commit::Commit,
    object_id::ObjectId as _,
    repo::Repo,
    rewrite::rebase_commit,
    transaction::Transaction,
};
use pollster::block_on;

use crate::{
    error::VcsError,
    graph::{self, ChangeResolution},
    heads::{self, Head},
    revsets::ConfigRevsets,
    session::{self, Immutable},
    vcs::Worker,
};

/// The result of updating one workspace, with changes newest first.
#[derive(Debug)]
pub struct Rebase {
    pub changes: Vec<crate::ChangeInfo>,
    pub conflicts: Vec<String>,
    pub head: String,
}

/// Keeps `head` moving forward after an update: when an update moved
/// it to upstream's commit (see [`heads::upstream`]) and the run's newest
/// commit (`wc`'s parent) does not have that commit, as trunk's after an
/// update while the main chat ran, the run's changes, up to `@`, move
/// onto it first, as a catch-up does (`move_onto`). Returns `@` after,
/// and the commit it moved onto, for [`MovedOnto::save`].
pub(crate) fn follow_head(
    tx: &mut Transaction,
    wc: &Commit,
    workspace: &jj_lib::ref_name::WorkspaceName,
    head: &Head,
    last: Option<&CommitId>,
    revsets: &ConfigRevsets,
) -> Result<(Commit, Option<CommitId>), VcsError> {
    let Some(target) = heads::upstream(tx.repo(), head) else {
        return Ok((wc.clone(), None));
    };
    let [newest] = wc.parent_ids() else {
        return Ok((wc.clone(), None));
    };
    if block_on(tx.repo().index().is_ancestor(&target, newest))? {
        return Ok((wc.clone(), None));
    }
    let immutable = Immutable::of(tx.repo(), revsets)?;
    rebase_run(tx, wc, workspace, &target, last, head, &immutable)?;
    tx.set_attribute(session::CAUGHT_UP_ATTRIBUTE.to_owned(), target.hex());
    let id = tx
        .repo()
        .view()
        .get_wc_commit_id(workspace)
        .cloned()
        .ok_or(VcsError::NoWorkingCopy)?;
    Ok((tx.repo().store().get_commit(&id)?, Some(target)))
}

/// Rebases `roots` onto `onto` inside `tx` and rebases their descendants,
/// skipping any root that already stands directly on `onto` alone.
fn rebase_roots_onto(
    tx: &mut Transaction,
    roots: Vec<Commit>,
    onto: &CommitId,
) -> Result<(), VcsError> {
    for root in roots {
        if root.parent_ids() == std::slice::from_ref(onto) {
            continue;
        }
        block_on(rebase_commit(tx.repo_mut(), root, vec![onto.clone()]))?;
    }
    block_on(tx.repo_mut().rebase_descendants())?;
    Ok(())
}

fn current(repo: &dyn Repo, commit: &Commit) -> Result<Commit, VcsError> {
    match graph::resolve_change(repo, commit.change_id())? {
        ChangeResolution::Single(id) => Ok(repo.store().get_commit(&id)?),
        ChangeResolution::Missing => Err(VcsError::MissingAfterRebase),
        ChangeResolution::Hidden | ChangeResolution::Divergent(_) => Err(
            VcsError::DivergentAfterRebase(commit.change_id().reverse_hex()),
        ),
    }
}

/// Moves this workspace's run, its changes up to `@`, onto `onto` (a
/// full commit id in hex), and points `head` at its newest commit
/// there, or clears it at the root commit.
///
/// The run's changes are what `@` has that neither `onto` nor the
/// commit it last moved onto has. That commit is upstream's, as trunk
/// was then, so upstream's commits under the run are never the run's,
/// even once upstream drops them (a reset, an amend, a force-push):
/// they stay dropped. The workspace records it in `.jj/heiko-moved-onto`
/// after each move, unless `onto` is one of the run's own commits.
pub(crate) fn move_onto(
    worker: &mut Worker,
    onto: &str,
    head: &Head,
) -> Result<Rebase, VcsError> {
    let onto = graph::commit_id(onto)?;
    let name = worker.workspace()?.workspace_name().to_owned();
    let record = MovedOnto::load(worker)?;
    let last = record.last().cloned();
    let revsets = worker.revsets()?;
    // Where the run went: past `onto` when an update moved the
    // head on meanwhile; recorded unless it is the run's own, before
    // the operation stands (see [`MovedOnto::save`]).
    let (_, moved) = session::mutate_host(worker, "move onto", |tx, wc| {
        let onto = past(tx, wc, &onto, head)?;
        if !is_own(tx.repo(), wc, last.as_ref(), &onto)? {
            record.save(Some(&onto))?;
            if let Head::Run(run) = head {
                heads::set_run_base(tx.base_repo(), run, &onto)?;
            }
        }
        tx.set_attribute(session::CAUGHT_UP_ATTRIBUTE.to_owned(), onto.hex());
        let immutable = Immutable::of(tx.repo(), &revsets)?;
        rebase_run(tx, wc, &name, &onto, last.as_ref(), head, &immutable)
    })?;
    Ok(moved)
}

/// Where a workspace keeps the commit it last moved onto, below `.jj`.
const MOVED_ONTO: &str = "heiko-moved-onto";

/// The commit a workspace last moved onto, upstream's: a catch-up and a
/// step that follows an update leave what is under it to upstream.
pub(crate) struct MovedOnto {
    path: std::path::PathBuf,
    last: Option<CommitId>,
}

impl MovedOnto {
    pub(crate) fn load(worker: &mut Worker) -> Result<Self, VcsError> {
        let path = worker
            .workspace()?
            .workspace_root()
            .join(".jj")
            .join(MOVED_ONTO);
        let last = std::fs::read_to_string(&path)
            .ok()
            .and_then(|hex| CommitId::try_from_hex(hex.trim()));
        Ok(Self { path, last })
    }

    pub(crate) fn last(&self) -> Option<&CommitId> {
        self.last.as_ref()
    }

    /// Records `onto`, when the run moves onto one. It is saved before
    /// the move's operation stands, as what it says (what is under
    /// `onto` is upstream's) holds whether the move does or not, and a
    /// crash between the two must not lose it. Written whole or not at
    /// all: a torn record would read as none.
    pub(crate) fn save(&self, onto: Option<&CommitId>) -> Result<(), VcsError> {
        let Some(onto) = onto else {
            return Ok(());
        };
        write_moved_onto(&self.path, onto)
    }
}

fn write_moved_onto(
    path: &std::path::Path,
    onto: &CommitId,
) -> Result<(), VcsError> {
    let fresh = path.with_extension("new");
    std::fs::write(&fresh, onto.hex())?;
    std::fs::rename(&fresh, path)?;
    Ok(())
}

/// Whether `onto` is one of the run's own commits: under `wc`, and not
/// under `last`, the commit the run last moved onto.
fn is_own(
    repo: &dyn Repo,
    wc: &Commit,
    last: Option<&CommitId>,
    onto: &CommitId,
) -> Result<bool, VcsError> {
    let index = repo.index();
    if !block_on(index.is_ancestor(onto, wc.id()))? {
        return Ok(false);
    }
    Ok(match last.filter(|last| known(repo, last)) {
        Some(last) => !block_on(index.is_ancestor(onto, last))?,
        None => true,
    })
}

/// Whether the repository has `id`: a recorded commit may be from
/// before the repository was made again.
fn known(repo: &dyn Repo, id: &CommitId) -> bool {
    repo.store().get_commit(id).is_ok()
        && block_on(repo.index().has_id(id)).unwrap_or(false)
}

/// Where `move_onto` goes: `onto`, unless an update moved `head` since
/// the caller read `onto` (see [`heads::upstream`]), to a commit that is
/// neither the run's own (an ancestor of `wc`'s parent) nor behind
/// `onto`. Moving onto `onto` would then point the head back, or aside,
/// and the run goes onto the head's commit instead.
fn past(
    tx: &Transaction,
    wc: &Commit,
    onto: &CommitId,
    head: &Head,
) -> Result<CommitId, VcsError> {
    let Some(target) = heads::upstream(tx.repo(), head) else {
        return Ok(onto.clone());
    };
    let index = tx.repo().index();
    let own = match wc.parent_ids() {
        [newest] => block_on(index.is_ancestor(&target, newest))?,
        _ => false,
    };
    if own || block_on(index.is_ancestor(&target, onto))? {
        return Ok(onto.clone());
    }
    Ok(target)
}

fn rebase_run(
    tx: &mut Transaction,
    wc: &Commit,
    workspace: &jj_lib::ref_name::WorkspaceName,
    onto: &CommitId,
    last: Option<&CommitId>,
    run_head: &Head,
    immutable: &Immutable,
) -> Result<Rebase, VcsError> {
    let mut bases = vec![onto.clone()];
    if let Some(last) = last.filter(|last| known(tx.repo(), last)) {
        bases.push(last.clone());
    }
    let moving = graph::commits_between(tx.repo(), &bases, wc.id())?;
    let roots = graph::roots_of_range(tx.repo(), &moving)?;
    if roots.len() > 1 {
        return Err(VcsError::NotOneStack);
    }
    rebase_roots_onto(tx, roots, onto)?;

    let wc_id = tx
        .repo()
        .view()
        .get_wc_commit_id(workspace)
        .cloned()
        .ok_or(VcsError::NoWorkingCopy)?;
    let new_wc = tx.repo().store().get_commit(&wc_id)?;
    let head = match new_wc.parent_ids() {
        [head] => tx.repo().store().get_commit(head)?,
        _ => return Err(VcsError::WorkingCopyMerge),
    };
    // A run with no commit of its own, moved onto the root commit (a
    // repository whose trunk branch upstream deleted), has no newest
    // commit to name: the head names none rather than the root.
    if head.id() == tx.repo().store().root_commit_id() {
        heads::clear(tx, run_head, workspace)?;
    } else {
        heads::point(tx, run_head, workspace, head.id())?;
    }
    let mut changes = Vec::new();
    for id in &moving {
        if id == wc.id() {
            continue;
        }
        let old = tx.repo().store().get_commit(id)?;
        let new = current(tx.repo(), &old)?;
        changes.push(crate::ops::change_info(
            tx.repo(),
            &new,
            &wc_id,
            immutable,
        )?);
    }
    // The run's own work in `@` can conflict too.
    let mut found = graph::conflict_paths(&head);
    for path in graph::conflict_paths(&new_wc) {
        if !found.contains(&path) {
            found.push(path);
        }
    }
    Ok(Rebase {
        changes,
        conflicts: found,
        head: head.id().hex(),
    })
}
