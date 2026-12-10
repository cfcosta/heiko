//! Landing a child run on its parent (ADR 0009): the child's changes,
//! from where it started up to its head, are rebased onto the parent's
//! newest commit, keeping their change ids, and the parent's working
//! copy, with whatever it holds, moves on top (ADR 0014). It runs in the
//! parent's workspace, so the parent's files follow in the same
//! operation.
//!
//! Catching up with trunk moves the other way: a run's own changes go
//! onto trunk's head ([`move_onto`]), in the run's workspace, as the
//! main chat does when an update moved trunk without it.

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
    Landing,
    error::VcsError,
    graph::{self, ChangeResolution},
    heads::{self, Head},
    revsets::ConfigRevsets,
    session::{self, Immutable},
    vcs::Worker,
};

/// Lands the child whose newest commit is `child_head` (a full commit
/// id in hex) on this workspace's run, and points `head`, the
/// parent's, at the new head. With `confirm` off, nothing changes: the
/// result says what landing would do, conflicts included.
pub(crate) fn land(
    worker: &mut Worker,
    child_head: &str,
    head: &Head,
    confirm: bool,
) -> Result<Landing, VcsError> {
    let child_head = graph::commit_id(child_head)?;
    let name = worker.workspace()?.workspace_name().to_owned();
    let record = MovedOnto::load(worker)?;
    let revsets = worker.revsets()?;
    if confirm {
        let repo_path = worker.workspace()?.repo_path().to_owned();
        let (_, landing) = session::mutate_host(worker, "land", |tx, wc| {
            let (landing, onto) = follow_and_restack(
                tx,
                wc,
                &name,
                &child_head,
                head,
                &record,
                &revsets,
            )?;
            // Before the operation stands: see [`MovedOnto::save`].
            record.save(onto.as_ref())?;
            let landed: Vec<&str> = landing
                .changes
                .iter()
                .map(|change| change.change_id.as_str())
                .collect();
            tx.set_attribute(
                session::LANDED_ATTRIBUTE.to_owned(),
                landed.join(" "),
            );
            let record = serde_json::json!({
                "child_head": child_head.hex(),
                "landing": &landing,
            });
            tx.set_attribute(
                session::LANDING_ATTRIBUTE.to_owned(),
                record.to_string(),
            );
            Ok(landing)
        })?;
        // Persist a durable recovery receipt under the repository lock so
        // `CheckoutRepo::landed` remains authoritative across arbitrarily
        // many unrelated operations and merged concurrent op histories.
        let _lock = crate::lock::lock_repo(&repo_path)?;
        write_landing_receipt(&repo_path, &child_head, &landing)?;
        return Ok(landing);
    }
    // A preview: the same rewrite in a transaction that is dropped.
    let snapshot = session::snapshot(worker)?;
    let mut tx = snapshot.repo.start_transaction();
    let (landing, _) = follow_and_restack(
        &mut tx,
        &snapshot.wc,
        &name,
        &child_head,
        head,
        &record,
        &revsets,
    )?;
    Ok(landing)
}

