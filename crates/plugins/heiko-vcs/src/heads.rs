//! Where a run's newest commit is kept: its [`Head`]
//! (`docs/reference/vcs.md`, "Run heads").
//!
//! A run's commits move a head as they are made, landed, caught up and
//! undone, and the host reads it back to land the run, open a pull
//! request from it, keep or drop a sub-agent's work, and sweep what a
//! closed run left. A run's own head is [`Head::Run`]; a main chat,
//! which commits on trunk, moves the branch [`Head::Branch`]. Every
//! reader and writer goes through this module, so nothing else knows
//! how a head is stored.
//!
//! A branch's head is its local jj bookmark. A run's is not a bookmark
//! (ADR 0043): jj-cli exports every local bookmark to `refs/heads/` in a
//! colocated repository, so in a repository of the person's own a run's
//! bookmark would become one of their branches. It is this:
//!
//! - **While the run's workspace exists, its head is that workspace's
//!   `@-`.** Every [`point`] names that commit (a commit, a turn's end,
//!   a landing on the run, a catch-up), so jj already moves it with each
//!   rewrite, and [`point`] for a run only records which workspace is
//!   the run's: a file in the workspace's `.jj`, [`CLAIM`], naming the
//!   run, which goes with the workspace's directory.
//! - **heiko writes the Git ref `refs/heiko/runs/<run id>` with gix after
//!   each operation** ([`settle`], from `colocate::commit`, under the
//!   repository's locks), at that `@-`. `git branch` and `git push --all`
//!   never see it, and jj's import leaves `refs/heiko/` alone, so it never
//!   becomes a bookmark. A crash between the operation and the ref
//!   leaves the ref behind, which the rule above corrects while the
//!   workspace exists, and the next operation writes again.
//! - **Once the workspace is gone** (a sub-agent whose work is kept,
//!   ADR 0042), the ref is the head: `forget_workspace` writes it first.
//!   Other runs' rewrites can move its commit (a main chat's catch-up
//!   restacks the chats on its commits), so a read follows the commit's
//!   change id to its visible commit, as [`CheckoutRepo::current`] does
//!   for links, and [`settle`] moves the ref there. A ref whose commit
//!   is hidden with no visible successor, abandoned, or missing names
//!   no head: the run's work was dropped, and nothing brings it back.
//! - **`vcs_undo` keeps working.** It merges the view back, which moves
//!   the workspace's `@` back, and with it `@-`: the head follows with
//!   no write of its own, and the ref is rewritten after the operation
//!   like any other.
//! - **A run's head has no upstream** ([`upstream`]): `refs/heiko` is never
//!   fetched.
//!
//! Checkouts from before kept runs' heads as `heiko/<run id>` bookmarks;
//! [`CheckoutRepo::move_run_heads`] moves them to their refs as the
//! checkout opens.

#![allow(
    clippy::disallowed_methods,
    reason = "runs only inside a job in spawn_blocking (ADR 0028)"
)]

use std::{
    collections::BTreeMap,
    fmt,
    path::{Path, PathBuf},
};

use gix::refs::{
    FullName,
    Target,
    transaction::{Change, LogChange, PreviousValue, RefEdit, RefLog},
};
use heiko_agent::tool::RunId;
use jj_lib::{
    backend::CommitId,
    git::{REMOTE_NAME_FOR_LOCAL_GIT_REPO, get_git_backend},
    object_id::ObjectId as _,
    op_store::RefTarget,
    ref_name::{
        RefName,
        RefNameBuf,
        RemoteName,
        WorkspaceName,
        WorkspaceNameBuf,
    },
    repo::{ReadonlyRepo, Repo},
    transaction::Transaction,
};

use crate::{CheckoutRepo, error::VcsError};

/// Where runs' heads live in the Git store, and what the names
/// [`CheckoutRepo::run_heads`] lists start with.
pub const RUN_HEAD_PREFIX: &str = "refs/heiko/runs/";

/// Where runs' recorded upstream base commits live in the Git store.
/// Kept distinct from [`RUN_HEAD_PREFIX`] so [`Head::run_of`] and
/// [`CheckoutRepo::run_heads`] never treat a base ref as a run head.
pub const RUN_BASE_PREFIX: &str = "refs/heiko/bases/";

