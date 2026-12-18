//! What fills the `heiko.vcs` slot (ADR 0045): the kernel's
//! [`vcs::Vcs`] and [`vcs::Repository`], on jj.

use std::{
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::Arc,
};

use heiko_agent::{event::LimitKind, tool::RunId};
use heiko_ui_plugin::{
    PluginHost,
    ProjectId,
    ScopedHostCx,
    registry::HostFuture,
    vcs::{
        self,
        After,
        Discard,
        ExistingLocalSetup,
        ExtractToRunOutcome,
        FileDiff,
        Held,
        Land,
        Landing,
        Link,
        LocalFolder,
        ManualConflictChoice,
        MegamergeStatus,
        MoveToRunOutcome,
        MoveToRunPreflight,
        Newest,
        Onto,
        Open,
        Owner,
        PinnedPatch,
        Remote,
        Replayed,
        ReplayedCommit,
        RunSpec,
        SetupStep,
        SpawnNotes,
        UpdateFromMainOutcome,
        Updated,
    },
};

use crate::{
    Checkout,
    CheckoutRepo,
    Head,
    Identity,
    JjRunWorkspace,
    Layout,
    UpdateFrom,
    Vcs,
    error::VcsError,
    local,
    sub_agents,
    sweep,
};

/// Opens checkouts on jj, with commits by `identity`: heiko-vcs's host
/// state, and what it fills [`vcs::VCS`] with.
#[derive(Debug, Clone)]
pub struct JjVcs {
    pub identity: Identity,
}

/// Made with the identity the host gives, else heiko's own.
impl PluginHost for JjVcs {
    async fn new(cx: &ScopedHostCx) -> anyhow::Result<Self> {
        let identity = cx.services.get::<Identity>().cloned();
        Ok(Self {
            identity: identity.unwrap_or_default(),
        })
    }
}

impl vcs::Vcs for JjVcs {
    fn open<'a>(
        &'a self,
        root: &'a Path,
        how: Open,
    ) -> HostFuture<'a, anyhow::Result<Arc<dyn vcs::Repository>>> {
        Box::pin(async move {
            let (root, identity) = (root.to_owned(), self.identity.clone());
            let checkout = match how {
                Open::Existing => Checkout::open(root, identity).await,
                Open::OrInit(files) => {
                    Checkout::open_or_init(root, identity, files).await
                }
                Open::OrImport(source) => {
                    let source = source.to_string_lossy().into_owned();
                    Checkout::open_or_import(source, root, identity).await
                }
                // Never `Checkout::open`: it would take the person's
                // `heiko/*` branches for run heads of heiko's.
                Open::Local {
                    folder,
                    main_dir,
                    runs_dir,
                } => {
                    let layout =
                        crate::Layout::local(folder, main_dir, runs_dir);
                    Checkout::open_local(layout, identity).await
                }
            }?;
            let repository = JjRepository::new(checkout, self.identity.clone());
            Ok(Arc::new(repository) as Arc<dyn vcs::Repository>)
        })
    }

    fn is_checkout(&self, root: &Path) -> bool {
        CheckoutRepo::exists(root)
    }

    fn clone_repository<'a>(
        &'a self,
        from: Remote,
        root: &'a Path,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            Checkout::clone(
                from.url,
                from.token.and_then(crate::NonEmptyToken::new),
                root,
                self.identity.clone(),
            )
            .await?;
            Ok(())
        })
    }

    fn inspect<'a>(
        &'a self,
        folder: &'a Path,
    ) -> HostFuture<'a, anyhow::Result<LocalFolder>> {
        Box::pin(async move {
            let found = local::inspect(folder, self.identity.clone()).await?;
            Ok(LocalFolder {
                root: found.root,
                origin: found.origin.map(|origin| origin.url),
            })
        })
    }

    fn runs_dir_name(&self, runs: &Path, root: &Path) -> String {
        local::runs_dir_name(runs, root)
    }

    /// Inspects the folder again: what the setup reads is what it finds
    /// now.
    fn setup_local<'a>(
        &'a self,
        folder: &'a Path,
        main_dir: PathBuf,
        runs_dir: PathBuf,
        mut progress: Box<dyn FnMut(SetupStep) -> ControlFlow<()> + Send>,
    ) -> HostFuture<'a, anyhow::Result<Arc<dyn vcs::Repository>>> {
        Box::pin(async move {
            let identity = self.identity.clone();
            let found = local::inspect(folder, identity.clone()).await?;
            let layout = Layout::local(&found.root, main_dir, runs_dir);
            let steps = local::Step::ALL;
            let checkout =
                Checkout::setup_local(found, layout, identity, move |step| {
                    progress(SetupStep {
                        at: steps
                            .iter()
                            .position(|known| *known == step)
                            .unwrap_or_default(),
                        of: steps.len(),
                        doing: step.to_string(),
                    })
                })
                .await?;
            let repository = JjRepository::new(checkout, self.identity.clone());
            Ok(Arc::new(repository) as Arc<dyn vcs::Repository>)
        })
    }

    fn existing_local_setup<'a>(
        &'a self,
        folder: &'a Path,
    ) -> HostFuture<'a, anyhow::Result<Option<ExistingLocalSetup>>> {
        let folder = folder.to_owned();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let Some(state) = local::State::read(&folder)? else {
                    return Ok(None);
                };
                let (Some(main_dir), Some(runs_dir)) =
                    (state.main_dir, state.runs_dir_path)
                else {
                    return Ok(None);
                };
                if !crate::workspace_init::is_made(&main_dir) {
                    return Ok(None);
                }
                Ok(Some(ExistingLocalSetup { main_dir, runs_dir }))
            })
            .await
            .unwrap_or_else(|error| {
                std::panic::resume_unwind(error.into_panic())
            })
        })
    }

    fn landing_note(
        &self,
        landing: &Landing,
        brought: &[String],
        limit: Option<LimitKind>,
    ) -> String {
        sub_agents::landing_note(landing, brought, limit)
    }

    fn kept_note(
        &self,
        changes: &[String],
        limit: Option<LimitKind>,
    ) -> String {
        sub_agents::kept_note(changes, limit)
    }

    fn spawn_notes(&self) -> SpawnNotes {
        sub_agents::spawn_notes()
    }
}

