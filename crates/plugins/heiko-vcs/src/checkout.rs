//! [`CheckoutRepo`]: a repository heiko owns, with a jj workspace per run
//! (`docs/reference/vcs.md`, "Checkouts").
//!
//! A checkout lives in a directory of its own, usually under
//! `$XDG_DATA_HOME/heiko/v2/repos/`:
//!
//! - `main/`: the jj repository, colocated with its Git store as
//!   `jj git init --colocate` makes one (`main/.git` beside `main/.jj`),
//!   so `jj` and `git` both work in it. Upstream's branches are
//!   remote-tracking branches there (`<branch>@origin` to jj), and the
//!   bookmarks go out as Git's branches (`crate::colocate`). It is the
//!   main workspace, named [`MAIN_WORKSPACE`]: jj's `default`
//!   workspace is never heiko's;
//! - `runs/<name>/`: one jj workspace per run, each on its own commit,
//!   and a Git worktree of `main/.git` (`crate::worktree`).
//!
//! [`Layout`] says where each is. Runs never touch the user's own
//! checkout. A local repository ([`Layout::local`]) is the person's
//! folder instead, set up in place (`CheckoutRepo::setup_local`), with
//! the main workspace and the runs' in heiko's data directory.
//! [`CheckoutRepo`]'s functions block; async code reaches them through
//! [`Checkout`], which runs each job in `spawn_blocking`, one at a time
//! per repository (ADR 0028).

#![allow(
    clippy::disallowed_methods,
    reason = "runs only inside a job in spawn_blocking (ADR 0028)"
)]

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use heiko_ui_plugin::vcs::{FileDiff, Link, StackChange, Updated};
use jj_lib::{
    backend::{ChangeId, CommitId},
    commit::Commit,
    git::{GitImportOptions, import_refs},
    matchers::{EverythingMatcher, FilesMatcher},
    object_id::ObjectId as _,
    ref_name::{RefName, RemoteName, WorkspaceName, WorkspaceNameBuf},
    repo::{ReadonlyRepo, Repo as _},
    repo_path::RepoPathBuf,
    settings::UserSettings,
    workspace::Workspace,
};
use pollster::block_on;

use crate::{
    clone::{CloneError, ORIGIN_HEAD, TRACKING},
    error::VcsError,
    graph::{self, ChangeResolution},
    vcs::{Identity, Vcs},
};

mod push;

pub use push::REMOTE;

/// How many operations back [`CheckoutRepo::landed`] looks for a landing.
pub const LANDING_LOOKBACK: usize = 1000;

/// The name of a repository's main workspace, unless
/// the repository has a workspace of that name already
/// ([`main_workspace_name`]). Runs get workspaces of their own.
pub const MAIN_WORKSPACE: &str = "heiko-main";

/// The name for the main workspace in a repository where `taken`
/// says which names its workspaces have: [`MAIN_WORKSPACE`], else
/// `heiko-main-<n>` with the smallest `n` from 2 that is free.
pub fn main_workspace_name(taken: impl Fn(&str) -> bool) -> String {
    if !taken(MAIN_WORKSPACE) {
        return MAIN_WORKSPACE.to_owned();
    }
    (2_u64..)
        .map(|n| format!("{MAIN_WORKSPACE}-{n}"))
        .find(|name| !taken(name))
        .expect("some number is free")
}

/// Where a checkout keeps its repository and its workspaces
/// (`docs/reference/vcs.md`, "Checkouts").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// The repository's directory: `.jj`, with the repository itself in
    /// `.jj/repo`, beside its Git store, `.git`.
    pub repo_root: PathBuf,
    /// Where run workspaces are, each in the directory named after it.
    pub runs_dir: PathBuf,
    /// The main workspace's name.
    pub main_workspace: String,
    /// The main workspace's directory.
    pub main_dir: PathBuf,
    /// Whether the repository is the person's own folder, worked in
    /// where it is (ADR 0043): its `default` workspace is theirs, and
    /// heiko never moves Git's `HEAD` or index there.
    pub local: bool,
}

impl Layout {
    /// A repository heiko owns at `root`, as a clone, an import or
    /// [`CheckoutRepo::init`] makes it: `main/` is the repository and the
    /// main workspace, `main_workspace`, and `runs/` holds the
    /// runs' workspaces.
    pub fn of_clone(root: &Path, main_workspace: impl Into<String>) -> Self {
        let main = root.join("main");
        Self {
            repo_root: main.clone(),
            runs_dir: root.join("runs"),
            main_workspace: main_workspace.into(),
            main_dir: main,
            local: false,
        }
    }

    /// The person's repository at `folder`, worked in where it is (ADR
    /// 0043): the main workspace at `main_dir` and the runs' under
    /// `runs_dir`, both outside the folder, in heiko's data directory. The
    /// main workspace's name is [`MAIN_WORKSPACE`] until setting
    /// the repository up picks one ([`CheckoutRepo::setup_local`]) or
    /// opening it reads the one it picked ([`CheckoutRepo::open_local`]).
    pub fn local(
        folder: impl Into<PathBuf>,
        main_dir: impl Into<PathBuf>,
        runs_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            repo_root: folder.into(),
            runs_dir: runs_dir.into(),
            main_workspace: MAIN_WORKSPACE.to_owned(),
            main_dir: main_dir.into(),
            local: true,
        }
    }

    /// The repository's `.jj/repo`.
    pub fn repo_path(&self) -> PathBuf {
        self.repo_root.join(".jj").join("repo")
    }

    /// The Git store, colocated with the repository (following `gitdir:`
    /// when `.git` is a pointer file, such as `git init --separate-git-dir`).
    pub fn git_dir(&self) -> PathBuf {
        crate::git_store::resolve_git_dir(&self.repo_root)
    }

    /// Where workspace `name` is: the main workspace's directory for its
    /// workspace, else a run's under the runs directory, whether or not
    /// it exists.
    pub fn workspace_dir(&self, name: &str) -> PathBuf {
        if name == self.main_workspace {
            return self.main_dir.clone();
        }
        self.runs_dir.join(name)
    }
}

/// A repository heiko owns. Cheap to clone.
#[derive(Clone)]
pub struct CheckoutRepo {
    inner: Arc<Inner>,
}

/// A checkout, for async code: each job on it runs in tokio's
/// `spawn_blocking`, after the jobs on the same repository that asked
/// before it (ADR 0028). Cheap to clone; every handle on one repository,
/// however it was made, shares its turn.
#[derive(Clone)]
pub struct Checkout {
    repo: CheckoutRepo,
    turn: Arc<tokio::sync::Mutex<()>>,
}

impl std::fmt::Debug for Checkout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.repo.fmt(f)
    }
}

impl From<CheckoutRepo> for Checkout {
    fn from(repo: CheckoutRepo) -> Self {
        let turn = turn_of(repo.root());
        Self { repo, turn }
    }
}

impl Checkout {
    /// Opens the checkout at `root`. See [`CheckoutRepo::open`].
    pub async fn open(
        root: impl Into<PathBuf>,
        identity: Identity,
    ) -> Result<Self, VcsError> {
        let root = root.into();
        Self::make(move || CheckoutRepo::open(root, identity)).await
    }

    /// Makes a checkout from a local repository. See
    /// [`CheckoutRepo::import`].
    pub async fn import(
        source: impl Into<String>,
        root: impl Into<PathBuf>,
        identity: Identity,
    ) -> Result<Self, VcsError> {
        let (source, root) = (source.into(), root.into());
        Self::make(move || CheckoutRepo::import(&source, root, identity)).await
    }

    /// Makes a checkout by cloning a remote. See [`CheckoutRepo::clone`].
    pub async fn clone(
        url: impl Into<String>,
        token: Option<crate::NonEmptyToken>,
        root: impl Into<PathBuf>,
        identity: Identity,
    ) -> Result<Self, VcsError> {
        let (url, root) = (url.into(), root.into());
        Self::make(move || {
            CheckoutRepo::clone(&url, token.as_ref(), root, identity)
        })
        .await
    }

    /// Opens the checkout at `root`, or makes it there. See
    /// [`CheckoutRepo::open_or_import`].
    pub async fn open_or_import(
        source: impl Into<String>,
        root: impl Into<PathBuf>,
        identity: Identity,
    ) -> Result<Self, VcsError> {
        let (source, root) = (source.into(), root.into());
        Self::make(move || {
            CheckoutRepo::open_or_import(&source, root, identity)
        })
        .await
    }

    /// Opens the checkout at `root`, or makes an empty one there. See
    /// [`CheckoutRepo::open_or_init`].
    pub async fn open_or_init(
        root: impl Into<PathBuf>,
        identity: Identity,
        files: Vec<(String, String)>,
    ) -> Result<Self, VcsError> {
        let root = root.into();
        Self::make(move || CheckoutRepo::open_or_init(root, identity, &files))
            .await
    }

    /// Sets jj up in the person's folder, in place. See
    /// [`CheckoutRepo::setup_local`].
    pub async fn setup_local(
        found: crate::local::Found,
        layout: Layout,
        identity: Identity,
        mut progress: impl FnMut(crate::local::Step) -> std::ops::ControlFlow<()>
        + Send
        + 'static,
    ) -> Result<Self, VcsError> {
        Self::make(move || {
            CheckoutRepo::setup_local(&found, layout, identity, &mut progress)
        })
        .await
    }

    /// Opens a local repository set up before. See
    /// [`CheckoutRepo::open_local`].
    pub async fn open_local(
        layout: Layout,
        identity: Identity,
    ) -> Result<Self, VcsError> {
        Self::make(move || CheckoutRepo::open_local(layout, identity)).await
    }

    async fn make(
        open: impl FnOnce() -> Result<CheckoutRepo, VcsError> + Send + 'static,
    ) -> Result<Self, VcsError> {
        tokio::task::spawn_blocking(move || open().map(Self::from))
            .await
            .unwrap_or_else(|error| {
                std::panic::resume_unwind(error.into_panic())
            })
    }

    /// Runs `job` on the repository once the jobs before it are done, on
    /// tokio's blocking pool, and gives back what it returned. A job that
    /// panics panics here too.
    pub async fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce(&CheckoutRepo) -> T + Send + 'static,
    ) -> T {
        let turn = self.turn.clone().lock_owned().await;
        let repo = self.repo.clone();
        tokio::task::spawn_blocking(move || {
            let _turn = turn;
            job(&repo)
        })
        .await
        .unwrap_or_else(|error| std::panic::resume_unwind(error.into_panic()))
    }

    /// Runs a read-only `job` on the repository on tokio's blocking pool
    /// without waiting for [`Self::run`]'s write turn. Reads load the
    /// repository at its newest operation and need no lock.
    pub async fn read<T: Send + 'static>(
        &self,
        job: impl FnOnce(&CheckoutRepo) -> T + Send + 'static,
    ) -> T {
        let repo = self.repo.clone();
        tokio::task::spawn_blocking(move || job(&repo))
            .await
            .unwrap_or_else(|error| {
                std::panic::resume_unwind(error.into_panic())
            })
    }

    /// The repository, to call synchronously, without waiting for the
    /// jobs on it: for tests, which are synchronous, and disallowed
    /// elsewhere by `clippy.toml`.
    pub fn blocking(&self) -> &CheckoutRepo {
        &self.repo
    }

    /// The checkout's directory.
    pub fn root(&self) -> &Path {
        self.repo.root()
    }

    /// Where run `name`'s workspace lives, whether or not it exists.
    pub fn workspace_dir(&self, name: &str) -> PathBuf {
        self.repo.workspace_dir(name)
    }

    /// The name of the main workspace.
    pub fn main_workspace(&self) -> &str {
        self.repo.main_workspace()
    }

    /// The main workspace's directory.
    pub fn main_dir(&self) -> &Path {
        self.repo.main_dir()
    }
}

/// The turn every handle on the repository at `root` shares.
fn turn_of(root: &Path) -> Arc<tokio::sync::Mutex<()>> {
    static TURNS: std::sync::LazyLock<
        std::sync::Mutex<
            HashMap<PathBuf, std::sync::Weak<tokio::sync::Mutex<()>>>,
        >,
    > = std::sync::LazyLock::new(Default::default);
    let root =
        std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut turns = TURNS.lock().expect("not poisoned");
    turns.retain(|_, turn| turn.strong_count() > 0);
    if let Some(turn) = turns.get(&root).and_then(std::sync::Weak::upgrade) {
        return turn;
    }
    let turn = Arc::new(tokio::sync::Mutex::new(()));
    turns.insert(root, Arc::downgrade(&turn));
    turn
}

