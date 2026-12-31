//! What fills the `heiko.vcs` slot (ADR 0045): the kernel's
//! [`vcs::Vcs`] and [`vcs::Repository`], on jj.

use std::{
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::Arc,
};

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    PluginHost,
    ScopedHostCx,
    registry::HostFuture,
    vcs::{
        self,
        After,
        FileDiff,
        Open,
        PreparedPush,
        PublishedStack,
        Remote,
        Replayed,
        SetupStep,
        Updated,
    },
};

use crate::{
    Checkout,
    CheckoutRepo,
    Head,
    Identity,
    LocalLayout,
    RunWorkspace,
    UpdateFrom,
    Vcs,
    error::VcsError,
    local,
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
                // Never `Checkout::open`: it would take the person's
                // `heiko/*` branches for run heads of heiko's.
                Open::Local { storage, id } => {
                    Checkout::open_local(
                        LocalLayout::local(root, &storage, id),
                        identity,
                    )
                    .await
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
    ) -> HostFuture<'a, anyhow::Result<PathBuf>> {
        Box::pin(async move {
            Ok(local::inspect(folder, self.identity.clone()).await?.root)
        })
    }

    /// Inspects the folder again: what the setup reads is what it finds
    /// now.
    fn setup_local<'a>(
        &'a self,
        folder: &'a Path,
        storage: PathBuf,
        mut progress: Box<dyn FnMut(SetupStep) -> ControlFlow<()> + Send>,
    ) -> HostFuture<'a, anyhow::Result<(uuid::Uuid, Arc<dyn vcs::Repository>)>>
    {
        Box::pin(async move {
            let identity = self.identity.clone();
            let found = local::inspect(folder, identity.clone()).await?;
            let (id, checkout) =
                Checkout::setup_local(found, storage, identity, move |step| {
                    progress(SetupStep {
                        at: step as usize,
                        of: local::Step::ALL.len(),
                        doing: step.to_string(),
                    })
                })
                .await?;
            let repository = JjRepository::new(checkout, self.identity.clone());
            Ok((id, Arc::new(repository) as Arc<dyn vcs::Repository>))
        })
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
}