/// The landing, in the transaction `tx` started for it: the parent
/// follows its head ([`follow_head`]), then the child restacks
/// onto it. Returns the landing, and the commit the follow moved onto.
///
/// `child_head` is checked against the repository as the landing found
/// it: one rewritten or abandoned before then is stale, and refused. The
/// follow can rewrite it after: a child stands on the parent's commits,
/// and an update between the caller's read of the head and this landing
/// moves them onto upstream's commit, the child's with them. The head
/// lands where the follow put it, as it would had the update come first.
fn follow_and_restack(
    tx: &mut Transaction,
    wc: &Commit,
    workspace: &jj_lib::ref_name::WorkspaceName,
    child_head: &CommitId,
    head: &Head,
    record: &MovedOnto,
    revsets: &ConfigRevsets,
) -> Result<(Landing, Option<CommitId>), VcsError> {
    // A head the caller read before something rewrote it, as the main
    // chat's catch-up restacks the chats on its commits: landing it
    // would bring the old copies back beside the new ones.
    let child = tx.repo().store().get_commit(child_head)?;
    if !graph::is_visible(tx.repo(), &child)? {
        return Err(VcsError::HiddenHead(child_head.hex()));
    }
    let (wc, onto) =
        follow_head(tx, wc, workspace, head, record.last(), revsets)?;
    let child = match onto {
        Some(_) => current(tx.repo(), &child)?,
        None => child,
    };
    let immutable = Immutable::of(tx.repo(), revsets)?;
    let landing = restack(tx, &wc, workspace, child.id(), head, &immutable)?;
    Ok((landing, onto))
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
pub(crate) fn rebase_roots_onto(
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

fn restack(
    tx: &mut Transaction,
    wc: &Commit,
    workspace: &jj_lib::ref_name::WorkspaceName,
    child_head: &CommitId,
    into: &Head,
    immutable: &Immutable,
) -> Result<Landing, VcsError> {
    // The parent's uncommitted work stays in its working copy, which
    // moves onto the landed changes; so does a working copy that only
    // has a description, which a fresh checkout would leave behind as a
    // stray head of its own.
    let dirty = !block_on(wc.is_empty(tx.repo().index()))?
        || !wc.description().is_empty();
    let head = match wc.parent_ids() {
        [head] => head.clone(),
        _ => return Err(VcsError::ParentMerge),
    };

    // The child's changes: what its head has that the parent's lacks.
    let moving = graph::commits_between(
        tx.repo(),
        std::slice::from_ref(&head),
        child_head,
    )?;
    if moving.is_empty() {
        let head_commit = tx.repo().store().get_commit(&head)?;
        return Ok(Landing {
            changes: Vec::new(),
            conflicts: graph::conflict_paths(&head_commit),
            head: head.hex(),
        });
    }

    // Rebase the child's roots (the changes whose parents are not the
    // child's) onto the parent's head; their descendants follow.
    let roots = graph::roots_of_range(tx.repo(), &moving)?;
    if roots.len() > 1 {
        return Err(VcsError::NotOneStack);
    }
    rebase_roots_onto(tx, roots, &head)?;

    // The child's head, where it is now: its change id names it.
    let old_head = tx.repo().store().get_commit(child_head)?;
    let new_head = current(tx.repo(), &old_head)?;
    if dirty {
        let wc = current(tx.repo(), wc)?;
        rebase_roots_onto(tx, vec![wc], new_head.id())?;
    } else {
        block_on(tx.repo_mut().check_out(workspace.to_owned(), &new_head))?;
    }
    heads::point(tx, into, workspace, new_head.id())?;

    let wc_id = tx
        .repo()
        .view()
        .get_wc_commit_id(workspace)
        .cloned()
        .ok_or(VcsError::NoWorkingCopy)?;
    let mut changes = Vec::new();
    for id in &moving {
        let old = tx.repo().store().get_commit(id)?;
        let new = current(tx.repo(), &old)?;
        changes.push(crate::ops::change_info(
            tx.repo(),
            &new,
            &wc_id,
            immutable,
        )?);
    }
    Ok(Landing {
        changes,
        conflicts: graph::conflict_paths(&new_head),
        head: new_head.id().hex(),
    })
}

/// The visible commit `commit`'s change names now.
fn current(repo: &dyn Repo, commit: &Commit) -> Result<Commit, VcsError> {
    match graph::resolve_change(repo, commit.change_id())? {
        ChangeResolution::Single(id) => Ok(repo.store().get_commit(&id)?),
        ChangeResolution::Missing => Err(VcsError::LandedMissing),
        ChangeResolution::Hidden | ChangeResolution::Divergent(_) => Err(
            VcsError::DivergentAfterLanding(commit.change_id().reverse_hex()),
        ),
    }
}

/// Moves this workspace's run, its changes up to `@`, onto `onto` (a
/// full commit id in hex), and points `head` at its newest commit
/// there, or clears it when that is the root commit. With `confirm`
/// off, nothing changes.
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
    confirm: bool,
) -> Result<Landing, VcsError> {
    let onto = graph::commit_id(onto)?;
    let name = worker.workspace()?.workspace_name().to_owned();
    let record = MovedOnto::load(worker)?;
    let last = record.last().cloned();
    let revsets = worker.revsets()?;
    if confirm {
        // Where the run went: past `onto` when an update moved the
        // head on meanwhile; recorded unless it is the run's own, before
        // the operation stands (see [`MovedOnto::save`]).
        let (_, moved) =
            session::mutate_host(worker, "move onto", |tx, wc| {
                let onto = past(tx, wc, &onto, head)?;
                if !is_own(tx.repo(), wc, last.as_ref(), &onto)? {
                    record.save(Some(&onto))?;
                    if let Head::Run(run) = head {
                        heads::set_run_base(tx.base_repo(), run, &onto)?;
                    }
                }
                tx.set_attribute(
                    session::CAUGHT_UP_ATTRIBUTE.to_owned(),
                    onto.hex(),
                );
                let immutable = Immutable::of(tx.repo(), &revsets)?;
                rebase_run(
                    tx,
                    wc,
                    &name,
                    &onto,
                    last.as_ref(),
                    head,
                    &immutable,
                )
            })?;
        return Ok(moved);
    }
    let snapshot = session::snapshot(worker)?;
    let mut tx = snapshot.repo.start_transaction();
    let onto = past(&tx, &snapshot.wc, &onto, head)?;
    let immutable = Immutable::of(tx.repo(), &revsets)?;
    rebase_run(
        &mut tx,
        &snapshot.wc,
        &name,
        &onto,
        last.as_ref(),
        head,
        &immutable,
    )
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

/// Atomically records `onto` in `<workspace_root>/.jj/heiko-moved-onto`.
pub(crate) fn save_moved_onto_at(
    workspace_root: &std::path::Path,
    onto: &CommitId,
) -> Result<(), VcsError> {
    write_moved_onto(&workspace_root.join(".jj").join(MOVED_ONTO), onto)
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
) -> Result<Landing, VcsError> {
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
        _ => return Err(VcsError::ParentMerge),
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
    Ok(Landing {
        changes,
        conflicts: found,
        head: head.id().hex(),
    })
}

/// Path of the durable landing recovery receipt for `child_head` under
/// `<repo_path>/heiko/landings/<child_head>.json`.
pub(crate) fn landing_receipt_path(
    repo_path: &std::path::Path,
    child_head: &str,
) -> Result<std::path::PathBuf, VcsError> {
    let id = graph::commit_id(child_head)?;
    Ok(repo_path
        .join("heiko")
        .join("landings")
        .join(format!("{}.json", id.hex())))
}

/// Atomically writes the durable landing receipt for `child_head`.
/// Caller holds the repository lock.
pub(crate) fn write_landing_receipt(
    repo_path: &std::path::Path,
    child_head: &CommitId,
    landing: &Landing,
) -> Result<(), VcsError> {
    let dir = repo_path.join("heiko").join("landings");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{}.json", child_head.hex()));
    let fresh = dir.join(format!("{}.json.new", child_head.hex()));
    let bytes = serde_json::to_vec(landing).map_err(std::io::Error::other)?;
    std::fs::write(&fresh, bytes)?;
    std::fs::rename(&fresh, &path)?;
    Ok(())
}

/// Reads the durable landing receipt for `child_head` if present and valid.
pub(crate) fn read_landing_receipt(
    repo_path: &std::path::Path,
    child_head: &str,
) -> Result<Option<Landing>, VcsError> {
    let path = landing_receipt_path(repo_path, child_head)?;
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(err) => return Err(err.into()),
    };
    Ok(serde_json::from_slice::<Landing>(&bytes).ok())
}

/// Removes the durable landing receipt for `child_head` if present.
/// Caller holds the repository lock.
pub(crate) fn clear_landing_receipt(
    repo_path: &std::path::Path,
    child_head: &str,
) -> Result<(), VcsError> {
    let path = landing_receipt_path(repo_path, child_head)?;
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}