/// A [`Checkout`] as the kernel asks it ([`vcs::Repository`]), opening
/// its workspaces with commits by `identity`.
#[derive(Debug, Clone)]
pub struct JjRepository {
    checkout: Checkout,
    identity: Identity,
}

impl JjRepository {
    pub fn new(checkout: Checkout, identity: Identity) -> Self {
        Self { checkout, identity }
    }

    pub fn checkout(&self) -> &Checkout {
        &self.checkout
    }

    /// The workspace `name`, which must exist.
    async fn open(&self, name: &str) -> Result<Vcs, VcsError> {
        Vcs::open(self.checkout.workspace_dir(name), self.identity.clone())
            .await
    }

    /// The head `onto` names: trunk's branch, or the run's own.
    async fn head(&self, onto: Onto) -> anyhow::Result<Head> {
        Ok(match onto {
            Onto::Trunk => Head::Branch(
                self.checkout.read(|checkout| checkout.trunk_name()).await?,
            ),
            Onto::Run(run) => Head::Run(run),
        })
    }
}

impl vcs::ShipVcs for JjRepository {
    fn workspace_dir(&self, name: &str) -> PathBuf {
        self.checkout.workspace_dir(name)
    }

    fn trunk_name(&self) -> HostFuture<'_, anyhow::Result<String>> {
        Box::pin(async move {
            Ok(self.checkout.read(|checkout| checkout.trunk_name()).await?)
        })
    }

    fn run_head<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Option<String>>> {
        Box::pin(async move {
            let head = Head::Run(run.clone());
            Ok(self
                .checkout
                .read(move |checkout| checkout.head(&head))
                .await?)
        })
    }

    fn update(&self, from: Remote) -> HostFuture<'_, anyhow::Result<Updated>> {
        Box::pin(async move {
            let updated = self.checkout.run(move |checkout| {
                let token =
                    from.token.as_deref().and_then(crate::NonEmptyToken::new);
                checkout.update(UpdateFrom::Remote {
                    url: &from.url,
                    token: token.as_ref(),
                })
            });
            Ok(updated.await?)
        })
    }

    fn replay_run<'a>(
        &'a self,
        run: &'a RunId,
        after: Option<After>,
    ) -> HostFuture<'a, anyhow::Result<Replayed>> {
        Box::pin(async move {
            let head = Head::Run(run.clone());
            self.checkout
                .run(move |checkout| replay(checkout, &head, after))
                .await
        })
    }

    fn push_branch(
        &self,
        to: Remote,
        branch: String,
        expected: Option<String>,
        head: String,
    ) -> HostFuture<'_, anyhow::Result<String>> {
        Box::pin(async move {
            let pushed = self.checkout.run(move |checkout| {
                checkout.push_branch(to, &branch, expected.as_deref(), &head)
            });
            Ok(pushed.await?)
        })
    }

    fn newest<'a>(
        &'a self,
        run: &'a RunId,
        workspace: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Newest>> {
        Box::pin(async move {
            let copy = self.open(workspace).await?.working_copy().await?;
            if !copy.is_committed() {
                return Ok(Newest::Uncommitted);
            }
            // A run that never committed and ended no turn with a
            // snapshot has no head: its working copy's parent is its
            // newest commit.
            let head = Head::Run(run.clone());
            let newest = self
                .checkout
                .read(move |checkout| checkout.head(&head))
                .await?
                .unwrap_or(copy.head);
            Ok(Newest::Commit(newest))
        })
    }

    fn forget_workspaces(
        &self,
        names: Vec<String>,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async move {
            self.checkout
                .run(move |checkout| {
                    names.iter().try_for_each(|name| {
                        match crate::RunWorkspaceName::new(name) {
                            Some(name) => checkout.forget_workspace(&name),
                            None => Ok(()),
                        }
                    })
                })
                .await?;
            Ok(())
        })
    }

    fn forget_run<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            let head = Head::Run(run.clone());
            let removed = self
                .checkout
                .run(move |checkout| checkout.remove_head(&head));
            Ok(removed.await?)
        })
    }

    fn has_upstream(&self) -> HostFuture<'_, anyhow::Result<bool>> {
        Box::pin(async move {
            self.checkout
                .read(|checkout| anyhow::Ok(checkout.upstream()?.is_some()))
                .await
        })
    }

    fn run_stack<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Vec<heiko_ui_plugin::vcs::StackChange>>>
    {
        let head = Head::Run(run.clone());
        Box::pin(async move {
            self.checkout
                .read(move |checkout| {
                    let Some(commit) = checkout.head(&head)? else {
                        return anyhow::Ok(Vec::new());
                    };
                    Ok(checkout.stack(&commit)?)
                })
                .await
        })
    }

    fn local_bookmarks<'a>(
        &'a self,
        prefix: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<String>>> {
        let prefix = prefix.to_owned();
        Box::pin(async move {
            self.checkout
                .read(move |checkout| anyhow::Ok(checkout.bookmarks(&prefix)?))
                .await
        })
    }

    fn has_run_commits<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<bool>> {
        let head = Head::Run(run.clone());
        Box::pin(async move {
            self.checkout
                .read(move |checkout| Ok(!checkout.stack_of(&head)?.is_empty()))
                .await
        })
    }

    fn keep_local_bookmark_cas<'a>(
        &'a self,
        run: &'a RunId,
        bookmark: &'a str,
        expected: Option<&'a str>,
    ) -> HostFuture<'a, anyhow::Result<Option<String>>> {
        let head = Head::Run(run.clone());
        let bookmark = bookmark.to_owned();
        let expected = expected.map(str::to_owned);
        Box::pin(async move {
            self.checkout
                .run(move |checkout| {
                    let Some(commit) = checkout.head(&head)? else {
                        return anyhow::Ok(None);
                    };
                    if checkout.stack_of(&head)?.is_empty() {
                        return Ok(None);
                    }
                    checkout.set_bookmark_cas(
                        &bookmark,
                        expected.as_deref(),
                        &commit,
                    )?;
                    Ok(Some(commit))
                })
                .await
        })
    }
}