macro_rules! delegate_checkout {
    (
        $(
            $mode:ident $name:ident($($arg:ident: &str),* $(,)?) -> $ret:ty;
        )*
    ) => {
        $(
            fn $name<'a>(&'a self, $($arg: &'a str),*) -> HostFuture<'a, anyhow::Result<$ret>> {
                $(let $arg = $arg.to_owned();)*
                Box::pin(async move {
                    Ok(self.checkout.$mode(move |checkout| checkout.$name($(&$arg),*)).await?)
                })
            }
        )*
    };
}

impl vcs::Repository for JjRepository {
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
    ) -> HostFuture<'a, anyhow::Result<Option<Replayed>>> {
        Box::pin(async move {
            let head = Head::Run(run.clone());
            self.checkout
                .run(move |checkout| replay(checkout, &head, after))
                .await
        })
    }

    fn prepare_push(
        &self,
        branch: String,
        expected: Option<String>,
        copy: String,
    ) -> HostFuture<'_, anyhow::Result<PreparedPush>> {
        Box::pin(async move {
            Ok(self
                .checkout
                .run(move |checkout| {
                    checkout.prepare_push(&branch, expected.as_deref(), &copy)
                })
                .await?)
        })
    }

    fn push_branch(
        &self,
        to: Remote,
        push: PreparedPush,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async move {
            Ok(self
                .checkout
                .run(move |checkout| checkout.push_branch(to, &push))
                .await?)
        })
    }

    fn has_local_edits<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<bool>> {
        Box::pin(async move {
            let workspace = run.storage_key();
            if !self.workspace_dir(&workspace).try_exists()? {
                return Ok(false);
            }
            Ok(!self
                .open(&workspace)
                .await?
                .working_copy()
                .await?
                .is_committed())
        })
    }

    fn change<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Option<vcs::RunChange>>> {
        let head = Head::Run(run.clone());
        Box::pin(async move {
            let workspace = run.storage_key();
            // A finished run can have no workspace left. Its commits stay.
            let edits = if self.workspace_dir(&workspace).try_exists()? {
                let open = self.open(&workspace).await?;
                Some(open.working_copy().await?)
                    .filter(|edits| !edits.paths.is_empty())
            } else {
                None
            };
            self.checkout
                .read(move |checkout| {
                    let stack = checkout.stack_of(&head)?;
                    let base = match (stack.first(), &edits) {
                        (Some(first), _) => {
                            checkout.parent_of(&first.commit_id)?
                        }
                        (None, Some(edits)) => Some(edits.head.clone()),
                        (None, None) => None,
                    };
                    let Some(base) = base else { return Ok(None) };
                    let uncommitted = edits.is_some();
                    let head = match (edits, stack.last()) {
                        (Some(edits), _) => edits.at,
                        (None, Some(last)) => last.commit_id.clone(),
                        (None, None) => return Ok(None),
                    };
                    let files = checkout.diff(&base, &head)?;
                    Ok(Some(vcs::RunChange {
                        base,
                        head,
                        uncommitted,
                        files,
                    }))
                })
                .await
        })
    }

    fn has_upstream(&self) -> HostFuture<'_, anyhow::Result<bool>> {
        Box::pin(async move {
            self.checkout
                .read(|checkout| anyhow::Ok(checkout.upstream()?.is_some()))
                .await
        })
    }

    fn change_tip<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Option<String>>> {
        let head = Head::Run(run.clone());
        Box::pin(async move {
            self.checkout
                .read(move |checkout| {
                    Ok(checkout
                        .stack_of(&head)?
                        .pop()
                        .map(|change| change.commit_id))
                })
                .await
        })
    }

    fn review_range<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Option<vcs::ChangeRange>>> {
        let head = Head::Run(run.clone());
        Box::pin(async move {
            self.checkout
                .read(move |checkout| {
                    let stack = checkout.stack_of(&head)?;
                    let Some((first, last)) = stack.first().zip(stack.last())
                    else {
                        return Ok(None);
                    };
                    anyhow::ensure!(
                        !stack.iter().any(|c| c.conflict),
                        "Resolve conflicts before submitting a candidate"
                    );
                    let base =
                        checkout.parent_of(&first.commit_id)?.ok_or_else(
                            || anyhow::anyhow!("The change has no base"),
                        )?;
                    Ok(Some(vcs::ChangeRange {
                        base,
                        head: last.commit_id.clone(),
                    }))
                })
                .await
        })
    }

    fn record_bookmark<'a>(
        &'a self,
        run: &'a RunId,
        reviewed: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            anyhow::ensure!(
                !self.has_local_edits(run).await?,
                "{run} has uncommitted local edits"
            );
            let run = run.clone();
            let reviewed = reviewed.to_owned();
            self.checkout
                .run(move |checkout| checkout.record_bookmark(&run, &reviewed))
                .await
        })
    }

    fn main_workspace(&self) -> &str {
        self.checkout.main_workspace()
    }

    fn root(&self) -> &Path {
        self.checkout.root()
    }

    delegate_checkout! {
        read diff(from: &str, to: &str) -> Vec<FileDiff>;
        read diff_path(from: &str, to: &str, path: &str) -> Option<FileDiff>;
        read trunk() -> String;
        read files_under(commit: &str, prefix: &str) -> Vec<(String, Vec<u8>)>;
        read description_of(commit: &str) -> String;
        read change_id_of(commit: &str) -> String;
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
                .move_onto(trunk, Head::Branch(trunk_name))
                .await?;
            Ok(())
        })
    }

    fn run_workspace(
        &self,
        name: String,
    ) -> anyhow::Result<vcs::SessionCheckout> {
        Ok(RunWorkspace::new(
            self.checkout.clone(),
            name,
            self.identity.clone(),
        )?
        .into_checkout())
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
}

/// Replay the commits on `head` onto trunk as the last fetch
/// left it ([`vcs::Repository::replay_run`]), with what each copy
/// changes. Runs in a job on the checkout.
fn replay(
    checkout: &CheckoutRepo,
    head: &Head,
    after: Option<After>,
) -> anyhow::Result<Option<Replayed>> {
    let all = checkout.stack_of(head)?;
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
        Some(after) => (after.head, after.published.remaining(&all)?),
        None => (upstream()?, all.as_slice()),
    };
    let Some((tip, earlier)) = all.split_last().filter(|_| !changes.is_empty())
    else {
        return Ok(None);
    };
    let source = PublishedStack {
        tip: tip.commit_id.clone(),
        earlier: earlier.iter().map(|c| c.commit_id.clone()).collect(),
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
    let mut commits = Vec::with_capacity(changes.len());
    let mut previous = onto.clone();
    for (change, copy) in changes.iter().zip(copies) {
        let files = checkout.diff(&previous, &copy)?;
        commits.push(heiko_ui_plugin::pr_draft::PrCommit {
            title: change
                .description
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned(),
            added: files.iter().map(|f| f.added as u32).sum(),
            removed: files.iter().map(|f| f.removed as u32).sum(),
        });
        previous = copy;
    }
    let changed = checkout.diff(&onto, &previous)?.len();
    Ok(Some(Replayed {
        onto,
        source,
        copy: previous,
        commits,
        changed,
    }))
}