struct Inner {
    root: PathBuf,
    layout: Layout,
    identity: Identity,
    settings: std::sync::RwLock<UserSettings>,
    /// A local repository's trunk branch, as its setup chose it
    /// (`local::State::trunk`).
    trunk: Option<String>,
}

impl std::fmt::Debug for CheckoutRepo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CheckoutRepo")
            .field("root", &self.inner.root)
            .finish()
    }
}

impl CheckoutRepo {
    /// Whether `root` holds a checkout.
    pub fn exists(root: &Path) -> bool {
        crate::workspace_init::is_made(
            &Layout::of_clone(root, MAIN_WORKSPACE).repo_root,
        )
    }

    /// Opens the checkout at `root`, or makes it there from the local
    /// repository at `source` when there is none. An interrupted import
    /// from before sibling staging is kept beside its replacement in
    /// `.<name>.heiko-interrupted-<uuid>`.
    pub fn open_or_import(
        source: &str,
        root: impl Into<PathBuf>,
        identity: Identity,
    ) -> Result<Self, VcsError> {
        let root = root.into();
        if Self::exists(&root) {
            return Self::open(root, identity);
        }
        Self::import_local(source, root, identity, true)
    }

    /// Opens the checkout at `root`, or makes an empty one there, with
    /// `files` in its first commit on `main`: a repository of heiko's own,
    /// such as the plugins repository (ADR 0027).
    pub fn open_or_init(
        root: impl Into<PathBuf>,
        identity: Identity,
        files: &[(String, String)],
    ) -> Result<Self, VcsError> {
        let root = root.into();
        if Self::exists(&root) {
            return Self::open(root, identity);
        }
        Self::init(root, identity, files)
    }

    /// Makes a checkout at `root` (which must not hold one) with a
    /// colocated Git store of its own, and `files` in a first commit
    /// that `main` names. The checkout holds them, with an empty working
    /// copy on top.
    pub fn init(
        root: impl Into<PathBuf>,
        identity: Identity,
        files: &[(String, String)],
    ) -> Result<Self, VcsError> {
        use jj_lib::{
            backend::{CopyId, TreeValue},
            merged_tree_builder::MergedTreeBuilder,
            op_store::RefTarget,
            repo_path::RepoPathBuf,
        };
        let checkout = Self::new(root.into(), identity)?;
        let main = checkout.inner.layout.main_dir.clone();
        // A `main/` with no whole repository is what a make that died
        // part way left.
        if main.exists() {
            std::fs::remove_dir_all(&main).map_err(|source| {
                VcsError::Delete {
                    path: main.clone(),
                    source,
                }
            })?;
        }
        std::fs::create_dir_all(&main).map_err(|source| VcsError::Create {
            path: main.clone(),
            source,
        })?;
        let name = WorkspaceNameBuf::from(checkout.main_workspace());
        let settings = checkout.settings();
        let (begun, repo) = crate::workspace_init::begin_repo(
            &settings,
            &main,
            crate::workspace_init::GitStore::Colocated,
        )
        .map_err(VcsError::MakeRepo)?;
        crate::colocate::ignore_jj_dir(&main)?;
        begun.list(&repo, &name).map_err(VcsError::MakeRepo)?;
        let lock = checkout.lock()?;
        let git = lock.git()?;
        let mut tx = repo.start_transaction();
        let store = tx.repo().store().clone();
        let mut tree = MergedTreeBuilder::new(store.empty_merged_tree());
        for (path, text) in files {
            let path =
                RepoPathBuf::from_relative_path(path).map_err(|error| {
                    VcsError::Create {
                        path: path.into(),
                        source: std::io::Error::other(error.to_string()),
                    }
                })?;
            let id = block_on(store.write_file(&path, &mut text.as_bytes()))?;
            tree.set_or_remove(
                path,
                Some(TreeValue::File {
                    id,
                    executable: false,
                    copy_id: CopyId::placeholder(),
                }),
            );
        }
        let tree = block_on(tree.write_tree())?;
        let first = block_on(
            tx.repo_mut()
                .new_commit(vec![store.root_commit_id().clone()], tree)
                .set_description("heiko: start the repository")
                .write(),
        )?;
        tx.repo_mut().set_local_bookmark_target(
            RefName::new("main"),
            RefTarget::normal(first.id().clone()),
        );
        let wc = block_on(tx.repo_mut().check_out(name.clone(), &first))?;
        block_on(tx.repo_mut().rebase_descendants())?;
        let repo = crate::colocate::commit_in(
            tx,
            "make the repository",
            &git,
            &name,
            &main,
        )?;
        let mut workspace =
            begun.finish(&repo, name).map_err(VcsError::MakeRepo)?;
        block_on(workspace.check_out(repo.op_id().clone(), None, &wc))
            .map_err(VcsError::CheckOut)?;
        made(&main)?;
        Ok(checkout)
    }

    /// Every file under the folder `prefix` at `commit` (a full id in
    /// hex), by its path from the repository's root, with its content.
    /// Empty when the commit has no such folder.
    pub fn files_under(
        &self,
        commit: &str,
        prefix: &str,
    ) -> Result<Vec<(String, Vec<u8>)>, VcsError> {
        let repo = self.git()?;
        let id =
            gix::ObjectId::from_hex(commit.as_bytes()).map_err(|source| {
                VcsError::BadCommitHex {
                    commit: commit.to_owned(),
                    source,
                }
            })?;
        let commit = repo.find_object(id)?.try_into_commit()?;
        let mut tree = commit.tree()?;
        let prefix = prefix.trim_matches('/');
        let start = if prefix.is_empty() {
            tree
        } else {
            let Some(entry) = tree.peel_to_entry_by_path(prefix)? else {
                return Ok(Vec::new());
            };
            if !entry.mode().is_tree() {
                return Ok(Vec::new());
            }
            entry.object()?.try_into_tree()?
        };
        let mut found = Vec::new();
        let mut folders = vec![(prefix.to_owned(), start)];
        while let Some((at, folder)) = folders.pop() {
            for entry in folder.iter() {
                let entry = entry.map_err(|error| {
                    VcsError::GitTree(at.clone(), error.to_string())
                })?;
                let name = entry.filename().to_string();
                let path = if at.is_empty() {
                    name
                } else {
                    format!("{at}/{name}")
                };
                let object = entry.object()?;
                if entry.mode().is_tree() {
                    folders.push((path, object.try_into_tree()?));
                } else if entry.mode().is_blob() {
                    found.push((path, object.detach().data));
                }
            }
        }
        found.sort();
        Ok(found)
    }

    /// Opens the checkout at `root`, with each run's workspace made a
    /// whole Git worktree where it is not one (`Self::link_worktree`),
    /// and runs' heads that were bookmarks moved to their refs
    /// (`Self::move_run_heads`). Only a clone has those: a local
    /// repository's `heiko/*` branches are the person's, so
    /// [`Self::open_local`] leaves them alone.
    pub fn open(
        root: impl Into<PathBuf>,
        identity: Identity,
    ) -> Result<Self, VcsError> {
        let root = root.into();
        if !Self::exists(&root) {
            return Err(VcsError::NoCheckout(root));
        }
        let mut checkout = Self::new(root, identity)?;
        if checkout.name_main_workspace()? {
            // Opened again, to load the workspace by its new name.
            checkout = Self::new(
                checkout.inner.root.clone(),
                checkout.inner.identity.clone(),
            )?;
        }
        checkout.move_run_heads()?;
        // At best: a workspace that cannot be mended now (one whose
        // making died before its working copy) does not keep the
        // checkout shut; its next use tries again, and says why.
        for name in checkout.workspaces()? {
            let _ = checkout.link_worktree(&name);
        }
        Ok(checkout)
    }

    /// Sets jj up in the person's Git repository that `found` describes
    /// (`local::inspect`), where it is, colocated, as `jj git init
    /// --colocate` does there, but leaving Git's `HEAD` and index as they
    /// are (ADR 0043, `docs/reference/vcs.md`, "Setting up a local
    /// repository"); a colocated jj repository of the person's is kept as
    /// it is. `layout` ([`Layout::local`]) says where the main chat's
    /// workspace, made here as a Git worktree, and the runs' go.
    /// `progress` hears of each step before it starts, and stops the
    /// setup by breaking. All or nothing: a setup that fails or is
    /// stopped takes away what it added.
    pub fn setup_local(
        found: &crate::local::Found,
        mut layout: Layout,
        identity: Identity,
        progress: &mut dyn FnMut(
            crate::local::Step,
        ) -> std::ops::ControlFlow<()>,
    ) -> Result<Self, VcsError> {
        layout.main_workspace =
            crate::local::setup(found, &layout, &identity, progress)?;
        Self::with_layout(layout.repo_root.clone(), layout, identity)
    }

    /// Opens the local repository `layout` ([`Layout::local`]) names, set
    /// up before ([`Self::setup_local`]), with the main workspace
    /// heiko's state names, and each of heiko's workspaces made a whole Git
    /// worktree where it is not one (`Self::link_worktree`).
    pub fn open_local(
        mut layout: Layout,
        identity: Identity,
    ) -> Result<Self, VcsError> {
        let state = crate::local::State::read(&layout.repo_root)?
            .ok_or_else(|| VcsError::NotSetUp(layout.repo_root.clone()))?;
        layout.main_workspace = state.main_workspace;
        let checkout =
            Self::with_layout(layout.repo_root.clone(), layout, identity)?;
        let main = checkout.main_workspace().to_owned();
        // At best, as `Self::open` mends them.
        for name in std::iter::once(main).chain(checkout.workspaces()?) {
            let _ = checkout.link_worktree(&name);
        }
        Ok(checkout)
    }

    /// Makes a checkout at `root` (which must not hold one) from a copy of
    /// the local repository at `source`, as if cloned from it: its
    /// branches become remote-tracking branches, imported as bookmarks
    /// that track them, and `origin` names the source. Needs no `git`:
    /// the object files are shared, not cloned.
    pub fn import(
        source: &str,
        root: impl Into<PathBuf>,
        identity: Identity,
    ) -> Result<Self, VcsError> {
        Self::import_local(source, root.into(), identity, false)
    }

    fn import_local(
        source: &str,
        root: PathBuf,
        identity: Identity,
        retry: bool,
    ) -> Result<Self, VcsError> {
        let source = Path::new(source);
        let from = crate::git_store::source_git_dir(source)
            .ok_or_else(|| VcsError::NotGitRepo(source.to_owned()))?;
        let source_repo =
            gix::open(&from).map_err(|error| VcsError::CopyGitStore {
                path: source.to_owned(),
                source: std::io::Error::other(error.to_string()),
            })?;
        let hash_kind = source_repo.object_hash();
        let origin =
            std::fs::canonicalize(source).unwrap_or_else(|_| source.to_owned());
        Self::make_with(root, identity, hash_kind, retry, |git_dir| {
            crate::git_store::copy_git_store(&from, git_dir).map_err(
                |error| VcsError::CopyGitStore {
                    path: source.to_owned(),
                    source: error,
                },
            )?;
            Ok(origin.to_string_lossy().into_owned())
        })
    }