impl vcs::Repository for JjRepository {
    fn main_workspace(&self) -> &str {
        self.checkout.main_workspace()
    }

    fn root(&self) -> &Path {
        self.checkout.root()
    }

    fn current(
        &self,
        links: Vec<Link>,
    ) -> HostFuture<'_, anyhow::Result<Vec<Link>>> {
        Box::pin(async move {
            Ok(self
                .checkout
                .read(move |checkout| checkout.current(links))
                .await?)
        })
    }

    fn diff<'a>(
        &'a self,
        from: &'a str,
        to: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<FileDiff>>> {
        Box::pin(async move {
            let (from, to) = (from.to_owned(), to.to_owned());
            let diff = self
                .checkout
                .read(move |checkout| checkout.diff(&from, &to));
            Ok(diff.await?)
        })
    }

    fn diff_path<'a>(
        &'a self,
        from: &'a str,
        to: &'a str,
        path: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Option<FileDiff>>> {
        Box::pin(async move {
            let (from, to, path) =
                (from.to_owned(), to.to_owned(), path.to_owned());
            let diff = self
                .checkout
                .read(move |checkout| checkout.diff_path(&from, &to, &path));
            Ok(diff.await?)
        })
    }

    fn workspaces(&self) -> HostFuture<'_, anyhow::Result<Vec<String>>> {
        Box::pin(async move {
            Ok(self.checkout.read(|checkout| checkout.workspaces()).await?)
        })
    }

    fn catch_up<'a>(
        &'a self,
        workspace: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            let known = workspace.to_owned();
            let (exists, trunk, trunk_name) = self
                .checkout
                .run(move |checkout| {
                    let exists = known == checkout.main_workspace()
                        || checkout.workspaces()?.contains(&known);
                    anyhow::Ok((
                        exists,
                        checkout.trunk()?,
                        checkout.trunk_name()?,
                    ))
                })
                .await?;
            if !exists {
                return Ok(());
            }
            self.open(workspace)
                .await?
                .move_onto(trunk, Head::Branch(trunk_name), true)
                .await?;
            Ok(())
        })
    }

    fn run_workspace(
        &self,
        spec: RunSpec,
    ) -> HostFuture<'_, anyhow::Result<Arc<dyn vcs::RunWorkspace>>> {
        Box::pin(async move {
            let RunSpec { name, kind } = spec;
            let workspace = JjRunWorkspace::new(
                self.checkout.clone(),
                name,
                kind,
                self.identity.clone(),
            )?;
            Ok(Arc::new(workspace) as Arc<dyn vcs::RunWorkspace>)
        })
    }

    fn conflicts<'a>(
        &'a self,
        workspace: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<String>>> {
        Box::pin(
            async move { Ok(self.open(workspace).await?.conflicts().await?) },
        )
    }

    fn ready_workspace<'a>(
        &'a self,
        name: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            let name = name.to_owned();
            self.checkout
                .run(move |checkout| {
                    checkout.add_workspace(&name, &checkout.trunk()?)?;
                    anyhow::Ok(())
                })
                .await
        })
    }

    fn ready_fork_workspace<'a>(
        &'a self,
        name: &'a str,
        parent_run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            let name = name.to_owned();
            let parent_run = parent_run.clone();
            self.checkout
                .run(move |checkout| {
                    let base = match checkout.head(&Head::Run(parent_run))? {
                        Some(head) => head,
                        None => checkout.trunk()?,
                    };
                    checkout.add_workspace(&name, &base)?;
                    anyhow::Ok(())
                })
                .await
        })
    }

    fn land(&self, land: Land) -> HostFuture<'_, anyhow::Result<Landing>> {
        Box::pin(async move {
            let head = self.head(land.onto).await?;
            let vcs = self.open(&land.workspace).await?;
            Ok(vcs.land(land.child, head, land.confirm).await?)
        })
    }

    fn landed<'a>(
        &'a self,
        child: &'a str,
    ) -> HostFuture<'a, anyhow::Result<heiko_ui_plugin::vcs::LandingLookup>>
    {
        Box::pin(async move {
            let child = child.to_owned();
            let landed =
                self.checkout.read(move |checkout| checkout.landed(&child));
            Ok(landed.await?)
        })
    }

    fn clear_landing_receipt<'a>(
        &'a self,
        child: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            let child = child.to_owned();
            self.checkout
                .run(move |checkout| checkout.clear_landing_receipt(&child))
                .await?;
            Ok(())
        })
    }

    /// A main chat's child keeps what the main chat's working copy stands
    /// on: its commits that an update moved trunk past are its own, not
    /// the child's. Any other keeps what its parent's head has, else
    /// trunk.
    fn discard(&self, discard: Discard) -> HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async move {
            let Discard {
                run,
                onto,
                workspace,
            } = discard;
            let child_head = Head::Run(run);
            self.checkout
                .run(move |checkout| {
                    let main = onto == Onto::Trunk;
                    let into = match onto {
                        Onto::Trunk => Head::Branch(checkout.trunk_name()?),
                        Onto::Run(run) => Head::Run(run),
                    };
                    if let Some(head) = checkout.head(&child_head)? {
                        let stands_on = match checkout
                            .workspace_head(checkout.main_workspace())?
                        {
                            Some(wc) if main => checkout.parent_of(&wc)?,
                            _ => None,
                        };
                        let keep = match stands_on {
                            Some(keep) => keep,
                            None => match checkout.head(&into)? {
                                Some(keep) => keep,
                                None => checkout.trunk()?,
                            },
                        };
                        checkout.abandon_between(&keep, &head)?;
                    }
                    if let Some(name) =
                        workspace.and_then(crate::RunWorkspaceName::new)
                    {
                        checkout.forget_workspace(&name)?;
                    }
                    checkout.remove_head(&child_head)?;
                    anyhow::Ok(())
                })
                .await
        })
    }

    fn held(&self) -> HostFuture<'_, anyhow::Result<Held>> {
        Box::pin(async move {
            self.checkout
                .read(|checkout| {
                    anyhow::Ok(Held {
                        workspaces: checkout.workspaces()?,
                        heads: checkout.run_heads()?,
                    })
                })
                .await
        })
    }

    fn sweep(
        &self,
        owners: Vec<Owner>,
        held: Held,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async move {
            let sweep = sweep::plan(&owners, &held.workspaces, &held.heads);
            if !sweep.is_empty() {
                self.checkout
                    .run(move |checkout| checkout.sweep(&sweep))
                    .await?;
            }
            Ok(())
        })
    }

    fn trunk(&self) -> HostFuture<'_, anyhow::Result<String>> {
        Box::pin(async move {
            Ok(self.checkout.read(|checkout| checkout.trunk()).await?)
        })
    }

    fn files_under<'a>(
        &'a self,
        commit: &'a str,
        prefix: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<(String, Vec<u8>)>>> {
        let (commit, prefix) = (commit.to_owned(), prefix.to_owned());
        Box::pin(async move {
            Ok(self
                .checkout
                .read(move |checkout| checkout.files_under(&commit, &prefix))
                .await?)
        })
    }

    fn description_of<'a>(
        &'a self,
        commit: &'a str,
    ) -> HostFuture<'a, anyhow::Result<String>> {
        let commit = commit.to_owned();
        Box::pin(async move {
            Ok(self
                .checkout
                .read(move |checkout| checkout.description_of(&commit))
                .await?)
        })
    }

    fn change_id_of<'a>(
        &'a self,
        commit: &'a str,
    ) -> HostFuture<'a, anyhow::Result<String>> {
        let commit = commit.to_owned();
        Box::pin(async move {
            Ok(self
                .checkout
                .read(move |checkout| checkout.change_id_of(&commit))
                .await?)
        })
    }

    fn commit_folder_on_trunk<'a>(
        &'a self,
        folder: &'a str,
        files: &'a [(String, Vec<u8>)],
        description: &'a str,
    ) -> HostFuture<'a, anyhow::Result<String>> {
        let folder = folder.to_owned();
        let files = files.to_vec();
        let description = description.to_owned();
        Box::pin(async move {
            Ok(self
                .checkout
                .run(move |checkout| {
                    checkout.commit_folder_on_trunk(
                        &folder,
                        &files,
                        &description,
                    )
                })
                .await?)
        })
    }

    fn refresh_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>> {
        Box::pin(async move {
            Ok(self
                .checkout
                .refresh_megamerge(project, dir, included_runs)
                .await?)
        })
    }

    fn snapshot_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>> {
        Box::pin(async move {
            Ok(self
                .checkout
                .snapshot_megamerge(project, dir, included_runs)
                .await?)
        })
    }

    fn resolve_megamerge_from_working_copy(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
        paths: Vec<String>,
        choice: Option<ManualConflictChoice>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>> {
        Box::pin(async move {
            Ok(self
                .checkout
                .resolve_megamerge_from_working_copy(
                    project,
                    dir,
                    included_runs,
                    paths,
                    choice,
                )
                .await?)
        })
    }

    fn discard_megamerge_edits(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>> {
        Box::pin(async move {
            Ok(self
                .checkout
                .discard_megamerge_edits(project, dir, included_runs)
                .await?)
        })
    }

    fn preflight_move_to_run(
        &self,
        project: ProjectId,
        dir: PathBuf,
        target_run: RunId,
        included_runs: Vec<RunId>,
        pinned: Option<PinnedPatch>,
    ) -> HostFuture<'_, anyhow::Result<MoveToRunPreflight>> {
        Box::pin(async move {
            Ok(self
                .checkout
                .preflight_move_to_run(
                    project,
                    dir,
                    target_run,
                    included_runs,
                    pinned,
                )
                .await?)
        })
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors CheckoutRepo::move_megamerge_to_run"
    )]
    fn move_megamerge_to_run(
        &self,
        project: ProjectId,
        dir: PathBuf,
        target_run: RunId,
        target_run_dir: Option<PathBuf>,
        message: String,
        included_runs: Vec<RunId>,
        pinned: Option<PinnedPatch>,
    ) -> HostFuture<'_, anyhow::Result<MoveToRunOutcome>> {
        Box::pin(async move {
            Ok(self
                .checkout
                .move_megamerge_to_run(
                    project,
                    dir,
                    target_run,
                    target_run_dir,
                    message,
                    included_runs,
                    pinned,
                )
                .await?)
        })
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors CheckoutRepo::extract_megamerge_to_new_run"
    )]
    fn extract_megamerge_to_new_run(
        &self,
        project: ProjectId,
        dir: PathBuf,
        new_run: RunId,
        new_workspace_name: String,
        new_workspace_dir: PathBuf,
        message: String,
        included_runs: Vec<RunId>,
        pinned: Option<PinnedPatch>,
    ) -> HostFuture<'_, anyhow::Result<ExtractToRunOutcome>> {
        Box::pin(async move {
            Ok(self
                .checkout
                .extract_megamerge_to_new_run(
                    project,
                    dir,
                    new_run,
                    new_workspace_name,
                    new_workspace_dir,
                    message,
                    included_runs,
                    pinned,
                )
                .await?)
        })
    }

    fn update_megamerge_from_main(
        &self,
        project: ProjectId,
        dir: PathBuf,
        idle_runs: Vec<RunId>,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<UpdateFromMainOutcome>> {
        Box::pin(async move {
            Ok(self
                .checkout
                .update_megamerge_from_main(
                    project,
                    dir,
                    idle_runs,
                    included_runs,
                )
                .await?)
        })
    }

    fn rebase_run_onto_main(
        &self,
        project: ProjectId,
        dir: PathBuf,
        run: RunId,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<(Vec<String>, MegamergeStatus)>> {
        Box::pin(async move {
            Ok(self
                .checkout
                .rebase_run_onto_main(project, dir, run, included_runs)
                .await?)
        })
    }

    fn detach_run_from_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
        dropping_run: RunId,
        remaining_included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<Option<MegamergeStatus>>> {
        Box::pin(async move {
            Ok(self
                .checkout
                .detach_run_from_megamerge(
                    project,
                    dir,
                    dropping_run,
                    remaining_included_runs,
                )
                .await?)
        })
    }

    fn forget_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async move {
            Ok(self.checkout.forget_megamerge(project, dir).await?)
        })
    }

    fn fingerprint_workspace_tree(
        &self,
        dir: PathBuf,
        tracked_ignored: Vec<String>,
    ) -> HostFuture<'_, anyhow::Result<u64>> {
        Box::pin(async move {
            let fp = tokio::task::spawn_blocking(move || {
                crate::megamerge::fingerprint_repo_tree(&dir, &tracked_ignored)
            })
            .await?;
            Ok(fp)
        })
    }
}