/// The file in a workspace's `.jj` that names the run whose head the
/// workspace's `@-` is.
pub(crate) const CLAIM: &str = "heiko-run";

/// The file in a workspace's `.jj` recording the upstream base commit
/// the workspace started on, so [`settle`] can persist
/// `refs/heiko/bases/<run>` as soon as the workspace is claimed by a run.
pub(crate) const BASE_CLAIM: &str = "heiko-base";

/// What runs' heads were named when they were bookmarks, before
/// [`CheckoutRepo::move_run_heads`].
const OLD_PREFIX: &str = "heiko/";

/// A change advances its own head. The main chat advances a branch.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Head {
    /// A run's own: its newest commit.
    Run(RunId),
    /// A branch, by name: trunk's, which a main chat commits on.
    Branch(String),
}

impl Head {
    /// The run whose head goes by `name`, as [`CheckoutRepo::run_heads`]
    /// lists it.
    pub fn run_of(name: &str) -> Option<&str> {
        name.strip_prefix(RUN_HEAD_PREFIX)
    }
}

/// The name the head goes by: what [`CheckoutRepo::run_heads`] lists, and
/// what the operation log says.
impl fmt::Display for Head {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Run(run) => write!(f, "{RUN_HEAD_PREFIX}{}", run.0),
            Self::Branch(name) => f.write_str(name),
        }
    }
}

impl From<&str> for Head {
    fn from(name: &str) -> Self {
        Self::Branch(name.to_owned())
    }
}

impl From<String> for Head {
    fn from(name: String) -> Self {
        Self::Branch(name)
    }
}

impl From<&String> for Head {
    fn from(name: &String) -> Self {
        Self::Branch(name.clone())
    }
}

impl From<&Head> for Head {
    fn from(head: &Head) -> Self {
        head.clone()
    }
}

/// The name of `run`'s head, as [`CheckoutRepo::run_heads`] lists it:
/// its ref's.
pub fn run_head_name(run: &RunId) -> String {
    Head::Run(run.clone()).to_string()
}

/// `run`'s ref, refused when its id cannot be part of one.
fn ref_name(run: &str) -> Result<FullName, VcsError> {
    FullName::try_from(format!("{RUN_HEAD_PREFIX}{run}"))
        .map_err(|_| VcsError::RunHeadName(run.to_owned()))
}

/// `run`'s upstream base ref, refused when its id cannot be part of one.
fn base_ref_name(run: &str) -> Result<FullName, VcsError> {
    FullName::try_from(format!("{RUN_BASE_PREFIX}{run}"))
        .map_err(|_| VcsError::RunHeadName(run.to_owned()))
}

/// The commit branch `name`'s bookmark names in `repo`, if it names
/// one: none when it has no commit, or conflicting ones.
fn bookmark_target(repo: &dyn Repo, name: &str) -> Option<CommitId> {
    repo.view()
        .get_local_bookmark(RefName::new(name))
        .as_normal()
        .cloned()
}

/// Points `head` at `commit`, the newest commit of the run working in
/// `workspace`: its working copy's parent. Returns whether the view
/// moved: false when the branch named `commit` already, and for a run's
/// head, which is that parent already and only records that `workspace`
/// is the run's.
pub(crate) fn point(
    tx: &mut Transaction,
    head: &Head,
    workspace: &WorkspaceName,
    commit: &CommitId,
) -> Result<bool, VcsError> {
    match head {
        Head::Run(run) => {
            claim(tx.base_repo(), workspace, &run.0)?;
            Ok(false)
        }
        Head::Branch(name) => {
            if bookmark_target(tx.repo(), name).as_ref() == Some(commit) {
                return Ok(false);
            }
            tx.repo_mut().set_local_bookmark_target(
                RefName::new(name),
                RefTarget::normal(commit.clone()),
            );
            Ok(true)
        }
    }
}

/// Leaves `head` naming no commit: a run in `workspace` moved onto the
/// root commit has no newest commit of its own. A run's head names none
/// while its workspace's `@-` is the root commit.
pub(crate) fn clear(
    tx: &mut Transaction,
    head: &Head,
    workspace: &WorkspaceName,
) -> Result<(), VcsError> {
    match head {
        Head::Run(run) => claim(tx.base_repo(), workspace, &run.0),
        Head::Branch(name) => {
            tx.repo_mut().set_local_bookmark_target(
                RefName::new(name),
                RefTarget::absent(),
            );
            Ok(())
        }
    }
}