    /// Makes a checkout at `root` (which must not hold one) by fetching
    /// every branch and tag of `url`, as `jj git clone --colocate` does:
    /// the branches become remote-tracking branches, imported as
    /// bookmarks that track them, and the repository's `trunk()` names
    /// the default branch. A `token` answers the server's request
    /// for credentials, and is not written into the repository. Blocks
    /// until the fetch is over. On failure the staging directory is
    /// removed without touching any existing contents at `root`.
    pub fn clone(
        url: &str,
        token: Option<&crate::NonEmptyToken>,
        root: impl Into<PathBuf>,
        identity: Identity,
    ) -> Result<Self, VcsError> {
        let root = root.into();
        let hash_kind = url
            .strip_prefix("file://")
            .and_then(|path| crate::git_store::source_git_dir(Path::new(path)))
            .and_then(|git_dir| gix::open(&git_dir).ok())
            .map(|repo| repo.object_hash())
            .unwrap_or(gix::hash::Kind::Sha1);
        Self::make_with(root, identity, hash_kind, false, |git_dir| {
            let repo = crate::clone::open(git_dir).map_err(|source| {
                CloneError::Open {
                    path: git_dir.to_owned(),
                    source,
                }
            })?;
            crate::clone::fetch(&repo, url, token).map_err(|source| {
                let msg = source.to_string();
                if msg.contains("object-format")
                    || msg.contains("object format")
                    || msg.contains("sha256")
                    || msg.contains("SHA-256")
                {
                    VcsError::UnsupportedObjectFormat {
                        format: "sha256".to_owned(),
                        reason: msg,
                    }
                } else {
                    VcsError::Clone(CloneError::Clone {
                        url: url.to_owned(),
                        source: Box::new(source),
                    })
                }
            })?;
            Ok(url.to_owned())
        })
    }