/// The commits on `head`'s stack, the model's and those its children
/// landed (ADR 0014), replayed onto the remote's trunk as the last fetch
/// left it ([`vcs::Repository::replay_run`]), with what each copy
/// changes. Runs in a job on the checkout.
fn replay(
    checkout: &CheckoutRepo,
    head: &Head,
    after: Option<After>,
) -> anyhow::Result<Replayed> {
    let all = checkout.stack_of(head)?;
    if all.is_empty() {
        anyhow::bail!("The run has no commits, so there is nothing to propose");
    }
    let trunk = checkout.trunk_name()?;
    let upstream = || match checkout.upstream()? {
        Some(up) => Ok(up),
        None => checkout.trunk().map_err(|_| {
            anyhow::anyhow!(
                "The remote has no {trunk} for the pull request to go on"
            )
        }),
    };
    let (onto, changes) = match after {
        // Changes keep their ids when a landing restacks them, OR when a user
        // amends/rewrites an already-published change in place. Verify that the
        // exact published commit_ids up to `after.change_id` still match before
        // replaying incrementally (issue #18).
        Some(after) => match all
            .iter()
            .position(|change| change.change_id == after.change_id)
        {
            Some(at) => {
                if !after.published_commits.is_empty() {
                    let prefix = &all[..=at];
                    let matched = prefix
                        .iter()
                        .zip(after.published_commits.iter())
                        .take_while(|(c, expected)| c.commit_id == **expected)
                        .count();
                    if prefix.len() != after.published_commits.len()
                        || matched != after.published_commits.len()
                    {
                        return Err(
                            heiko_ui_plugin::vcs::PublishedHistoryRewritten {
                                expected: after.published_commits.len(),
                                matched,
                            }
                            .into(),
                        );
                    }
                }
                (after.head, all[at + 1..].to_vec())
            }
            None => {
                if !after.published_commits.is_empty() {
                    return Err(
                        heiko_ui_plugin::vcs::PublishedHistoryRewritten {
                            expected: after.published_commits.len(),
                            matched: 0,
                        }
                        .into(),
                    );
                }
                (upstream()?, all)
            }
        },
        None => (upstream()?, all),
    };
    let ids: Vec<String> = changes
        .iter()
        .map(|change| change.commit_id.clone())
        .collect();
    let copies = checkout.replay(&ids, &onto).map_err(|error| match error {
        VcsError::WouldConflict(paths) => anyhow::anyhow!(
            "would conflict on {}/{trunk}: {}",
            crate::REMOTE,
            paths.join(", ")
        ),
        VcsError::MissingCommit { hex, .. } if hex == onto => {
            heiko_ui_plugin::vcs::MissingReplayBase { revision: hex }.into()
        }
        error => error.into(),
    })?;
    let changed = match copies.last() {
        Some(last) => checkout.diff(&onto, last)?.len(),
        None => 0,
    };
    let mut commits = Vec::new();
    let mut previous = onto.clone();
    for (change, copy) in changes.into_iter().zip(copies) {
        let files = checkout.diff(&previous, &copy)?;
        commits.push(ReplayedCommit {
            change,
            added: files.iter().map(|file| file.added as u32).sum(),
            removed: files.iter().map(|file| file.removed as u32).sum(),
            copy: copy.clone(),
        });
        previous = copy;
    }
    Ok(Replayed {
        onto,
        commits,
        changed,
    })
}