/// `head`'s commit when an update put it there: the source's branch of
/// that name, as `<head>@origin` names it. Only an update moves a head
/// to upstream's commit; a run's own head has no such branch, and a
/// branch a run moved names the run's own commit.
pub(crate) fn upstream(repo: &dyn Repo, head: &Head) -> Option<CommitId> {
    let Head::Branch(branch) = head else {
        return None;
    };
    let name = RefName::new(branch);
    let view = repo.view();
    let local = view.get_local_bookmark(name).as_normal()?;
    let remote = view
        .get_remote_bookmark(
            name.to_remote_symbol(RemoteName::new(crate::checkout::REMOTE)),
        )
        .target
        .as_normal()?;
    (local == remote).then(|| local.clone())
}

/// Where workspace `name`'s files are, as the workspace store has it.
fn workspace_root(
    repo: &ReadonlyRepo,
    name: &WorkspaceName,
) -> Result<Option<PathBuf>, VcsError> {
    Ok(repo.loader().workspace_store().get_workspace_path(name)?)
}

/// The run whose head workspace `name`'s `@-` is, if one is.
fn claimant(
    repo: &ReadonlyRepo,
    name: &WorkspaceName,
) -> Result<Option<String>, VcsError> {
    let Some(root) = workspace_root(repo, name)? else {
        return Ok(None);
    };
    match std::fs::read_to_string(root.join(".jj").join(CLAIM)) {
        Ok(run) => Ok(Some(run)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Records that `run`'s head is workspace `name`'s `@-`, and no other
/// workspace's. Writes only what changed: once the run's first turn
/// ended, nothing.
fn claim(
    repo: &ReadonlyRepo,
    name: &WorkspaceName,
    run: &str,
) -> Result<(), VcsError> {
    ref_name(run)?;
    if claimant(repo, name)?.as_deref() == Some(run) {
        return Ok(());
    }
    let Some(root) = workspace_root(repo, name)? else {
        return Err(VcsError::NoWorkingCopy);
    };
    for other in repo.view().wc_commit_ids().keys() {
        if &**other != name
            && claimant(repo, other)?.as_deref() == Some(run)
            && let Some(other) = workspace_root(repo, other)?
        {
            std::fs::remove_file(other.join(".jj").join(CLAIM))?;
        }
    }
    let path = root.join(".jj").join(CLAIM);
    let written = path.with_extension("new");
    std::fs::write(&written, run)?;
    std::fs::rename(&written, &path)?;
    Ok(())
}

/// The newest commit of the run whose working copy is `wc`: its parent,
/// unless that is the root commit.
fn newest(
    repo: &dyn Repo,
    wc: &CommitId,
) -> Result<Option<CommitId>, VcsError> {
    let wc = repo.store().get_commit(wc)?;
    Ok(wc
        .parent_ids()
        .first()
        .filter(|parent| *parent != repo.store().root_commit_id())
        .cloned())
}

/// The Git store of `repo`, if it has one.
fn git_store(repo: &ReadonlyRepo) -> Result<Option<gix::Repository>, VcsError> {
    let Ok(backend) = get_git_backend(repo.store()) else {
        return Ok(None);
    };
    crate::clone::open(backend.git_repo_path())
        .map(Some)
        .map_err(|error| VcsError::RunHeads(error.to_string()))
}

/// The runs' refs in `git`, by run id, at their commits.
fn run_refs(
    git: &gix::Repository,
) -> Result<BTreeMap<String, CommitId>, VcsError> {
    let error =
        |error: &dyn fmt::Display| VcsError::RunHeads(error.to_string());
    let mut refs = BTreeMap::new();
    let references = git.references().map_err(|e| error(&e))?;
    for reference in references
        .prefixed(RUN_HEAD_PREFIX)
        .map_err(|e| error(&e))?
    {
        let reference = reference.map_err(|e| error(&e))?;
        let Some(id) = reference.target().try_id().map(ToOwned::to_owned)
        else {
            continue;
        };
        let name = reference.name().as_bstr().to_string();
        if let Some(run) = Head::run_of(&name) {
            refs.insert(run.to_owned(), CommitId::from_bytes(id.as_bytes()));
        }
    }
    Ok(refs)
}

fn remove_file_if_present(path: &Path) -> Result<(), VcsError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}

/// Finds the workspace claiming `run` in `repo`, if one exists.
pub(crate) fn claimed_workspace_of_run(
    repo: &ReadonlyRepo,
    run: &str,
) -> Result<Option<(WorkspaceNameBuf, PathBuf)>, VcsError> {
    for name in repo.view().wc_commit_ids().keys() {
        if claimant(repo, name)?.as_deref() == Some(run)
            && let Some(root) = workspace_root(repo, name)?
        {
            return Ok(Some((name.clone(), root)));
        }
    }
    Ok(None)
}

fn named_ref_edit(name: FullName, commit: Option<&CommitId>) -> RefEdit {
    let change = match commit {
        Some(commit) => Change::Update {
            log: LogChange::default(),
            expected: PreviousValue::Any,
            new: Target::Object(gix::ObjectId::from_bytes_or_panic(
                commit.as_bytes(),
            )),
        },
        None => Change::Delete {
            expected: PreviousValue::Any,
            log: RefLog::AndReference,
        },
    };
    RefEdit {
        change,
        name,
        deref: false,
    }
}

/// The runs' recorded upstream base refs in `git`, by run id.
fn run_base_refs(
    git: &gix::Repository,
) -> Result<BTreeMap<String, CommitId>, VcsError> {
    let error =
        |error: &dyn fmt::Display| VcsError::RunHeads(error.to_string());
    let mut refs = BTreeMap::new();
    let references = git.references().map_err(|e| error(&e))?;
    for reference in references
        .prefixed(RUN_BASE_PREFIX)
        .map_err(|e| error(&e))?
    {
        let reference = reference.map_err(|e| error(&e))?;
        let Some(id) = reference.target().try_id().map(ToOwned::to_owned)
        else {
            continue;
        };
        let name = reference.name().as_bstr().to_string();
        if let Some(run) = name.strip_prefix(RUN_BASE_PREFIX) {
            refs.insert(run.to_owned(), CommitId::from_bytes(id.as_bytes()));
        }
    }
    Ok(refs)
}

/// Atomically records `base` in `<dir>/.jj/heiko-base` when `base` is not
/// the synthetic root commit.
pub(crate) fn record_workspace_base(
    dir: &Path,
    base: &CommitId,
) -> Result<(), VcsError> {
    let path = dir.join(".jj").join(BASE_CLAIM);
    let written = path.with_extension("new");
    std::fs::write(&written, base.hex())?;
    std::fs::rename(&written, &path)?;
    Ok(())
}

/// Reads `<dir>/.jj/heiko-base` if present and valid hex.
pub(crate) fn read_workspace_base(
    dir: &Path,
) -> Result<Option<CommitId>, VcsError> {
    let path = dir.join(".jj").join(BASE_CLAIM);
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(CommitId::try_from_hex(text.trim())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

/// The edit that leaves `run`'s ref at `commit`, or deletes it.
fn ref_edit(run: &str, commit: Option<&CommitId>) -> Result<RefEdit, VcsError> {
    Ok(named_ref_edit(ref_name(run)?, commit))
}

/// The edit that leaves `run`'s base ref at `commit`, or deletes it.
fn base_ref_edit(
    run: &str,
    commit: Option<&CommitId>,
) -> Result<RefEdit, VcsError> {
    Ok(named_ref_edit(base_ref_name(run)?, commit))
}

fn edit_refs(
    git: &gix::Repository,
    edits: Vec<RefEdit>,
) -> Result<(), VcsError> {
    if edits.is_empty() {
        return Ok(());
    }
    git.edit_references(edits)
        .map_err(|error| VcsError::RunHeads(error.to_string()))?;
    Ok(())
}

/// Records `refs/heiko/bases/<run>` at `commit` (or deletes it when
/// `commit` is the synthetic root commit, which Git cannot store as a
/// ref). The caller holds the repository and Git locks.
pub(crate) fn set_run_base(
    repo: &ReadonlyRepo,
    run: &RunId,
    commit: &CommitId,
) -> Result<(), VcsError> {
    let Some(git) = git_store(repo)? else {
        return Ok(());
    };
    let target = (commit != repo.store().root_commit_id()).then_some(commit);
    if target.is_none() && !run_base_refs(&git)?.contains_key(&*run.0) {
        return Ok(());
    }
    edit_refs(&git, vec![base_ref_edit(&run.0, target)?])
}

/// Records `refs/heiko/bases/<run>` at `commit` only if `run` does not
/// already have a recorded base. The caller holds the repository and Git
/// locks.
pub(crate) fn set_run_base_if_absent(
    repo: &ReadonlyRepo,
    run: &RunId,
    commit: &CommitId,
) -> Result<(), VcsError> {
    if commit == repo.store().root_commit_id() {
        return Ok(());
    }
    let Some(git) = git_store(repo)? else {
        return Ok(());
    };
    if run_base_refs(&git)?.contains_key(&*run.0) {
        return Ok(());
    }
    edit_refs(&git, vec![base_ref_edit(&run.0, Some(commit))?])
}

fn known_commit(repo: &ReadonlyRepo, id: &CommitId) -> bool {
    id != repo.store().root_commit_id()
        && repo.store().get_commit(id).is_ok()
        && pollster::block_on(repo.index().has_id(id)).unwrap_or(false)
}

/// `run`'s recorded upstream base commit in `repo`, if any and still
/// present in the store/index. Intentionally does NOT follow change-id
/// rewrites: when upstream amends or rewinds a commit `B`, `B` itself
/// remains in the run's ancestry and is the exact boundary to exclude.
pub(crate) fn run_base_id(
    repo: &ReadonlyRepo,
    run: &str,
) -> Result<Option<CommitId>, VcsError> {
    if let Some(git) = git_store(repo)?
        && let Some(id) = run_base_refs(&git)?.get(run)
        && known_commit(repo, id)
    {
        return Ok(Some(id.clone()));
    }
    if let Some((_, root)) = claimed_workspace_of_run(repo, run)?
        && let Some(id) = read_workspace_base(&root)?
        && known_commit(repo, &id)
    {
        return Ok(Some(id));
    }
    Ok(None)
}

/// Recorded upstream base commits of every run whose current head equals
/// `target`. Used by [`CheckoutRepo::stack`] when only a commit id is
/// passed without an explicit [`RunId`].
pub(crate) fn run_bases_for_commit(
    repo: &ReadonlyRepo,
    target: &CommitId,
) -> Result<Vec<CommitId>, VcsError> {
    let mut bases = Vec::new();
    let mut seen_runs = std::collections::HashSet::new();
    let git = git_store(repo)?;
    let base_refs = match &git {
        Some(git) => run_base_refs(git)?,
        None => BTreeMap::new(),
    };
    for (name, wc) in repo.view().wc_commit_ids() {
        let Some(run) = claimant(repo, name)? else {
            continue;
        };
        seen_runs.insert(run.clone());
        if newest(repo, wc)?.as_ref() != Some(target) {
            continue;
        }
        let base = base_refs.get(&run).cloned().or_else(|| {
            workspace_root(repo, name)
                .ok()
                .flatten()
                .and_then(|root| read_workspace_base(&root).ok().flatten())
        });
        if let Some(id) = base
            && known_commit(repo, &id)
            && !bases.contains(&id)
        {
            bases.push(id);
        }
    }
    if let Some(git) = &git {
        for (run, commit) in run_refs(git)? {
            if seen_runs.contains(&run) {
                continue;
            }
            if crate::graph::follow_commit(repo, &commit)?.as_ref()
                != Some(target)
            {
                continue;
            }
            if let Some(id) = base_refs.get(&run)
                && known_commit(repo, id)
                && !bases.contains(id)
            {
                bases.push(id.clone());
            }
        }
    }
    Ok(bases)
}

/// Each claimed run's head in `repo`, by run id: the `@-` of the
/// workspace that claims it.
fn claimed_heads(
    repo: &ReadonlyRepo,
) -> Result<BTreeMap<String, Option<CommitId>>, VcsError> {
    let mut heads = BTreeMap::new();
    for (name, wc) in repo.view().wc_commit_ids() {
        if let Some(run) = claimant(repo, name)? {
            heads.insert(run, newest(repo, wc)?);
        }
    }
    Ok(heads)
}

/// Advance claimed heads to their last commit. Unclaimed refs still
/// follow rewrites when visible. The caller holds the repository locks.
pub(crate) fn settle(repo: &ReadonlyRepo) -> Result<(), VcsError> {
    let Some(git) = git_store(repo)? else {
        return Ok(());
    };
    let refs = run_refs(&git)?;
    let base_refs = run_base_refs(&git)?;
    let claimed = claimed_heads(repo)?;
    let mut edits = Vec::new();
    for (run, head) in &claimed {
        if refs.get(run) != head.as_ref() {
            edits.push(ref_edit(run, head.as_ref())?);
        }
        if !base_refs.contains_key(run)
            && let Some((_, root)) = claimed_workspace_of_run(repo, run)?
            && let Some(base) = read_workspace_base(&root)?
            && known_commit(repo, &base)
        {
            edits.push(base_ref_edit(run, Some(&base))?);
        }
    }
    for (run, commit) in &refs {
        if claimed.contains_key(run) {
            continue;
        }
        if let Some(now) = crate::graph::follow_commit(repo, commit)?
            && &now != commit
        {
            edits.push(ref_edit(run, Some(&now))?);
        }
    }

    edit_refs(&git, edits)
}

/// `run`'s head in `repo`: its workspace's `@-` while it has one, else
/// its ref, followed to where its change is now.
pub(crate) fn run_head_id(
    repo: &ReadonlyRepo,
    run: &str,
) -> Result<Option<CommitId>, VcsError> {
    for (name, wc) in repo.view().wc_commit_ids() {
        if claimant(repo, name)?.as_deref() == Some(run) {
            return newest(repo, wc);
        }
    }
    let Some(git) = git_store(repo)? else {
        return Ok(None);
    };
    match run_refs(&git)?.get(run) {
        Some(commit) => crate::graph::follow_commit(repo, commit),
        None => Ok(None),
    }
}

impl CheckoutRepo {
    /// The commit `head` names, as a full commit id in hex. `None` when
    /// it names none, or conflicting ones, and for a run whose work was
    /// dropped: its head's commit hidden with no successor, abandoned,
    /// or gone.
    pub fn head(&self, head: &Head) -> Result<Option<String>, VcsError> {
        match head {
            Head::Run(run) => {
                let repo = self.load()?;
                Ok(run_head_id(&repo, &run.0)?.map(|id| id.hex()))
            }
            Head::Branch(name) => self.bookmark(name),
        }
    }

    /// The names of the runs' heads the checkout has, sorted: each run's
    /// is [`run_head_name`], which [`Head::run_of`] reads back. A run has
    /// one once its ref is written, or while a workspace of its has
    /// claimed it.
    pub fn run_heads(&self) -> Result<Vec<String>, VcsError> {
        let repo = self.load()?;
        let mut runs: Vec<String> = match git_store(&repo)? {
            Some(git) => run_refs(&git)?.into_keys().collect(),
            None => Vec::new(),
        };
        for name in repo.view().wc_commit_ids().keys() {
            runs.extend(claimant(&repo, name)?);
        }
        let mut names: Vec<String> = runs
            .into_iter()
            .map(|run| format!("{RUN_HEAD_PREFIX}{run}"))
            .collect();
        names.sort();
        names.dedup();
        Ok(names)
    }

    /// Removes `head`, if the checkout has it. The commits it named stay.
    /// A run's head goes from Git and from the workspace that
    /// claimed it, with no jj operation.
    pub fn remove_head(&self, head: &Head) -> Result<(), VcsError> {
        match head {
            Head::Branch(name) => self.remove_bookmark(name),
            Head::Run(run) => {
                let lock = self.lock()?;
                let _git = lock.git()?;
                let repo = self.load()?;
                for name in repo.view().wc_commit_ids().keys() {
                    if claimant(&repo, name)?.as_deref() == Some(&*run.0)
                        && let Some(root) = workspace_root(&repo, name)?
                    {
                        remove_file_if_present(&root.join(".jj").join(CLAIM))?;
                        remove_file_if_present(
                            &root.join(".jj").join(BASE_CLAIM),
                        )?;
                    }
                }
                if let Some(git) = git_store(&repo)? {
                    let mut edits = Vec::new();
                    if run_refs(&git)?.contains_key(&*run.0) {
                        edits.push(ref_edit(&run.0, None)?);
                    }
                    if run_base_refs(&git)?.contains_key(&*run.0) {
                        edits.push(base_ref_edit(&run.0, None)?);
                    }
                    edit_refs(&git, edits)?;
                }
                Ok(())
            }
        }
    }

    /// Writes the runs' refs for the repository as it is now, before an
    /// operation that forgets a workspace: once it is gone, the ref is
    /// its run's head.
    pub(crate) fn settle_heads(&self) -> Result<(), VcsError> {
        let repo = self.load()?;
        settle(&repo)
    }

    /// Records `base` (full commit id in hex) as `run`'s upstream base
    /// commit (`refs/heiko/bases/<run>`).
    pub fn set_run_base(
        &self,
        run: &RunId,
        base: &str,
    ) -> Result<(), VcsError> {
        let base_id = crate::graph::commit_id(base)?;
        let lock = self.lock()?;
        let _git = lock.git()?;
        let repo = self.load()?;
        set_run_base(&repo, run, &base_id)
    }

    /// Records `base` (full commit id in hex) as `run`'s upstream base
    /// commit only if `run` does not already have one recorded.
    pub fn set_run_base_if_absent(
        &self,
        run: &RunId,
        base: &str,
    ) -> Result<(), VcsError> {
        let base_id = crate::graph::commit_id(base)?;
        let lock = self.lock()?;
        let _git = lock.git()?;
        let repo = self.load()?;
        set_run_base_if_absent(&repo, run, &base_id)
    }

    /// The upstream base commit recorded for `run`, as full hex, if any.
    pub fn run_base(&self, run: &RunId) -> Result<Option<String>, VcsError> {
        let repo = self.load()?;
        Ok(run_base_id(&repo, &run.0)?.map(|id| id.hex()))
    }

    /// Moves the runs' heads of a checkout made before they were refs:
    /// each local bookmark `heiko/<run id>` with no remote of that name (a
    /// pull request's branch has one) becomes `refs/heiko/runs/<run id>`,
    /// at its commit, and the bookmark goes, with the Git branch jj
    /// exported for it, in one operation, `heiko: move run heads to
    /// refs/heiko`. A bookmark with conflicting commits names no head, and
    /// goes with no ref. Done again from the start when cut off: the
    /// refs are written before the operation, from the bookmarks it has
    /// not removed yet. Returns whether it moved any.
    pub(crate) fn move_run_heads(&self) -> Result<bool, VcsError> {
        if old_run_bookmarks(&*self.load()?).is_empty() {
            return Ok(false);
        }
        let lock = self.lock()?;
        let git_lock = lock.git()?;
        let repo = self.load()?;
        let old = old_run_bookmarks(&*repo);
        if old.is_empty() {
            return Ok(false);
        }
        if let Some(git) = git_store(&repo)? {
            let edits = old
                .iter()
                .filter_map(|(name, target)| {
                    let run = name.as_str().strip_prefix(OLD_PREFIX)?;
                    Some(ref_edit(run, Some(target.as_ref()?)))
                })
                .collect::<Result<Vec<_>, _>>()?;
            edit_refs(&git, edits)?;
        }
        let mut tx = repo.start_transaction();
        for (name, _) in &old {
            tx.repo_mut()
                .set_local_bookmark_target(name, RefTarget::absent());
        }
        crate::colocate::commit(tx, "move run heads to refs/heiko", &git_lock)?;
        Ok(true)
    }
}

/// The local bookmarks that are runs' heads from before they were refs
/// ([`CheckoutRepo::move_run_heads`]), with their commits: `heiko/<run id>`,
/// with no remote bookmark of that name, and a run id that can name a
/// ref.
fn old_run_bookmarks(repo: &dyn Repo) -> Vec<(RefNameBuf, Option<CommitId>)> {
    let view = repo.view();
    // Not jj's record of what it exported to the Git store, which it
    // keeps as the remote `git`.
    let remote: std::collections::HashSet<&RefName> = view
        .all_remote_bookmarks()
        .filter(|(symbol, _)| symbol.remote != REMOTE_NAME_FOR_LOCAL_GIT_REPO)
        .map(|(symbol, _)| symbol.name)
        .collect();
    view.local_bookmarks()
        .filter(|(name, _)| {
            name.as_str()
                .strip_prefix(OLD_PREFIX)
                .is_some_and(|run| ref_name(run).is_ok())
                && !remote.contains(name)
        })
        .map(|(name, target)| (name.to_owned(), target.as_normal().cloned()))
        .collect()
}