    /// Makes a checkout at `root`, which must be absent or empty unless
    /// retrying an interrupted import via [`Self::open_or_import`]. It
    /// builds inside a unique sibling staging directory, validates tree
    /// compatibility (no submodules or Git LFS), deletes only staging on
    /// failure, and publishes atomically by rename or exchange.
    fn make_with(
        root: PathBuf,
        identity: Identity,
        hash_kind: gix::hash::Kind,
        retry: bool,
        fill: impl FnOnce(&Path) -> Result<String, VcsError>,
    ) -> Result<Self, VcsError> {
        // Before imports used sibling staging, a crash could leave an
        // unfinished checkout in place. Serialize retries on that tree
        // and check the mark again under the lock. Never discard it.
        let interrupted = if retry && interrupted_import(&root)? {
            let lock = std::fs::File::open(&root)?;
            lock.lock()?;
            if !interrupted_import(&root)? {
                return Err(VcsError::InTheWay(root));
            }
            Some(lock)
        } else {
            None
        };
        if interrupted.is_none() && root.exists() {
            let occupied = !root.is_dir()
                || std::fs::read_dir(&root)
                    .map_or(true, |mut entries| entries.next().is_some());
            if occupied {
                return Err(VcsError::InTheWay(root));
            }
        }
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "checkout".to_owned());
        let kind = if interrupted.is_some() {
            "interrupted"
        } else {
            "staging"
        };
        let staging_name =
            format!(".{name}.heiko-{kind}-{}", uuid::Uuid::now_v7());
        let staging = match root.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => {
                std::fs::create_dir_all(parent).map_err(|source| {
                    VcsError::Create {
                        path: parent.to_owned(),
                        source,
                    }
                })?;
                parent.join(staging_name)
            }
            _ => PathBuf::from(staging_name),
        };

        let staged = Self::new(staging.clone(), identity.clone())?;
        let main = staged.inner.layout.main_dir.clone();
        let made = (|| {
            std::fs::create_dir_all(&main).map_err(|source| {
                VcsError::Create {
                    path: main.clone(),
                    source,
                }
            })?;
            gix::ThreadSafeRepository::init_opts(
                &main,
                gix::create::Kind::WithWorktree,
                gix::create::Options {
                    object_hash: Some(hash_kind),
                    ..Default::default()
                },
                gix::open::Options::isolated(),
            )
            .map_err(|error| VcsError::Create {
                path: main.clone(),
                source: std::io::Error::other(error.to_string()),
            })?;
            let git_dir = staged.git_dir();
            let origin = fill(&git_dir)?;
            crate::clone::set_remote(&git_dir, &origin).map_err(|error| {
                VcsError::Create {
                    path: git_dir.clone(),
                    source: std::io::Error::other(error.to_string()),
                }
            })?;
            let settings = staged.settings();
            let (begun, repo) = crate::workspace_init::begin_repo(
                &settings,
                &main,
                crate::workspace_init::GitStore::External(&git_dir),
            )
            .map_err(VcsError::MakeRepo)?;
            crate::colocate::ignore_jj_dir(&main)?;
            let ws_name = WorkspaceNameBuf::from(staged.main_workspace());
            begun.list(&repo, &ws_name).map_err(VcsError::MakeRepo)?;
            let lock = staged.lock()?;
            let git = lock.git()?;
            let mut tx = repo.start_transaction();
            // The main workspace, on an empty commit on the root, as
            // jj-lib's own operation would add it.
            block_on(
                tx.repo_mut()
                    .check_out(ws_name.clone(), &repo.store().root_commit()),
            )?;
            block_on(import_refs(tx.repo_mut(), &import_options(true)))
                .map_err(VcsError::ImportBranches)?;
            let repo = crate::colocate::commit_in(
                tx, "import", &git, &ws_name, &main,
            )?;
            staged.check_compat(&repo)?;
            begun.finish(&repo, ws_name).map_err(VcsError::MakeRepo)?;
            made(&main)?;
            if interrupted.is_some() && !interrupted_import(&root)? {
                return Err(VcsError::InTheWay(root.clone()));
            }
            Ok(())
        })();
        if let Err(error) = made {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(error);
        }
        let publish = if interrupted.is_some() {
            use rustix::fs::{CWD, RenameFlags, renameat_with};
            // Keep the original beside the replacement, including any
            // untracked files. A failed swap leaves it at the original path.
            renameat_with(CWD, &staging, CWD, &root, RenameFlags::EXCHANGE)
                .map_err(std::io::Error::from)
        } else {
            std::fs::rename(&staging, &root)
        };
        if let Err(source) = publish {
            let _ = std::fs::remove_dir_all(&staging);
            if matches!(
                source.kind(),
                std::io::ErrorKind::AlreadyExists
                    | std::io::ErrorKind::DirectoryNotEmpty
            ) {
                return Err(VcsError::InTheWay(root));
            }
            return Err(VcsError::Create { path: root, source });
        }
        let published = Self::new(root, identity)?;
        let repo = published.load()?;
        let final_main = std::fs::canonicalize(published.main_dir())
            .unwrap_or_else(|_| published.main_dir().to_owned());
        repo.loader()
            .workspace_store()
            .add(WorkspaceName::new(published.main_workspace()), &final_main)?;
        published.write_trunk_alias(&repo)?;
        // The settings it was made with were read before the repository
        // had a config of its own.
        Self::new(
            published.inner.root.clone(),
            published.inner.identity.clone(),
        )
    }

    /// Checks the checkout's trunk (or remote branch tips when trunk is not
    /// set) for unsupported Git submodules or Git LFS.
    fn check_compat(&self, repo: &ReadonlyRepo) -> Result<(), VcsError> {
        let git = self.git()?;
        let root_id = repo.store().root_commit_id();
        let mut commits = Vec::new();
        let trunk = self.trunk_commit_id(repo);
        if &trunk != root_id {
            commits.push(trunk);
        } else {
            let mut seen = HashSet::new();
            for (symbol, remote_ref) in repo.view().all_remote_bookmarks() {
                if symbol.remote == RemoteName::new(REMOTE)
                    && let Some(id) = remote_ref.target.as_normal()
                    && id != root_id
                    && seen.insert(id.clone())
                {
                    commits.push(id.clone());
                }
            }
        }
        for id in commits {
            let oid = gix::ObjectId::from_hex(id.hex().as_bytes()).map_err(
                |source| VcsError::BadCommitHex {
                    commit: id.hex(),
                    source,
                },
            )?;
            crate::local::check_commit_compat(&git, oid)?;
        }
        Ok(())
    }

    /// Sets the repository's `trunk()` to the default branch on
    /// `origin`, as `jj git clone` does (jj-cli 0.46.0's
    /// `write_repo_presets`): when `origin/HEAD` names a branch the clone
    /// has, so that jj's `trunk()` and `immutable_heads()` know a default
    /// branch other than `main`, `master` or `trunk`.
    fn write_trunk_alias(&self, repo: &ReadonlyRepo) -> Result<(), VcsError> {
        let Some(name) = self.default_branch() else {
            return Ok(());
        };
        let symbol =
            RefName::new(&name).to_remote_symbol(RemoteName::new(REMOTE));
        if repo.view().get_remote_bookmark(symbol).is_absent() {
            return Ok(());
        }
        crate::config::write_repo_trunk(
            &self.inner.identity.env,
            &self.inner.layout.repo_path(),
            &symbol.to_string(),
        )
    }

    /// The checkout at `root`, with the jj config its main workspace
    /// loads, which need not exist yet. Its main workspace's name is the
    /// one its working copy has, or [`MAIN_WORKSPACE`] for one to make.
    /// Blocks.
    fn new(root: PathBuf, identity: Identity) -> Result<Self, VcsError> {
        let layout = Layout::of_clone(&root, MAIN_WORKSPACE);
        Self::with_layout(root, layout, identity)
    }

    /// The checkout at `root` laid out as `layout` says, with the jj
    /// config its main workspace loads, and that workspace's name when
    /// it exists. Blocks.
    fn with_layout(
        root: PathBuf,
        mut layout: Layout,
        identity: Identity,
    ) -> Result<Self, VcsError> {
        let settings = crate::config::settings(
            &identity,
            &layout.main_dir,
            &layout.repo_path(),
        )?;
        if layout.main_dir.join(".jj").is_dir()
            && let Ok(main) =
                crate::vcs::load_workspace(&settings, &layout.main_dir)
        {
            layout.main_workspace = main.workspace_name().as_str().to_owned();
        }
        let trunk = if layout.local {
            crate::local::State::read(&layout.repo_root)?
                .and_then(|state| state.trunk)
        } else {
            None
        };
        Ok(Self {
            inner: Arc::new(Inner {
                root,
                layout,
                identity,
                settings: std::sync::RwLock::new(settings),
                trunk,
            }),
        })
    }

    pub(crate) fn settings(&self) -> UserSettings {
        self.inner.settings.read().expect("not poisoned").clone()
    }

    /// Brings in what changed at the source since the checkout was made
    /// or last updated: new commits, and branches where the source has
    /// them now. Trunk follows a remote's or a bare repository's new
    /// default branch, but not a checkout's checked-out branch. Runs keep their workspaces and commits; new runs start
    /// from the new trunk. Returns the trunk before and after.
    pub fn update(&self, from: UpdateFrom<'_>) -> Result<Updated, VcsError> {
        let lock = self.lock()?;
        let before = self.trunk()?;
        let before_branch = self.default_branch();
        let git_dir = self.git_dir();
        match from {
            UpdateFrom::Clone(source) => {
                crate::git_store::update_git_store(source, &git_dir)?
            }
            UpdateFrom::Remote { url, token } => {
                crate::clone::fetch_into(&git_dir, url, token)?
            }
        }
        let git = lock.git()?;
        let repo = self.load()?;
        let mut tx = repo.start_transaction();
        let upstream = upstream_targets(tx.repo().view());
        block_on(import_refs(tx.repo_mut(), &import_options(false)))
            .map_err(VcsError::ImportBranches)?;
        take_upstream(&mut tx, upstream);
        // Validate tree compatibility before committing the update transaction.
        let check_targets = self.compat_targets_in_view(
            tx.repo().view(),
            repo.store().root_commit_id(),
        );
        if !check_targets.is_empty() {
            let gix_repo = self.git()?;
            for id in check_targets {
                let oid = gix::ObjectId::from_hex(id.hex().as_bytes())
                    .map_err(|source| VcsError::BadCommitHex {
                        commit: id.hex(),
                        source,
                    })?;
                crate::local::check_commit_compat(&gix_repo, oid)?;
            }
        }
        let repo = crate::colocate::commit(tx, "update", &git)?;
        let after_branch = self.default_branch();
        if before_branch != after_branch
            && let Some(new_branch) = &after_branch
        {
            let new_symbol = RefName::new(new_branch)
                .to_remote_symbol(RemoteName::new(REMOTE));
            if !repo.view().get_remote_bookmark(new_symbol).is_absent() {
                let old_symbol = before_branch.as_deref().map(|old| {
                    RefName::new(old)
                        .to_remote_symbol(RemoteName::new(REMOTE))
                        .to_string()
                });
                let updated_config = crate::config::sync_repo_trunk(
                    &self.inner.identity.env,
                    &self.inner.layout.repo_path(),
                    old_symbol.as_deref(),
                    &new_symbol.to_string(),
                )?;
                if updated_config {
                    let refreshed = crate::config::settings(
                        &self.inner.identity,
                        &self.inner.layout.main_dir,
                        &self.inner.layout.repo_path(),
                    )?;
                    *self.inner.settings.write().expect("not poisoned") =
                        refreshed;
                }
            }
        }
        Ok(Updated {
            before,
            after: self.trunk()?,
            before_branch,
            after_branch,
        })
    }

    /// Returns the commit IDs to check for submodule/LFS compatibility given
    /// an uncommitted transaction's view.
    fn compat_targets_in_view(
        &self,
        view: &jj_lib::view::View,
        root_id: &CommitId,
    ) -> Vec<CommitId> {
        let trunk = self
            .inner
            .trunk
            .clone()
            .into_iter()
            .chain(self.default_branch())
            .chain(["main", "master", "trunk"].map(str::to_owned))
            .find_map(|name| {
                view.get_local_bookmark(RefName::new(&name))
                    .as_normal()
                    .cloned()
            });
        if let Some(id) = trunk
            && &id != root_id
        {
            return vec![id];
        }
        let mut seen = HashSet::new();
        let mut commits = Vec::new();
        for (symbol, remote_ref) in view.all_remote_bookmarks() {
            if symbol.remote == RemoteName::new(REMOTE)
                && let Some(id) = remote_ref.target.as_normal()
                && id != root_id
                && seen.insert(id.clone())
            {
                commits.push(id.clone());
            }
        }
        commits
    }

    /// A file's content at `commit` (a full id in hex), and whether it
    /// is executable; `None` when the commit has no file there.
    pub fn file_at(
        &self,
        commit: &str,
        path: &str,
    ) -> Result<Option<(Vec<u8>, bool)>, VcsError> {
        let repo = self.git()?;
        let id =
            gix::ObjectId::from_hex(commit.as_bytes()).map_err(|source| {
                VcsError::BadCommitHex {
                    commit: commit.to_owned(),
                    source,
                }
            })?;
        let commit = repo.find_object(id)?.try_into_commit()?;
        let mut tree = commit.tree()?;
        let Some(entry) = tree.peel_to_entry_by_path(path)? else {
            return Ok(None);
        };
        let mode = entry.mode();
        if !mode.is_blob_or_symlink() {
            return Ok(None);
        }
        let data = entry.object()?.detach().data;
        Ok(Some((data, mode.is_executable())))
    }

    /// The first parent of `commit`, if it has one.
    pub fn parent_of(&self, commit: &str) -> Result<Option<String>, VcsError> {
        let repo = self.git()?;
        let id =
            gix::ObjectId::from_hex(commit.as_bytes()).map_err(|source| {
                VcsError::BadCommitHex {
                    commit: commit.to_owned(),
                    source,
                }
            })?;
        let commit = repo.find_object(id)?.try_into_commit()?;
        Ok(commit.parent_ids().next().map(|id| id.to_string()))
    }

    /// The description of `commit` (a full id in hex): its message.
    pub fn description_of(&self, commit: &str) -> Result<String, VcsError> {
        let repo = self.git()?;
        let id =
            gix::ObjectId::from_hex(commit.as_bytes()).map_err(|source| {
                VcsError::BadCommitHex {
                    commit: commit.to_owned(),
                    source,
                }
            })?;
        let commit = repo.find_object(id)?.try_into_commit()?;
        Ok(String::from_utf8_lossy(commit.message_raw_sloppy()).into_owned())
    }

    /// The reverse-hex jj change id of `commit` (a full commit id in hex).
    pub fn change_id_of(&self, commit: &str) -> Result<String, VcsError> {
        let repo = self.load()?;
        Ok(graph::commit(repo.as_ref(), commit)?
            .change_id()
            .reverse_hex())
    }

    /// The source's default branch, as `origin/HEAD` names it.
    pub fn default_branch(&self) -> Option<String> {
        let repo = self.git().ok()?;
        let head = repo.try_find_reference(ORIGIN_HEAD).ok()??;
        let target = head.target().try_name()?.as_bstr().to_string();
        target.strip_prefix(TRACKING).map(str::to_owned)
    }

    /// The Git store, colocated with the repository.
    pub(crate) fn git_dir(&self) -> PathBuf {
        self.inner.layout.git_dir()
    }

    fn git(&self) -> Result<gix::Repository, VcsError> {
        crate::clone::open(&self.git_dir()).map_err(|source| {
            VcsError::NoGitStore {
                root: self.inner.root.clone(),
                source,
            }
        })
    }

    /// The checkout's directory.
    pub fn root(&self) -> &Path {
        &self.inner.root
    }

    /// Where run `name`'s workspace is: the main workspace's directory for
    /// [`Self::main_workspace`].
    pub fn workspace_dir(&self, name: &str) -> PathBuf {
        self.inner.layout.workspace_dir(name)
    }

    /// Where the checkout keeps its repository and workspaces.
    pub fn layout(&self) -> &Layout {
        &self.inner.layout
    }

    /// The name of the main workspace.
    pub fn main_workspace(&self) -> &str {
        &self.inner.layout.main_workspace
    }

    /// The main workspace's directory.
    pub fn main_dir(&self) -> &Path {
        &self.inner.layout.main_dir
    }

    /// The commit new runs start from: trunk's bookmark
    /// (`Self::trunk_name`), or the root commit of an empty repository. A
    /// full commit id, in hex.
    pub fn trunk(&self) -> Result<String, VcsError> {
        let repo = self.load()?;
        Ok(self.trunk_commit_id(&repo).hex())
    }

    pub(crate) fn trunk_commit_id(&self, repo: &ReadonlyRepo) -> CommitId {
        if let Some((_, id)) = self.trunk_bookmark(repo) {
            return id;
        }
        let root_id = repo.store().root_commit_id();
        if self.inner.layout.local {
            let view = repo.view();
            if let Some(head) =
                view.git_head(WorkspaceName::DEFAULT).as_normal()
                && head != root_id
            {
                return head.clone();
            }
            let mut local_bookmarks: Vec<(&RefName, CommitId)> = view
                .local_bookmarks()
                .filter_map(|(name, target)| {
                    if name.as_str().starts_with("heiko/") {
                        return None;
                    }
                    let id = target.as_normal()?;
                    (id != root_id).then_some((name, id.clone()))
                })
                .collect();
            local_bookmarks.sort_by_key(|(a, _)| *a);
            if let Some((_, id)) = local_bookmarks.into_iter().next() {
                return id;
            }
            let wc_commits: HashSet<&CommitId> =
                view.wc_commit_ids().values().collect();
            let mut non_root_heads: Vec<CommitId> = view
                .heads()
                .iter()
                .filter(|id| *id != root_id && !wc_commits.contains(id))
                .cloned()
                .collect();
            non_root_heads.sort();
            if let Some(id) = non_root_heads.into_iter().next() {
                return id;
            }
            // Fall back to a non-root parent of a working-copy commit if any.
            let mut wc_parents: Vec<CommitId> = wc_commits
                .into_iter()
                .filter_map(|wc_id| repo.store().get_commit(wc_id).ok())
                .flat_map(|c| c.parent_ids().to_vec())
                .filter(|id| id != root_id)
                .collect();
            wc_parents.sort();
            if let Some(id) = wc_parents.into_iter().next() {
                return id;
            }
        }
        root_id.clone()
    }

    pub(crate) fn identity(&self) -> &Identity {
        &self.inner.identity
    }

    /// The name of trunk's bookmark: in a local repository the branch
    /// its setup chose, else the default branch, else `main`, `master` or
    /// `trunk`, whichever is set; the first of those two, else `main`,
    /// when none is.
    pub fn trunk_name(&self) -> Result<String, VcsError> {
        let repo = self.load()?;
        Ok(self
            .trunk_bookmark(&repo)
            .map(|(name, _)| name)
            .unwrap_or_else(|| {
                self.inner
                    .trunk
                    .clone()
                    .or_else(|| self.default_branch())
                    .unwrap_or_else(|| "main".to_owned())
            }))
    }

    /// Trunk's bookmark and the commit it names: the branch a local
    /// repository's setup chose, else the default branch, else `main`,
    /// `master` or `trunk`.
    fn trunk_bookmark(
        &self,
        repo: &ReadonlyRepo,
    ) -> Option<(String, CommitId)> {
        let view = repo.view();
        self.inner
            .trunk
            .clone()
            .into_iter()
            .chain(self.default_branch())
            .chain(["main", "master", "trunk"].map(str::to_owned))
            .find_map(|name| {
                let id = view
                    .get_local_bookmark(RefName::new(&name))
                    .as_normal()
                    .cloned()?;
                Some((name, id))
            })
    }

    /// The changes `head` (a full commit id in hex) has that trunk (and
    /// any recorded upstream base of a run at `head`) lacks, oldest first:
    /// a run's stack, as a pull request replays it.
    pub fn stack(&self, head: &str) -> Result<Vec<StackChange>, VcsError> {
        let repo = self.load()?;
        let head = graph::commit(repo.as_ref(), head)?;
        let mut bases = vec![self.trunk_commit_id(&repo)];
        for base in crate::heads::run_bases_for_commit(&repo, head.id())? {
            if !bases.contains(&base) {
                bases.push(base);
            }
        }
        range(&repo, head.id(), &bases)
    }

    /// The changes `head` has that trunk and `head`'s recorded upstream
    /// base commit lack, oldest first.
    pub fn stack_of(
        &self,
        head: &crate::Head,
    ) -> Result<Vec<StackChange>, VcsError> {
        let repo = self.load()?;
        let Some(head_id) = (match head {
            crate::Head::Run(run) => crate::heads::run_head_id(&repo, &run.0)?,
            crate::Head::Branch(name) => repo
                .view()
                .get_local_bookmark(RefName::new(name))
                .as_normal()
                .cloned(),
            crate::Head::Megamerge(project) => {
                crate::heads::megamerge_head(&repo, &project.0)?
            }
        }) else {
            return Ok(Vec::new());
        };
        let mut bases = vec![self.trunk_commit_id(&repo)];
        if let crate::Head::Run(run) = head
            && let Some(base) = crate::heads::run_base_id(&repo, &run.0)?
            && !bases.contains(&base)
        {
            bases.push(base);
        }
        range(&repo, &head_id, &bases)
    }

    /// The changes `head` has that `base` lacks (both full commit ids in
    /// hex), oldest first: a sub-agent's own work, from the commit it
    /// started on.
    pub fn changes_between(
        &self,
        base: &str,
        head: &str,
    ) -> Result<Vec<StackChange>, VcsError> {
        let repo = self.load()?;
        let head = graph::commit(repo.as_ref(), head)?;
        let base = CommitId::try_from_hex(base).ok_or(VcsError::NotHex)?;
        range(&repo, head.id(), std::slice::from_ref(&base))
    }

    /// Shared workspace creation lifecycle under [`Self::workspace_dir`].
    fn create_workspace(
        &self,
        name: &str,
        make_wc: impl FnOnce(
            &Arc<ReadonlyRepo>,
            &mut jj_lib::transaction::Transaction,
        ) -> Result<Commit, VcsError>,
    ) -> Result<Vcs, VcsError> {
        self.create_workspace_at(name, &self.workspace_dir(name), make_wc)
    }

    /// Shared workspace creation lifecycle at an explicit `dir`: opens an
    /// existing workspace (healing its Git worktree), or creates a new
    /// workspace directory, runs `make_wc` inside a jj transaction to
    /// produce the working-copy commit, commits and checks out via
    /// reflinks, and opens the new [`Vcs`].
    pub(crate) fn create_workspace_at(
        &self,
        name: &str,
        dir: &Path,
        make_wc: impl FnOnce(
            &Arc<ReadonlyRepo>,
            &mut jj_lib::transaction::Transaction,
        ) -> Result<Commit, VcsError>,
    ) -> Result<Vcs, VcsError> {
        if crate::workspace_init::is_made(dir) {
            self.link_worktree_at(name, dir)?;
            return Vcs::open_in_job(
                dir.to_path_buf(),
                self.inner.identity.clone(),
            );
        }
        clear_unmade(dir)?;
        std::fs::create_dir_all(dir).map_err(|source| VcsError::Create {
            path: dir.to_path_buf(),
            source,
        })?;
        let lock = self.lock()?;
        let git = lock.git()?;
        let main = self.main()?;
        let repo = self.load_to_write(&git)?;
        // Before the workspace, as `jj workspace add` makes it, so the
        // operation that adds it points the worktree's `HEAD` at `wc`.
        crate::worktree::link(&self.git_dir(), dir, name, None)?;
        let begun =
            crate::workspace_init::begin_workspace(dir, main.repo_path())
                .map_err(VcsError::AddWorkspace)?;
        let mut tx = repo.start_transaction();
        let wc = make_wc(&repo, &mut tx)?;
        // A workspace made again after a crash leaves the commit it had.
        block_on(tx.repo_mut().rebase_descendants())?;
        let repo = crate::colocate::commit_in(
            tx,
            format!("add workspace {name}"),
            &git,
            WorkspaceName::new(name),
            dir,
        )?;
        let mut workspace = begun
            .finish(&repo, WorkspaceNameBuf::from(name))
            .map_err(VcsError::AddWorkspace)?;
        let sources = self.clone_sources(&repo, name)?;
        crate::reflink::check_out(
            &mut workspace,
            repo.op_id().clone(),
            &wc,
            &sources,
        )?;
        crate::colocate::ignore_jj_dir(dir)?;
        made(dir)?;
        drop(git);
        drop(lock);
        // Made with the main workspace's config, as `jj workspace add`
        // does; opened again with its own.
        drop(workspace);
        Vcs::open_in_job(dir.to_path_buf(), self.inner.identity.clone())
    }

    /// Makes a fork's workspace from `snapshot`, a turn's snapshot of
    /// another run's `@` (ADR 0014): a new change with the snapshot's
    /// files, uncommitted, on the snapshot's parent as it is now. A
    /// landing may have restacked that parent since; its new files and
    /// the turn's work are then merged. When the parent's change is a
    /// workspace's working copy now (a run undid the commit), the fork
    /// starts on that parent's parent instead, with the turn's files.
    /// Opens the workspace as it is if it exists already, its Git
    /// worktree made whole first (`Self::link_worktree`).
    pub fn add_workspace_from_snapshot(
        &self,
        name: &str,
        snapshot: &str,
    ) -> Result<Vcs, VcsError> {
        self.create_workspace(name, |repo, tx| {
            let turn = graph::commit(repo.as_ref(), snapshot)?;
            let then = turn.parent_ids().first().ok_or(VcsError::NoParent)?;
            let mut then = repo.store().get_commit(then)?;
            // An undo can take the parent's change back into a run's `@`, or
            // abandon it. The fork must not stand on another workspace's
            // working copy, so it starts on the nearest ancestor that is not
            // one, with the turn's files: an undone commit's description is
            // not the fork's. An abandoned parent is stood on as it was,
            // unless its own parent's change is a working copy: the hidden
            // commit would bring that change back beside the working copy,
            // and the next snapshot would leave the fork stale.
            let working_copies: Vec<&CommitId> =
                repo.view().wc_commit_ids().values().collect();
            let is_wc = |commit: &Commit| -> Result<bool, VcsError> {
                Ok(graph::unique_visible_commit(repo.as_ref(), commit)?
                    .is_some_and(|now| working_copies.contains(&now.id())))
            };
            let now = loop {
                let up = |then: &Commit| -> Result<Commit, VcsError> {
                    let up =
                        then.parent_ids().first().ok_or(VcsError::NoParent)?;
                    Ok(repo.store().get_commit(up)?)
                };
                match graph::unique_visible_commit(repo.as_ref(), &then)? {
                    Some(now) if !working_copies.contains(&now.id()) => {
                        break now;
                    }
                    Some(_) => then = up(&then)?,
                    None => {
                        let parent = up(&then)?;
                        if is_wc(&parent)?
                            || unsafe_to_stand(
                                repo.as_ref(),
                                &then,
                                &working_copies,
                            )?
                        {
                            then = parent;
                        } else {
                            break then.clone();
                        }
                    }
                }
            };
            let tree = if now.id() == then.id() {
                turn.tree()
            } else {
                block_on(jj_lib::merged_tree::MergedTree::merge(
                    jj_lib::merge::Merge::from_vec(vec![
                        (now.tree(), "the parent now".to_owned()),
                        (then.tree(), "the parent then".to_owned()),
                        (turn.tree(), "the turn".to_owned()),
                    ]),
                ))?
            };
            let wc = block_on(
                tx.repo_mut()
                    .new_commit(vec![now.id().clone()], tree)
                    .write(),
            )?;
            block_on(tx.repo_mut().edit(WorkspaceNameBuf::from(name), &wc))?;
            Ok(wc)
        })
    }

    /// `links` with each `commit_id` moved to where its change is now.
    /// A change keeps its id when it is rewritten (a restack, a
    /// describe), so the stored commit may be hidden while its change
    /// lives on. A change no longer visible anywhere (abandoned) keeps
    /// its last known commit; a divergent one is an error, since its
    /// change id names more than one commit.
    pub fn current(
        &self,
        links: impl IntoIterator<Item = Link>,
    ) -> Result<Vec<Link>, VcsError> {
        let repo = self.load()?;
        links
            .into_iter()
            .map(|mut link| {
                // A turn's snapshot is that very commit: `@` has moved on
                // under the same change id.
                if link.snapshot {
                    return Ok(link);
                }
                let change = ChangeId::try_from_reverse_hex(&link.change_id)
                    .ok_or_else(|| {
                        VcsError::NotChangeId(link.change_id.clone())
                    })?;
                match graph::resolve_change(repo.as_ref(), &change)? {
                    ChangeResolution::Missing | ChangeResolution::Hidden => {}
                    ChangeResolution::Single(id) => link.commit_id = id.hex(),
                    ChangeResolution::Divergent(_) => {
                        return Err(VcsError::DivergentTurn {
                            change: link.change_id.clone(),
                            turn: link.turn,
                        });
                    }
                }
                Ok(link)
            })
            .collect()
    }

    /// The commit the local bookmark `name` points at, as a full commit
    /// id in hex. `None` when there is no such bookmark, or it has
    /// conflicting targets.
    pub fn bookmark(&self, name: &str) -> Result<Option<String>, VcsError> {
        let repo = self.load()?;
        Ok(repo
            .view()
            .get_local_bookmark(RefName::new(name))
            .as_normal()
            .map(|id| id.hex()))
    }

    /// The paths `commit` (a full commit id in hex) holds in conflict, in
    /// path order.
    pub fn conflicts(&self, commit: &str) -> Result<Vec<String>, VcsError> {
        let repo = self.load()?;
        Ok(graph::conflict_paths(&graph::commit(
            repo.as_ref(),
            commit,
        )?))
    }

    /// Whether `ancestor` is `descendant` or one of its ancestors. Both
    /// are full commit ids in hex.
    pub fn is_ancestor(
        &self,
        ancestor: &str,
        descendant: &str,
    ) -> Result<bool, VcsError> {
        let repo = self.load()?;
        Ok(block_on(repo.index().is_ancestor(
            &graph::commit_id(ancestor)?,
            &graph::commit_id(descendant)?,
        ))?)
    }

    /// Abandons what `head` has that `keep` lacks (both full commit ids
    /// in hex): a dropped child run's own changes. Returns how many
    /// commits went. The operation log keeps them.
    pub fn abandon_between(
        &self,
        keep: &str,
        head: &str,
    ) -> Result<usize, VcsError> {
        self.abandon_beyond(&[keep], head)
    }

    /// Abandons what `head` has that none of `keeps` has (all full
    /// commit ids in hex). Returns how many commits went.
    pub fn abandon_beyond(
        &self,
        keeps: &[&str],
        head: &str,
    ) -> Result<usize, VcsError> {
        let repo_lock = self.lock()?;
        let git = repo_lock.git()?;
        let repo = self.load_to_write(&git)?;
        let keeps = keeps
            .iter()
            .map(|keep| graph::commit_id(keep))
            .collect::<Result<Vec<_>, _>>()?;
        let ids = graph::commits_between(
            repo.as_ref(),
            &keeps,
            &graph::commit_id(head)?,
        )?;
        if ids.is_empty() {
            return Ok(0);
        }
        let mut tx = repo.start_transaction();
        for id in &ids {
            let commit = repo.store().get_commit(id)?;
            tx.repo_mut().record_abandoned_commit(&commit);
        }
        block_on(tx.repo_mut().rebase_descendants())?;
        crate::colocate::commit(
            tx,
            format!("abandon {} changes", ids.len()),
            &git,
        )?;
        Ok(ids.len())
    }

    /// What the landing of the child whose head was `child_head` (a
    /// full commit id in hex, as given to `Vcs::land`) did, if one was
    /// confirmed: first checks the durable receipt file under
    /// `<repo_path>/heiko/landings/<child_head>.json`, then falls back to
    /// a full BFS DAG walk over all parents of merged operations up to
    /// [`LANDING_LOOKBACK`] operations. Returns
    /// [`heiko_ui_plugin::vcs::LandingLookup::Inconclusive`] if the cap is
    /// reached without finding a receipt, so callers never replay a landing
    /// on an incomplete history scan.
    pub fn landed(
        &self,
        child_head: &str,
    ) -> Result<heiko_ui_plugin::vcs::LandingLookup, VcsError> {
        use std::collections::VecDeque;

        use heiko_ui_plugin::vcs::LandingLookup;

        if let Some(landing) = crate::land::read_landing_receipt(
            &self.inner.layout.repo_path(),
            child_head,
        )? {
            return Ok(LandingLookup::Found(landing));
        }

        let repo = self.load()?;
        let start = repo.operation().clone();
        let mut visited = HashSet::new();
        visited.insert(start.id().clone());
        let mut queue = VecDeque::new();
        queue.push_back(start);
        let mut inspected = 0usize;

        while let Some(op) = queue.pop_front() {
            if inspected >= LANDING_LOOKBACK {
                return Ok(LandingLookup::Inconclusive);
            }
            inspected += 1;
            if let Some(record) = op
                .metadata()
                .attributes
                .get(crate::session::LANDING_ATTRIBUTE)
                .and_then(|text| {
                    serde_json::from_str::<serde_json::Value>(text).ok()
                })
                && record["child_head"] == child_head
                && let Ok(landing) =
                    serde_json::from_value(record["landing"].clone())
            {
                return Ok(LandingLookup::Found(landing));
            }
            for parent in block_on(op.parents())? {
                if visited.insert(parent.id().clone()) {
                    queue.push_back(parent);
                }
            }
        }
        Ok(LandingLookup::NotFound)
    }

    /// Removes the durable landing recovery receipt for `child_head` after
    /// the host has durably recorded the landing.
    pub fn clear_landing_receipt(
        &self,
        child_head: &str,
    ) -> Result<(), VcsError> {
        let _lock = self.lock()?;
        crate::land::clear_landing_receipt(
            &self.inner.layout.repo_path(),
            child_head,
        )
    }

    /// The local bookmarks whose names start with `prefix`, sorted.
    pub fn bookmarks(&self, prefix: &str) -> Result<Vec<String>, VcsError> {
        let repo = self.load()?;
        let mut names: Vec<String> = repo
            .view()
            .local_bookmarks()
            .map(|(name, _)| name.as_str().to_owned())
            .filter(|name| name.starts_with(prefix))
            .collect();
        names.sort();
        Ok(names)
    }

    /// The working-copy commit of workspace `name`, as a full commit id
    /// in hex, if the workspace exists.
    pub fn workspace_head(
        &self,
        name: &str,
    ) -> Result<Option<String>, VcsError> {
        let repo = self.load()?;
        Ok(repo
            .view()
            .get_wc_commit_id(&WorkspaceNameBuf::from(name))
            .map(|id| id.hex()))
    }

    /// Sets local bookmark `name` to `commit_hex` (ADR 0077), refusing
    /// trunk (`main`) so local trunk is never mutated by a run's landing
    /// and refusing to overwrite an existing bookmark pointing elsewhere.
    pub fn set_bookmark(
        &self,
        name: &str,
        commit_hex: &str,
    ) -> anyhow::Result<()> {
        self.set_bookmark_cas(name, None, commit_hex)
    }

    /// Sets local bookmark `name` to `commit_hex` with a compare-and-swap
    /// guard (issue #5):
    /// - When `expected` is `None`: creates `name` if absent, or succeeds
    ///   idempotently if `name` already points to `commit_hex`; refuses if
    ///   `name` already points to a different commit.
    /// - When `expected` is `Some(prev)`: updates `name` only if it currently
    ///   points to `prev` (or already points to `commit_hex`); refuses
    ///   otherwise.
    pub fn set_bookmark_cas(
        &self,
        name: &str,
        expected: Option<&str>,
        commit_hex: &str,
    ) -> anyhow::Result<()> {
        let trunk = self.trunk_name()?;
        anyhow::ensure!(
            name != trunk && name != "main",
            "Refusing to move local trunk bookmark `{name}`"
        );
        let repo_lock = self.lock()?;
        let repo = self.load()?;
        let target = graph::commit(repo.as_ref(), commit_hex)?;
        let current = repo.view().get_local_bookmark(RefName::new(name));
        let current_hex = current.as_normal().map(|id| id.hex());
        match expected {
            None => {
                if !current.is_absent()
                    && current_hex.as_deref()
                        != Some(target.id().hex().as_str())
                {
                    anyhow::bail!(
                        "Local bookmark `{name}` already exists at {}; \
                         refusing to overwrite another run's or user's bookmark",
                        current_hex.as_deref().unwrap_or("<conflicted>")
                    );
                }
            }
            Some(prev) => {
                if current_hex.as_deref() != Some(prev)
                    && current_hex.as_deref()
                        != Some(target.id().hex().as_str())
                {
                    anyhow::bail!(
                        "Local bookmark `{name}` points to {} instead of \
                         expected {prev}; refusing to overwrite it",
                        current_hex.as_deref().unwrap_or("<absent>")
                    );
                }
            }
        }
        let mut tx = repo.start_transaction();
        tx.repo_mut().set_local_bookmark_target(
            RefName::new(name),
            jj_lib::op_store::RefTarget::normal(target.id().clone()),
        );
        crate::colocate::commit(
            tx,
            format!("set bookmark {name}"),
            &repo_lock.git()?,
        )?;
        Ok(())
    }

    /// Removes the local bookmark `name`, if there is one. The commits it
    /// named stay.
    pub fn remove_bookmark(&self, name: &str) -> Result<(), VcsError> {
        let repo_lock = self.lock()?;
        let repo = self.load()?;
        let name = RefName::new(name);
        if repo.view().get_local_bookmark(name).is_absent() {
            return Ok(());
        }
        let mut tx = repo.start_transaction();
        tx.repo_mut().set_local_bookmark_target(
            name,
            jj_lib::op_store::RefTarget::absent(),
        );
        crate::colocate::commit(
            tx,
            format!("remove bookmark {}", name.as_str()),
            &repo_lock.git()?,
        )?;
        Ok(())
    }

    /// Puts `files` (paths under `folder`, with their bytes) in place of
    /// what trunk holds under `folder`, in a commit on top of trunk
    /// described `description`, and moves trunk to it: a landing with no
    /// workspace, as `heiko-plugin install` makes one (ADR 0053). Gives
    /// trunk's commit after, a full id in hex; a folder that already
    /// holds `files` commits nothing.
    pub fn commit_folder_on_trunk(
        &self,
        folder: &str,
        files: &[(String, Vec<u8>)],
        description: &str,
    ) -> Result<String, VcsError> {
        use jj_lib::{
            backend::{CopyId, TreeValue},
            merged_tree_builder::MergedTreeBuilder,
            op_store::RefTarget,
            repo_path::RepoPathBuf,
        };
        let folder = folder.trim_matches('/');
        let repo_lock = self.lock()?;
        let repo = self.load()?;
        let (name, trunk) = self.trunk_bookmark(&repo).ok_or_else(|| {
            VcsError::NoCommit(self.trunk_name().unwrap_or_default())
        })?;
        let mut given: Vec<(String, Vec<u8>)> = files
            .iter()
            .map(|(path, bytes)| (format!("{folder}/{path}"), bytes.clone()))
            .collect();
        given.sort();
        let held = self.files_under(&trunk.hex(), folder)?;
        if held == given {
            return Ok(trunk.hex());
        }
        let path_of = |path: &str| {
            RepoPathBuf::from_relative_path(path).map_err(|error| {
                VcsError::Create {
                    path: path.into(),
                    source: std::io::Error::other(error.to_string()),
                }
            })
        };
        let parent = repo.store().get_commit(&trunk)?;
        let mut tx = repo.start_transaction();
        let store = tx.repo().store().clone();
        let mut tree = MergedTreeBuilder::new(parent.tree());
        for (path, _) in &held {
            tree.set_or_remove(path_of(path)?, None);
        }
        for (path, bytes) in &given {
            let id = block_on(
                store.write_file(&path_of(path)?, &mut bytes.as_slice()),
            )?;
            tree.set_or_remove(
                path_of(path)?,
                Some(TreeValue::File {
                    id,
                    executable: false,
                    copy_id: CopyId::placeholder(),
                }),
            );
        }
        let tree = block_on(tree.write_tree())?;
        let commit = block_on(
            tx.repo_mut()
                .new_commit(vec![trunk], tree)
                .set_description(description)
                .write(),
        )?;
        tx.repo_mut().set_local_bookmark_target(
            RefName::new(&name),
            RefTarget::normal(commit.id().clone()),
        );
        crate::colocate::commit(tx, description, &repo_lock.git()?)?;
        Ok(commit.id().hex())
    }

    /// Makes run `name`'s workspace, on a new empty commit on top of
    /// `base` (a full commit id in hex), with `base`'s files checked out,
    /// and opens it. When `base` was rewritten, the workspace starts on
    /// the commit its change names now. Opens it as it is if it exists
    /// already, its Git worktree made whole first
    /// (`Self::link_worktree`).
    pub fn add_workspace(
        &self,
        name: &str,
        base: &str,
    ) -> Result<Vcs, VcsError> {
        let dir = self.workspace_dir(name);
        self.create_workspace_at(name, &dir, |repo, tx| {
            // Where `base`'s change is now: a catch-up may have rewritten it
            // since the caller read it, and checking out the old commit would
            // bring it back beside the new one, a divergent change.
            let base = graph::commit(repo.as_ref(), base)?;
            let base = graph::unique_visible_commit(repo.as_ref(), &base)?
                .unwrap_or(base);
            let trunk_id = self.trunk_commit_id(repo);
            if base.id() != repo.store().root_commit_id()
                && block_on(repo.index().is_ancestor(base.id(), &trunk_id))?
            {
                crate::heads::record_workspace_base(&dir, base.id())?;
            }
            Ok(block_on(
                tx.repo_mut().check_out(WorkspaceNameBuf::from(name), &base),
            )?)
        })
    }

    /// Commits what the workspace at `dir` holds that no turn recorded (a
    /// file a process of its run wrote after its last turn) onto the
    /// run's head, so forgetting the folder loses nothing: everything a
    /// workspace held is tracked. One no run claims, or with nothing to
    /// commit, is left as it is.
    fn commit_unrecorded(&self, dir: &Path) -> Result<(), VcsError> {
        let Ok(run) =
            std::fs::read_to_string(dir.join(".jj").join(crate::heads::CLAIM))
        else {
            return Ok(());
        };
        let mut worker = crate::vcs::Worker::new(
            dir.to_path_buf(),
            self.inner.identity.clone(),
        );
        if crate::ops::working_copy(&mut worker)?.is_committed() {
            return Ok(());
        }
        let head =
            crate::Head::Run(heiko_agent::tool::RunId(run.trim().into()));
        crate::ops::commit_all(
            &mut worker,
            "heiko: what the workspace held as it was forgotten".into(),
            &head,
        )?;
        Ok(())
    }

    /// Removes run `name`'s workspace, as `jj workspace remove` does: jj
    /// forgets it, the workspace store drops it, its Git worktree goes
    /// (`crate::worktree::unlink`, never another's), and its directory
    /// is deleted. Its commits stay in the repository. Only a run's
    /// workspace goes: the main chat's stays, and so does one heiko did
    /// not make ([`Self::workspaces`]), and the directory of a workspace
    /// the person put where a run's would be. A removal cut off part way
    /// is finished by the next. What it held that no turn recorded is
    /// committed first ([`Self::commit_unrecorded`]).
    pub fn forget_workspace(
        &self,
        name: &crate::RunWorkspaceName,
    ) -> Result<(), VcsError> {
        self.forget_workspace_at(name, &self.workspace_dir(name.as_str()))
    }

    /// Removes workspace `name` at an explicit `dir`, preserving the same
    /// ownership and Git-worktree safety rules as [`Self::forget_workspace`].
    pub fn forget_workspace_at(
        &self,
        name: &crate::RunWorkspaceName,
        dir: &Path,
    ) -> Result<(), VcsError> {
        if name.as_str() == self.main_workspace()
            || crate::colocate::same_dir(dir, self.main_dir())
            || crate::colocate::same_dir(dir, &self.inner.layout.repo_root)
        {
            return Ok(());
        }
        self.commit_unrecorded(dir)?;
        let lock = self.lock()?;
        let git = lock.git()?;
        let repo = self.load_to_write(&git)?;
        let store = repo.loader().workspace_store().clone();
        let name_buf = WorkspaceNameBuf::from(name.as_str());
        let mut someone_elses = false;
        for other in repo.view().wc_commit_ids().keys() {
            let here = is_at(store.get_workspace_path(other)?, dir);
            if *other == name_buf && !here {
                // The person's, wherever it is.
                return Ok(());
            }
            someone_elses |= here && *other != name_buf;
        }
        if repo.view().get_wc_commit_id(&name_buf).is_some() {
            // Its run's ref is its head once it is gone.
            self.settle_heads()?;
            let mut tx = repo.start_transaction();
            block_on(tx.repo_mut().remove_workspace(&name_buf))?;
            block_on(tx.repo_mut().rebase_descendants())?;
            crate::colocate::commit(
                tx,
                format!("forget workspace {name}"),
                &git,
            )?;
        }
        if is_at(store.get_workspace_path(&name_buf)?, dir) {
            store.forget(&[&name_buf])?;
        }
        if !someone_elses {
            crate::worktree::unlink(&self.git_dir(), dir)?;
        }
        drop(git);
        drop(lock);
        if dir.exists() && !someone_elses {
            std::fs::remove_dir_all(dir).map_err(|source| {
                VcsError::Delete {
                    path: dir.to_path_buf(),
                    source,
                }
            })?;
        }
        Ok(())
    }

    /// How the files differ from commit `from` to commit `to` (full hex
    /// ids): one entry per changed file, in path order, with its line
    /// counts and its unified diff.
    pub fn diff(
        &self,
        from: &str,
        to: &str,
    ) -> Result<Vec<FileDiff>, VcsError> {
        let repo = self.load()?;
        let from = graph::commit(repo.as_ref(), from)?.tree();
        let to = graph::commit(repo.as_ref(), to)?.tree();
        let settings = self.settings();
        crate::diff::unified_files(
            repo.as_ref(),
            &settings,
            &from,
            &to,
            &EverythingMatcher,
        )
    }

    /// How one `path` differs from commit `from` to commit `to` (full hex ids),
    /// using a path-scoped [`FilesMatcher`] so unrelated files are never read
    /// or diffed.
    pub fn diff_path(
        &self,
        from: &str,
        to: &str,
        path: &str,
    ) -> Result<Option<FileDiff>, VcsError> {
        let repo = self.load()?;
        let from = graph::commit(repo.as_ref(), from)?.tree();
        let to = graph::commit(repo.as_ref(), to)?.tree();
        let repo_path = RepoPathBuf::from_internal_string(path)
            .map_err(|err| VcsError::NotInRepo(format!("{path}: {err}")))?;
        let matcher = FilesMatcher::new([&repo_path]);
        let settings = self.settings();
        let files = crate::diff::unified_files(
            repo.as_ref(),
            &settings,
            &from,
            &to,
            &matcher,
        )?;
        Ok(files.into_iter().find(|f| f.path == path))
    }

    /// The names of the workspaces runs have, sorted: those heiko made,
    /// each in its directory under the runs directory, as the workspace
    /// store has it. The main chat's is not one, nor is any the person
    /// made, wherever it is.
    pub fn workspaces(&self) -> Result<Vec<String>, VcsError> {
        self.runs_in(self.load()?.as_ref())
    }

    /// [`Self::workspaces`], as `repo` has them.
    fn runs_in(&self, repo: &ReadonlyRepo) -> Result<Vec<String>, VcsError> {
        let store = repo.loader().workspace_store();
        let mut names = Vec::new();
        for name in repo.view().wc_commit_ids().keys() {
            let name = name.as_str();
            if name != self.main_workspace()
                && is_at(
                    store.get_workspace_path(WorkspaceName::new(name))?,
                    &self.workspace_dir(name),
                )
            {
                names.push(name.to_owned());
            }
        }
        names.sort();
        Ok(names)
    }

    /// The workspaces run `name`'s new workspace can clone its files
    /// from (ADR 0061): the main chat's and the other runs', heiko's
    /// own, never the person's.
    fn clone_sources(
        &self,
        repo: &ReadonlyRepo,
        name: &str,
    ) -> Result<Vec<PathBuf>, VcsError> {
        let mut sources = vec![self.main_dir().to_owned()];
        for run in self.runs_in(repo)? {
            if run != name {
                sources.push(self.workspace_dir(&run));
            }
        }
        Ok(sources)
    }

    /// Makes the main workspace heiko's own in a checkout made
    /// before it had one, where it was jj's `default` workspace: renames
    /// it to [`main_workspace_name`]'s, as jj-cli 0.46.0's `jj workspace
    /// rename` does, in the workspace store, the view (one operation,
    /// `heiko: name the main chat's workspace`) and its working copy,
    /// under the working copy's lock. Its working-copy commit, its files
    /// and Git's `HEAD` and index in `main/` stay as they are, and so
    /// does `.jj/heiko-moved-onto`. Each step is skipped once done, so a
    /// rename cut off part way is finished by the next open; it applies
    /// while the main directory's working copy is `default`'s. Returns
    /// whether the name changed since `self` read it, by this rename or
    /// another process's.
    fn name_main_workspace(&self) -> Result<bool, VcsError> {
        let old = WorkspaceName::DEFAULT;
        if self.main_workspace() != old.as_str() {
            return Ok(false);
        }
        let lock = self.lock()?;
        let git = lock.git()?;
        // Read again under the lock: another process may have done it.
        let mut main = self.main()?;
        if main.workspace_name() != old {
            return Ok(true);
        }
        let repo = block_on(main.repo_loader().load_at_head(None))?;
        let store = repo.loader().workspace_store().clone();
        let dir = self.main_dir().to_owned();
        let view = repo.view();
        let name = if view.get_wc_commit_id(old).is_some() {
            WorkspaceNameBuf::from(main_workspace_name(|name| {
                view.get_wc_commit_id(WorkspaceName::new(name)).is_some()
            }))
        } else {
            // The view has the new name already: the store gave it to
            // this directory first.
            let mut named = None;
            for name in view.wc_commit_ids().keys() {
                if is_at(store.get_workspace_path(name)?, &dir) {
                    named = Some(name.clone());
                }
            }
            named.ok_or(VcsError::NoWorkingCopy)?
        };
        let mut locked = block_on(main.start_working_copy_mutation())?;
        if !is_at(store.get_workspace_path(&name)?, &dir) {
            if store.get_workspace_path(old)?.is_some() {
                store.rename(old, &name)?;
            } else {
                store.add(&name, &dir)?;
            }
        }
        let op = if view.get_wc_commit_id(old).is_some() {
            let mut tx = repo.start_transaction();
            tx.repo_mut().rename_workspace(old, name.clone())?;
            crate::colocate::commit(tx, "name the main chat's workspace", &git)?
                .op_id()
                .clone()
        } else {
            locked.locked_wc().old_operation_id().clone()
        };
        locked.locked_wc().rename_workspace(name);
        block_on(locked.finish(op))?;
        Ok(true)
    }

    /// Makes run `name`'s workspace a whole Git worktree of the
    /// checkout's Git store again, when it is not one: a workspace made
    /// before runs had worktrees, or one whose making was cut off, or
    /// whose worktree the person pruned (`crate::worktree`). Git's
    /// `HEAD` and index there then follow the files the workspace has
    /// checked out, its working copy's commit, which a stale workspace
    /// has from before the operation that made it stale: in one
    /// operation, `heiko: reset git head`, when the view's record of that
    /// `HEAD` changes. Does nothing for a whole worktree, a workspace
    /// whose folder is gone, or one in the Git store's own working tree:
    /// the main chat's in a clone, the person's `default` in a local
    /// repository, whose main workspace is a worktree too.
    fn link_worktree(&self, name: &str) -> Result<(), VcsError> {
        self.link_worktree_at(name, &self.workspace_dir(name))
    }

    pub(crate) fn link_worktree_at(
        &self,
        name: &str,
        dir: &Path,
    ) -> Result<(), VcsError> {
        let common = self.git_dir();
        if crate::colocate::same_dir(dir, &self.inner.layout.repo_root)
            || !dir.join(".jj").is_dir()
            || crate::worktree::is_linked(&common, dir)
        {
            return Ok(());
        }
        let lock = self.lock()?;
        let git = lock.git()?;
        let settings = self.settings();
        let workspace =
            crate::vcs::load_workspace(&settings, dir).map_err(|source| {
                VcsError::NoWorkspace {
                    root: dir.to_path_buf(),
                    source,
                }
            })?;
        if workspace.workspace_name().as_str() != name {
            return Ok(());
        }
        let ws_name = workspace.workspace_name().to_owned();
        let loader = workspace.repo_loader();
        let repo = block_on(loader.load_at_head(None))?;
        let checked_out = block_on(
            loader.load_operation(workspace.working_copy().operation_id()),
        )?;
        let checked_out = block_on(loader.load_at(&checked_out))?;
        let wc = checked_out
            .view()
            .get_wc_commit_id(&ws_name)
            .or_else(|| repo.view().get_wc_commit_id(&ws_name))
            .ok_or(VcsError::NoWorkingCopy)?;
        let wc = repo.store().get_commit(wc)?;
        let parent = wc.parent_ids().first().ok_or(VcsError::NoParent)?;
        let head =
            (parent != repo.store().root_commit_id()).then(|| parent.hex());
        crate::worktree::link(&common, dir, ws_name.as_str(), head.as_deref())?;
        crate::colocate::reset(&repo, &ws_name, dir, &wc, &git)?;
        crate::colocate::ignore_jj_dir(dir)
    }

    fn main(&self) -> Result<Workspace, VcsError> {
        let settings = self.settings();
        crate::vcs::load_workspace(&settings, self.main_dir()).map_err(
            |source| VcsError::CheckoutLoad {
                root: self.inner.root.clone(),
                source,
            },
        )
    }

    /// The repository's lock, which every write takes
    /// (`crate::lock`). Reads load the repository at its newest
    /// operation and need none.
    pub(crate) fn lock(&self) -> Result<crate::lock::RepoLock, VcsError> {
        crate::lock::lock_repo(&self.inner.layout.repo_path())
    }

    pub(crate) fn load(&self) -> Result<Arc<ReadonlyRepo>, VcsError> {
        let main = self.main()?;
        Ok(block_on(main.repo_loader().load_at_head(None))?)
    }

    /// The repository at its newest operation, for a write under `git`,
    /// jj-cli's Git import/export lock. In a local repository Git's refs
    /// are imported first, in an operation of their own when they
    /// changed anything (`heiko: import git refs`), so the write starts
    /// from what the person did with `git` alone (ADR 0043).
    pub(crate) fn load_to_write(
        &self,
        git: &crate::lock::GitLock,
    ) -> Result<Arc<ReadonlyRepo>, VcsError> {
        let repo = self.load()?;
        if !self.inner.layout.local {
            return Ok(repo);
        }
        let settings = self.settings();
        let options = crate::colocate::import_options(&settings)?;
        let revsets = crate::revsets::ConfigRevsets::new(
            &settings,
            self.main_dir(),
            WorkspaceName::new(self.main_workspace()),
        )?;
        let immutable = crate::session::Immutable::of(repo.as_ref(), &revsets)?
            .expression();
        let mut tx = repo.start_transaction();
        crate::colocate::import_git(&mut tx, &options, &immutable, git)?;
        if !tx.repo().has_changes() {
            return Ok(repo);
        }
        crate::colocate::commit(tx, "import git refs", git)
    }
}

/// Whether `recorded`, a workspace's path as the workspace store has it,
/// is `dir`.
fn is_at(recorded: Option<PathBuf>, dir: &Path) -> bool {
    recorded.is_some_and(|path| crate::colocate::same_dir(&path, dir))
}

/// Where [`CheckoutRepo::update`] brings changes from.
#[derive(Debug, Clone, Copy)]
pub enum UpdateFrom<'a> {
    /// The local repository the checkout was imported from.
    Clone(&'a Path),
    /// A remote, over HTTPS, with a token if it needs one.
    Remote {
        url: &'a str,
        token: Option<&'a crate::NonEmptyToken>,
    },
}

/// How a checkout imports upstream's refs: each remote-tracking branch
/// tracked, so its bookmark follows it, and, at the first import,
/// commits no ref reaches abandoned.
fn import_options(abandon_unreachable_commits: bool) -> GitImportOptions {
    GitImportOptions {
        abandon_unreachable_commits,
        record_synthetic_predecessors: false,
        remote_auto_track_bookmarks: HashMap::from([(
            RemoteName::new(REMOTE).to_owned(),
            jj_lib::str_util::StringMatcher::all(),
        )]),
    }
}

/// The branches the source has, as the last import left them, with
/// where each points.
fn upstream_targets(
    view: &jj_lib::view::View,
) -> HashMap<String, jj_lib::op_store::RefTarget> {
    view.remote_bookmarks(RemoteName::new(REMOTE))
        .map(|(name, remote)| (name.as_str().to_owned(), remote.target.clone()))
        .collect()
}

/// Points every bookmark the source moved, made or deleted since the
/// last import where the source has it now, and any the import left
/// with two targets. The main chat moves trunk here (ADR 0015) while
/// upstream moves it there, or renames or deletes the branch: once
/// upstream moves it too, it takes upstream's side, even when the main
/// chat's commits sit on top of upstream's new commit, where jj would
/// keep the main chat's. The main chat's commits stay on its `@`, and go
/// onto trunk when it catches up (`Vcs::move_onto`). `before` is the
/// source's bookmarks before the import.
fn take_upstream(
    tx: &mut jj_lib::transaction::Transaction,
    before: HashMap<String, jj_lib::op_store::RefTarget>,
) {
    let after = upstream_targets(tx.repo().view());
    let names: HashSet<&String> = before.keys().chain(after.keys()).collect();
    let absent = jj_lib::op_store::RefTarget::absent();
    for name in names {
        let then = before.get(name).unwrap_or(&absent);
        let now = after.get(name).unwrap_or(&absent);
        let ref_name = RefName::new(name);
        let local = tx.repo().view().get_local_bookmark(ref_name);
        if then != now || !local.is_resolved() {
            tx.repo_mut()
                .set_local_bookmark_target(ref_name, now.clone());
        }
    }
}

/// Whether a fork must not stand on the hidden `commit`. A commit made
/// visible brings its hidden ancestors with it, up to the first visible
/// one, and a fork there would:
/// - give a working copy (an undo's restored `@`) a divergent twin, when
///   one of those hidden commits is an older version of it;
/// - stand on another workspace's working copy, when that first visible
///   ancestor is one: its next snapshot would rebase the fork with it.
fn unsafe_to_stand(
    repo: &ReadonlyRepo,
    commit: &Commit,
    working_copies: &[&CommitId],
) -> Result<bool, VcsError> {
    let mut at = commit.clone();
    loop {
        let visible = graph::visible_change_commits(repo, at.change_id())?;
        if visible.contains(at.id()) {
            // The first visible ancestor: what the hidden ones stand on.
            return Ok(working_copies.contains(&at.id()));
        }
        if visible.iter().any(|id| working_copies.contains(&id)) {
            return Ok(true);
        }
        let Some(parent) = at.parent_ids().first() else {
            return Ok(false);
        };
        at = repo.store().get_commit(parent)?;
    }
}

/// The changes `head` has that none of `bases` has (all of its ancestors
/// when `bases` is empty), oldest first.
fn range(
    repo: &Arc<ReadonlyRepo>,
    head: &CommitId,
    bases: &[CommitId],
) -> Result<Vec<StackChange>, VcsError> {
    let ids = graph::commits_between(repo.as_ref(), bases, head)?;
    ids.iter()
        .rev()
        .map(|id| {
            let commit = repo.store().get_commit(id)?;
            Ok(StackChange {
                commit_id: id.hex(),
                change_id: commit.change_id().reverse_hex(),
                description: commit.description().to_owned(),
                conflict: commit.has_conflict(),
            })
        })
        .collect()
}

/// Recognize only a real, marked main workspace with no sibling files
/// or runs. A marker reached through a symlink cannot authorize recovery.
fn interrupted_import(root: &Path) -> Result<bool, VcsError> {
    let main = Layout::of_clone(root, MAIN_WORKSPACE).main_dir;
    let jj = main.join(".jj");
    if !crate::workspace_init::unfinished(&main)
        || root.is_symlink()
        || main.is_symlink()
        || jj.is_symlink()
        || !main.join(".git").is_dir()
        || main.join(".git").is_symlink()
        || jj.join(crate::workspace_init::MAKING).is_symlink()
        || jj.join("working_copy").try_exists()?
    {
        return Ok(false);
    }
    for entry in std::fs::read_dir(root)? {
        if entry?.path() != main {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Marks the workspace at `root` whole ([`crate::workspace_init::made`]).
fn made(root: &Path) -> Result<(), VcsError> {
    crate::workspace_init::made(root).map_err(|source| VcsError::Create {
        path: root.join(".jj"),
        source,
    })
}

/// Takes away a run's workspace at `dir` that a crash cut off as it was
/// made, so it is made again: it holds nothing of the run's yet.
fn clear_unmade(dir: &Path) -> Result<(), VcsError> {
    if !crate::workspace_init::unfinished(dir) {
        return Ok(());
    }
    std::fs::remove_dir_all(dir).map_err(|source| VcsError::Delete {
        path: dir.to_owned(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use heiko_testing::git::git;

    use super::*;
    use crate::config::JjEnv;

    /// The settings a clone hands back are the ones it wrote: its
    /// `trunk()` names the default branch, so a push or a landing from
    /// the main workspace reads it too, not only a later open.
    #[test]
    fn a_clones_settings_hold_the_trunk_it_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let bare = root.join("origin.git");
        std::fs::create_dir_all(&bare).unwrap();
        git(&bare, &["init", "--quiet", "--bare"]);
        let work = root.join("work");
        std::fs::create_dir_all(&work).unwrap();
        git(&work, &["init", "--quiet"]);
        git(
            &work,
            &["commit", "--quiet", "--allow-empty", "-m", "first"],
        );
        git(
            &work,
            &["push", "--quiet", bare.to_str().unwrap(), "HEAD:develop"],
        );
        git(&bare, &["symbolic-ref", "HEAD", "refs/heads/develop"]);
        std::fs::create_dir_all(root.join("config/jj")).unwrap();
        let identity = Identity {
            env: JjEnv {
                config_dir: Some(root.join("config")),
                ..JjEnv::default()
            },
            ..Identity::default()
        };
        let url = format!("file://{}", bare.display());
        let checkout =
            CheckoutRepo::clone(&url, None, root.join("p"), identity).unwrap();
        let trunk = checkout
            .settings()
            .get_string(["revset-aliases", "trunk()"])
            .unwrap();
        assert_eq!(trunk, "develop@origin");
    }

    /// A workspace created at an explicit directory outside `runs/` links
    /// as a colocated Git worktree, heals when its `.git` link is pruned,
    /// stays out of [`CheckoutRepo::workspaces`], and forgets cleanly via
    /// [`CheckoutRepo::forget_workspace_at`] without touching `main/`.
    #[test]
    fn workspace_lifecycle_at_explicit_path_creates_heals_and_forgets() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let checkout = CheckoutRepo::init(
            root.join("repo"),
            Identity::default(),
            &[("a.txt".to_owned(), "hello\n".to_owned())],
        )
        .unwrap();
        let trunk = checkout.trunk().unwrap();
        let custom_dir = root.join("projects/p1/workspace/repo");
        let name = "heiko-megamerge-p1";

        let vcs = checkout
            .create_workspace_at(name, &custom_dir, |repo, tx| {
                let base = graph::commit(repo.as_ref(), &trunk)?;
                Ok(block_on(
                    tx.repo_mut()
                        .check_out(WorkspaceNameBuf::from(name), &base),
                )?)
            })
            .unwrap();
        assert_eq!(vcs.root(), custom_dir);
        assert_eq!(
            std::fs::read_to_string(custom_dir.join("a.txt")).unwrap(),
            "hello\n"
        );
        assert!(crate::worktree::is_linked(&checkout.git_dir(), &custom_dir));
        assert!(checkout.workspace_head(name).unwrap().is_some());
        assert!(checkout.workspaces().unwrap().is_empty());

        // Prune `.git` link and heal via `link_worktree_at`.
        std::fs::remove_file(custom_dir.join(".git")).unwrap();
        assert!(!crate::worktree::is_linked(
            &checkout.git_dir(),
            &custom_dir
        ));
        checkout.link_worktree_at(name, &custom_dir).unwrap();
        assert!(crate::worktree::is_linked(&checkout.git_dir(), &custom_dir));

        drop(vcs);
        let ws = crate::RunWorkspaceName::new(name).unwrap();
        checkout.forget_workspace_at(&ws, &custom_dir).unwrap();
        assert!(!custom_dir.exists());
        assert!(checkout.workspace_head(name).unwrap().is_none());
        assert!(checkout.main_dir().exists());
    }

    /// Issue #53: Durable landing receipts survive 1,001 unrelated operations
    /// and merged concurrent operations; without the receipt, `landed` walks
    /// ALL parents of merged operations via BFS and returns `Inconclusive`
    /// (never `NotFound`) when `LANDING_LOOKBACK` is exceeded.
    #[test]
    fn landing_receipt_durable_and_bfs_covers_merged_parents_and_inconclusive()
    {
        use heiko_agent::tool::RunId;
        use heiko_ui_plugin::vcs::LandingLookup;

        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let checkout = CheckoutRepo::init(
            root.join("repo"),
            Identity::default(),
            &[("base.txt".to_owned(), "base\n".to_owned())],
        )
        .unwrap();
        let trunk = checkout.trunk().unwrap();

        let parent_id = RunId("parent".into());
        let child_id = RunId("child".into());
        let parent_ws = checkout.add_workspace("parent", &trunk).unwrap();
        let child_ws = checkout.add_workspace("child", &trunk).unwrap();
        let other_ws = checkout.add_workspace("other", &trunk).unwrap();

        std::fs::write(child_ws.root().join("fork.txt"), "from fork\n")
            .unwrap();
        let child_committed = heiko_testing::block_on_io(
            child_ws
                .commit_all("feat: fork change", crate::Head::Run(child_id)),
        )
        .unwrap();
        let child_head = child_committed.commit_id;

        // Before landing, `landed` walks the whole DAG and returns `NotFound`.
        assert_eq!(
            checkout.landed(&child_head).unwrap(),
            LandingLookup::NotFound
        );

        // Snapshot base repo BEFORE landing so we can create a concurrent
        // sibling operation that merges with the landing operation.
        let before_land_repo = checkout.load().unwrap();

        let landing = heiko_testing::block_on_io(parent_ws.land(
            child_head.clone(),
            crate::Head::Run(parent_id),
            true,
        ))
        .unwrap();
        assert_eq!(
            checkout.landed(&child_head).unwrap(),
            LandingLookup::Found(landing.clone())
        );

        // Create a concurrent operation from `before_land_repo` and merge it
        // by loading at head, so the landing op sits on a non-first parent.
        {
            let mut concurrent_tx = before_land_repo.start_transaction();
            let other_wc_id = before_land_repo
                .view()
                .get_wc_commit_id(WorkspaceName::new("other"))
                .unwrap()
                .clone();
            let other_wc =
                before_land_repo.store().get_commit(&other_wc_id).unwrap();
            let rewritten =
                crate::session::write_commit(&mut concurrent_tx, |r| {
                    r.rewrite_commit(&other_wc)
                        .set_description("concurrent sibling op\n")
                })
                .unwrap();
            concurrent_tx
                .repo_mut()
                .set_wc_commit(
                    WorkspaceNameBuf::from("other"),
                    rewritten.id().clone(),
                )
                .unwrap();
            block_on(concurrent_tx.repo_mut().rebase_descendants()).unwrap();
            block_on(concurrent_tx.commit("concurrent op")).unwrap();
        }
        // Trigger a merge of the two concurrent op heads into one op with 2 parents.
        {
            let merged_repo = checkout.load().unwrap();
            let mut tx = merged_repo.start_transaction();
            let other_wc_id = merged_repo
                .view()
                .get_wc_commit_id(WorkspaceName::new("other"))
                .unwrap()
                .clone();
            let other_wc =
                merged_repo.store().get_commit(&other_wc_id).unwrap();
            let rewritten = crate::session::write_commit(&mut tx, |r| {
                r.rewrite_commit(&other_wc).set_description("merged op\n")
            })
            .unwrap();
            tx.repo_mut()
                .set_wc_commit(
                    WorkspaceNameBuf::from("other"),
                    rewritten.id().clone(),
                )
                .unwrap();
            block_on(tx.repo_mut().rebase_descendants()).unwrap();
            block_on(tx.commit("merge concurrent ops")).unwrap();
        }

        // Even if the receipt file is temporarily removed, full BFS over ALL
        // parents finds the landing across the merged concurrent op!
        let receipt_path = crate::land::landing_receipt_path(
            &checkout.layout().repo_path(),
            &child_head,
        )
        .unwrap();
        let saved_receipt = std::fs::read(&receipt_path).unwrap();
        checkout.clear_landing_receipt(&child_head).unwrap();
        assert!(!receipt_path.exists());
        assert_eq!(
            checkout.landed(&child_head).unwrap(),
            LandingLookup::Found(landing.clone()),
            "BFS must inspect all parents of merged operations"
        );

        // Restore the receipt and perform 1,001 unrelated describe operations
        // in `other_ws` (pushing the landing op past `LANDING_LOOKBACK`).
        std::fs::write(&receipt_path, &saved_receipt).unwrap();
        let mut repo = checkout.load().unwrap();
        let other_name = WorkspaceNameBuf::from("other");
        for i in 0..=LANDING_LOOKBACK {
            let mut tx = repo.start_transaction();
            let wc_id =
                repo.view().get_wc_commit_id(&other_name).unwrap().clone();
            let wc = repo.store().get_commit(&wc_id).unwrap();
            let next = crate::session::write_commit(&mut tx, |r| {
                r.rewrite_commit(&wc)
                    .set_description(format!("unrelated op {i}\n"))
            })
            .unwrap();
            tx.repo_mut()
                .set_wc_commit(other_name.clone(), next.id().clone())
                .unwrap();
            block_on(tx.repo_mut().rebase_descendants()).unwrap();
            repo = block_on(tx.commit(format!("unrelated {i}"))).unwrap();
        }

        // Durable receipt still resolves `Found(landing)` after 1,001 ops!
        assert_eq!(
            checkout.landed(&child_head).unwrap(),
            LandingLookup::Found(landing)
        );

        // Once the durable receipt is cleared, >1,000 ops without finding the
        // landing MUST return `Inconclusive` (never `NotFound`).
        checkout.clear_landing_receipt(&child_head).unwrap();
        assert_eq!(
            checkout.landed(&child_head).unwrap(),
            LandingLookup::Inconclusive
        );
        drop(other_ws);
    }
}
