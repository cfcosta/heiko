//! [`RunWorkspace`]: a run's own jj workspace in a [`CheckoutRepo`]
//! (`docs/reference/vcs.md`, "Runs and turns").
//!
//! When the run starts, the plugin makes its workspace: on the checkout's
//! trunk for a new run, or from the snapshot of the turn a fork
//! continues from. The model makes the commits, with `vcs_commit`
//! ([ADR 0014](../../../../docs/decisions/0014-the-model-commits-and-runs-land-as-stacked-diffs.md)):
//! after each turn the plugin only snapshots `@` and stores a [`Link`]
//! from the turn to that snapshot, so a fork of the run at a turn starts
//! on that turn's code. A run that would stop with uncommitted work is
//! asked once to commit it; what is left at the end is committed with a
//! message the run's model writes from the diff. Whoever else cares what
//! a turn changed, such as memory marking notes about those files stale,
//! hears of each turn through [`RunWorkspace::on_turn`].
//!
//! A run may be allowed into other repositories of its project (ADR
//! 0075). Its workspace in the one it started in, its home, keeps those
//! it entered ([`RunWorkspace::enter`]): each turn snapshots and links
//! them too, the run's end commits what is left there, and the tools
//! reach them by name.
//!
//! [`JjRunWorkspace`] is a run's workspace as the kernel asks it
//! ([`kernel::RunWorkspace`]): the plugin, the tools beside it, and what
//! becomes of a sub-agent's work as it ends.

use std::{
    fmt,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use heiko_agent::{
    error::PluginError,
    event::{RunEvent, StopReason},
    plugin::{
        FinishedRun,
        Plugin,
        PluginCtx,
        PluginRun,
        RunPlan,
        StopDecision,
    },
    tool::RunId,
};
use heiko_ai::{
    message::{AssistantMessage, Message, UserContent, UserMessage},
    responses::request::Settings,
};
use heiko_ui_plugin::{
    RunKind,
    TurnCommit,
    TurnHooks,
    registry::HostFuture,
    vcs::{self as kernel, ChildWorkspace, Link, WORKSPACE_PLUGIN},
};

use crate::{
    Committed,
    TurnSnapshot,
    checkout::Checkout,
    error::VcsError,
    heads::Head,
    plugin::VcsPlugin,
    vcs::{Identity, Vcs},
};

/// Hears of each turn's snapshot.
pub type TurnObserver = Arc<dyn Fn(&TurnSnapshot) + Send + Sync>;

/// Hears of each end-of-run commit made by [`RunWorkspace`].
pub type CommitObserver = Arc<dyn Fn(&Committed) + Send + Sync>;

/// What the model is told when it would stop with uncommitted work.
pub const COMMIT_FIRST: &str = "You have uncommitted changes. Commit your work with `vcs_commit`, \
     with a message a reviewer can read, before you finish.";

/// What follows [`COMMIT_FIRST`] when the uncommitted work is in a
/// repository the run mounted.
pub const COMMIT_THERE: &str = "Pass `repository` to `vcs_commit` with the \
     repository's name to commit changes in a specific repository of the \
     project.";

/// What the run's model is asked, to describe work it left uncommitted.
const DESCRIBE: &str = "Write the commit message for this change, in Conventional Commits \
style: a subject line `type(scope): summary` of at most 72 characters, a \
blank line, then a short body that says what changed and why. Answer \
with the message only.";

/// A repository a run was allowed into beside its home (ADR 0075), and
/// the run's workspace there.
#[derive(Clone)]
pub(crate) struct Entered {
    /// The repository's id, which its links carry.
    pub(crate) repo: String,
    /// The name the repository is listed under: what the model says.
    pub(crate) name: String,
    workspace: RunWorkspace,
    /// The last turn's snapshot there, or `@` as the workspace was made,
    /// to tell what a turn changed.
    since: Arc<Mutex<Option<String>>>,
}

impl Entered {
    pub(crate) fn vcs(&self) -> &Vcs {
        &self.workspace.vcs
    }

    /// Makes `run`'s workspace there on trunk, unless it is there: after
    /// a restart it holds the run's files.
    async fn ready(&self, run: &RunId) -> Result<(), VcsError> {
        let name = self.workspace.name.clone();
        let run_id = run.clone();
        let at = self
            .workspace
            .checkout
            .run(move |checkout| {
                let trunk = checkout.trunk()?;
                checkout.add_workspace(&name, &trunk)?;
                checkout.set_run_base_if_absent(&run_id, &trunk)?;
                checkout.workspace_head(&name)
            })
            .await?;
        *self.since.lock().expect("not poisoned") = at;
        *self.workspace.run.lock().expect("not poisoned") = Some(run.clone());
        self.workspace
            .finalization_error
            .lock()
            .expect("not poisoned")
            .take();
        Ok(())
    }
}

/// The repositories a run mounted, in the order they were added, plus
/// the home repository's listed name so VCS tools can address it by
/// name too (ADR 0076). Clones share them.
#[derive(Clone, Default)]
pub struct EnteredRepos {
    entries: Arc<Mutex<Vec<Entered>>>,
    home_name: Arc<Mutex<Option<String>>>,
}

impl fmt::Debug for EnteredRepos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.all().iter().map(|entered| &entered.name))
            .finish()
    }
}

impl EnteredRepos {
    pub(crate) fn all(&self) -> Vec<Entered> {
        self.entries.lock().expect("not poisoned").clone()
    }

    /// Records the listed name of the home repository so `Workspaces::of`
    /// recognizes it when passed explicitly as `repository`.
    pub(crate) fn set_home_name(&self, name: &str) {
        *self.home_name.lock().expect("not poisoned") = Some(name.to_owned());
    }

    /// Whether `name` is the home repository's listed name.
    pub(crate) fn is_home(&self, name: &str) -> bool {
        self.home_name.lock().expect("not poisoned").as_deref() == Some(name)
    }

    /// The repository listed as `name`, if the run entered it.
    pub(crate) fn named(&self, name: &str) -> Option<Entered> {
        let entered = self.entries.lock().expect("not poisoned");
        entered.iter().find(|entered| entered.name == name).cloned()
    }
}

/// A run's workspace, as a plugin. Build one per run, with a workspace
/// name of its own, and point the run's other tools at [`Self::dir`].
/// Clones share what they learn of the run.
#[derive(Clone)]
pub struct RunWorkspace {
    checkout: Checkout,
    name: String,
    vcs: Vcs,
    observers: Vec<TurnObserver>,
    commit_observers: Vec<CommitObserver>,
    /// Where a new run's workspace starts instead of trunk.
    base: Option<String>,
    /// The run the workspace serves, once it has started.
    run: Arc<Mutex<Option<RunId>>>,
    /// A failed end-of-run commit, shared with the caller that spawned it.
    finalization_error: Arc<Mutex<Option<String>>>,
    /// The other repositories the run works in, when this is its home.
    entered: EnteredRepos,
}

impl fmt::Debug for RunWorkspace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RunWorkspace")
            .field("checkout", &self.checkout)
            .field("name", &self.name)
            .field("vcs", &self.vcs)
            .field("observers", &self.observers.len())
            .field("commit_observers", &self.commit_observers.len())
            .finish()
    }
}

impl RunWorkspace {
    pub fn new(
        checkout: Checkout,
        name: impl Into<String>,
        identity: Identity,
    ) -> Result<Self, VcsError> {
        let name = name.into();
        let vcs = Vcs::lazy(checkout.workspace_dir(&name), identity);
        Ok(Self {
            checkout,
            name,
            vcs,
            observers: Vec::new(),
            commit_observers: Vec::new(),
            base: None,
            run: Arc::default(),
            finalization_error: Arc::default(),
            entered: EnteredRepos::default(),
        })
    }

    /// The head `run`'s commits move: its own.
    pub fn head_of(&self, run: &RunId) -> Head {
        Head::Run(run.clone())
    }

    /// Starts a new run's workspace on `commit` (a full commit id in
    /// hex) rather than on trunk: a sub-agent's, on its caller's work.
    /// A fork still starts on the turn it continues from.
    pub fn with_base(mut self, commit: impl Into<String>) -> Self {
        self.base = Some(commit.into());
        self
    }

    /// The run this workspace serves, once it has started.
    pub fn run(&self) -> Option<RunId> {
        self.run.lock().expect("not poisoned").clone()
    }

    pub(crate) fn checkout(&self) -> &Checkout {
        &self.checkout
    }

    pub(crate) fn finalization_error(&self) -> Option<String> {
        self.finalization_error
            .lock()
            .expect("not poisoned")
            .clone()
    }

    /// Calls `observer` with each turn's snapshot, after it is made.
    pub fn on_turn(
        mut self,
        observer: impl Fn(&TurnSnapshot) + Send + Sync + 'static,
    ) -> Self {
        self.observers.push(Arc::new(observer));
        self
    }

    /// Calls `observer` whenever end-of-run finalization commits pending
    /// changes (`committed.changed == true`) in the home or any entered
    /// repository.
    pub fn on_commit(
        mut self,
        observer: impl Fn(&Committed) + Send + Sync + 'static,
    ) -> Self {
        self.commit_observers.push(Arc::new(observer));
        self
    }

    /// Where the run's files are, once it has started.
    pub fn dir(&self) -> PathBuf {
        self.checkout.workspace_dir(&self.name)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The workspace, for [`crate::VcsPlugin`]. It loads on first use,
    /// so it can be handed out before the run starts.
    pub fn vcs(&self) -> &Vcs {
        &self.vcs
    }

    /// The other repositories the run works in, for
    /// [`crate::VcsPlugin::reaching`].
    pub fn entered(&self) -> &EnteredRepos {
        &self.entered
    }

    /// Takes `other`, the run's workspace in the repository `repo`,
    /// listed as `name` ([`kernel::RunWorkspace::enter`]): this one is
    /// the run's home. Entering a repository again changes nothing. The
    /// workspace there is made on its checkout's trunk, unless it is
    /// there: now when the run has started, else as it starts.
    pub async fn enter(
        &self,
        repo: &str,
        name: &str,
        other: RunWorkspace,
    ) -> anyhow::Result<()> {
        if other.name != self.name {
            anyhow::bail!(
                "the run's workspace in {name} is named {}, not {}",
                other.name,
                self.name
            );
        }
        if other.dir() == self.dir() {
            anyhow::bail!("{name} is the repository the run started in");
        }
        let entered = Entered {
            repo: repo.to_owned(),
            name: name.to_owned(),
            workspace: other,
            since: Arc::default(),
        };
        {
            let mut all = self.entered.entries.lock().expect("not poisoned");
            if all.iter().any(|known| known.repo == repo) {
                return Ok(());
            }
            if all.iter().any(|known| known.name == name) {
                anyhow::bail!(
                    "the run works in another repository named {name}"
                );
            }
            all.push(entered.clone());
        }
        // A run that has not started makes it as it starts, which reads
        // the entered repositories after it sets the run.
        let Some(run) = self.run() else {
            return Ok(());
        };
        if let Err(error) = entered.ready(&run).await {
            let mut all = self.entered.entries.lock().expect("not poisoned");
            all.retain(|known| known.repo != repo);
            return Err(anyhow::Error::new(error)
                .context(format!("the run's workspace in {name}")));
        }
        Ok(())
    }
}

#[async_trait]
impl Plugin for RunWorkspace {
    fn name(&self) -> &str {
        WORKSPACE_PLUGIN
    }

    async fn start(
        &self,
        plan: &mut RunPlan,
        ctx: &PluginCtx,
    ) -> Result<Box<dyn PluginRun>, PluginError> {
        *self.run.lock().expect("not poisoned") = Some(ctx.run.clone());
        self.finalization_error.lock().expect("not poisoned").take();
        // A fork continues from the last turn it inherits: its link in
        // this repository, not one in a repository the run entered.
        let inherited = plan.records().iter().rev().find_map(|record| {
            serde_json::from_value::<Link>(record.clone())
                .ok()
                .filter(|link| link.repo.is_none())
        });
        let inherited_snapshot = inherited
            .as_ref()
            .filter(|link| link.snapshot)
            .map(|link| link.commit_id.clone());
        let checkout = self.checkout.clone();
        let name = self.name.clone();
        let base = self.base.clone();
        let run_id = ctx.run.clone();
        // `@` as the run starts: what its first turn changed is told
        // from it. A fork's `@` holds its turn's files, merged onto the
        // parent as it is now, which the fork's own turn did not change.
        let start = checkout
            .run(move |checkout| {
                let trunk = checkout.trunk()?;
                let recorded_base = match (inherited, base) {
                    (Some(link), _) if link.snapshot => {
                        checkout
                            .add_workspace_from_snapshot(&name, &link.commit_id)
                            .map(|_| ())?;
                        trunk
                    }
                    // The change may have been restacked since.
                    (Some(link), _) => {
                        let base =
                            checkout.current([link])?.remove(0).commit_id;
                        checkout.add_workspace(&name, &base).map(|_| ())?;
                        trunk
                    }
                    (None, Some(base)) => {
                        checkout.add_workspace(&name, &base).map(|_| ())?;
                        if checkout.is_ancestor(&base, &trunk).unwrap_or(false)
                        {
                            base
                        } else {
                            trunk
                        }
                    }
                    (None, None) => {
                        checkout.add_workspace(&name, &trunk).map(|_| ())?;
                        trunk
                    }
                };
                checkout.set_run_base_if_absent(&run_id, &recorded_base)?;
                checkout.workspace_head(&name)
            })
            .await?;
        let since = start.or(inherited_snapshot);
        for entered in self.entered.all() {
            entered.ready(&ctx.run).await.map_err(|error| {
                PluginError::Message(format!(
                    "the run's workspace in {}: {error}",
                    entered.name
                ))
            })?;
        }
        Ok(Box::new(Turns {
            vcs: self.vcs.clone(),
            name: self.name.clone(),
            observers: self.observers.clone(),
            commit_observers: self.commit_observers.clone(),
            model: plan.model().to_owned(),
            task: plan.input.clone(),
            since,
            held: false,
            head: self.head_of(&ctx.run),
            finalization_error: self.finalization_error.clone(),
            entered: self.entered.clone(),
        }))
    }
}

struct Turns {
    vcs: Vcs,
    name: String,
    observers: Vec<TurnObserver>,
    commit_observers: Vec<CommitObserver>,
    /// The run's model, which describes work left uncommitted.
    model: String,
    /// What the run was asked: its own input, not the first message of a
    /// transcript it inherited.
    task: String,
    /// The last turn's snapshot, or `@` as the run started, to tell what
    /// a turn changed.
    since: Option<String>,
    /// The run was asked once to commit before stopping.
    held: bool,
    /// The head the run's commits move.
    head: Head,
    finalization_error: Arc<Mutex<Option<String>>>,
    /// The other repositories the run works in.
    entered: EnteredRepos,
}

impl Turns {
    /// Commits what `vcs`'s workspace holds uncommitted, moving `head`.
    async fn commit_pending(
        &self,
        vcs: &Vcs,
        head: Head,
        ctx: &PluginCtx,
    ) -> Result<(), PluginError> {
        let working_copy = vcs.working_copy().await?;
        if working_copy.is_committed() {
            return Ok(());
        }
        if !working_copy.too_large.is_empty() {
            return Err(VcsError::UntrackedLarge(
                working_copy
                    .too_large
                    .iter()
                    .map(|file| file.path.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            )
            .into());
        }
        let diff = vcs.working_copy_diff().await?;
        let settings = Settings {
            model: self.model.clone(),
            instructions: Some(DESCRIBE.to_owned()),
            ..Settings::default()
        };
        let input = [Message::User(UserMessage {
            content: UserContent::Text(format!(
                "<task>\n{}\n</task>\n<diff>\n{diff}\n</diff>",
                self.task
            )),
            timestamp: ctx.now(),
        })];
        let answer = ctx
            .ask(settings, &input)
            .await
            .map_err(PluginError::other)?;
        let message = answer.text();
        if message.trim().is_empty() {
            return Err(VcsError::EmptyDescription.into());
        }
        let committed = vcs.commit_all(message.trim(), head).await?;
        if committed.changed {
            for observer in &self.commit_observers {
                observer(&committed);
            }
        }
        Ok(())
    }
}

#[async_trait]
impl PluginRun for Turns {
    async fn on_event(&mut self, event: &RunEvent, ctx: &PluginCtx) {
        let RunEvent::TurnEnd { run, turn, .. } = event else {
            return;
        };
        if run != &ctx.run {
            return;
        }
        // The home's link is the turn's last record.
        for entered in self.entered.all() {
            let since = entered.since.lock().expect("not poisoned").clone();
            let record = match entered
                .vcs()
                .end_turn(Head::Run(ctx.run.clone()), since)
                .await
            {
                Ok(snapshot) => {
                    *entered.since.lock().expect("not poisoned") =
                        Some(snapshot.commit_id.clone());
                    serde_json::to_value(Link {
                        turn: *turn,
                        workspace: self.name.clone(),
                        commit_id: snapshot.commit_id,
                        change_id: snapshot.change_id,
                        changed: !snapshot.paths.is_empty(),
                        from: None,
                        snapshot: true,
                        repo: Some(entered.repo.clone()),
                    })
                    .unwrap_or_default()
                }
                Err(error) => serde_json::json!({
                    "turn": turn,
                    "repo": entered.repo,
                    "error": error.to_string(),
                }),
            };
            let _ = ctx.record(&record).await;
        }
        let record = match self
            .vcs
            .end_turn(self.head.clone(), self.since.clone())
            .await
        {
            Ok(snapshot) => {
                for observer in &self.observers {
                    observer(&snapshot);
                }
                self.since = Some(snapshot.commit_id.clone());
                serde_json::to_value(Link {
                    turn: *turn,
                    workspace: self.name.clone(),
                    commit_id: snapshot.commit_id,
                    change_id: snapshot.change_id,
                    changed: !snapshot.paths.is_empty(),
                    from: None,
                    snapshot: true,
                    repo: None,
                })
                .unwrap_or_default()
            }
            // Not fatal to the run: a turn without a link cannot be
            // forked from.
            Err(error) => serde_json::json!({
                "turn": turn,
                "error": error.to_string(),
            }),
        };
        let _ = ctx.record(&record).await;
    }

    /// Asks once for uncommitted work to be committed, in the home and
    /// in each repository the run entered.
    async fn before_stop(
        &mut self,
        _message: &AssistantMessage,
        _ctx: &PluginCtx,
    ) -> Result<StopDecision, PluginError> {
        if self.held {
            return Ok(StopDecision::Stop);
        }
        let mut paths = self.vcs.working_copy().await?.paths;
        let mut elsewhere = false;
        for entered in self.entered.all() {
            let there = entered.vcs().working_copy().await?.paths;
            elsewhere |= !there.is_empty();
            paths.extend(
                there
                    .into_iter()
                    .map(|path| format!("@{}/{path}", entered.name)),
            );
        }
        if paths.is_empty() {
            return Ok(StopDecision::Stop);
        }
        self.held = true;
        let there = if elsewhere {
            format!(" {COMMIT_THERE}")
        } else {
            String::new()
        };
        Ok(StopDecision::Continue(format!(
            "{COMMIT_FIRST} Uncommitted: {}.{there}",
            paths.join(", ")
        )))
    }

    /// Commits what the run left uncommitted, with a message its model
    /// writes, so no work stays outside a change.
    async fn finish(&mut self, run: &FinishedRun<'_>, ctx: &PluginCtx) {
        // A run that failed or was cancelled is not done: its work stays
        // as it is, for the person to look at.
        if !matches!(run.stop, StopReason::Stop | StopReason::Limit(_)) {
            return;
        }
        // The finish hook cannot change the run's terminal status. Keep
        // the failure durable and visible to the caller instead of treating
        // a failed commit as a successful handoff.
        if let Err(error) =
            self.commit_pending(&self.vcs, self.head.clone(), ctx).await
        {
            let error = error.to_string();
            *self.finalization_error.lock().expect("not poisoned") =
                Some(error.clone());
            let _ = ctx
                .record(&serde_json::json!({
                    "workspace": self.name,
                    "finalization_error": error,
                }))
                .await;
        }
        // Each repository the run entered on its own: one that fails
        // keeps its error, and the others still commit.
        for entered in self.entered.all() {
            let head = Head::Run(ctx.run.clone());
            let Err(error) =
                self.commit_pending(entered.vcs(), head, ctx).await
            else {
                continue;
            };
            let error = error.to_string();
            *entered
                .workspace
                .finalization_error
                .lock()
                .expect("not poisoned") = Some(error.clone());
            let _ = ctx
                .record(&serde_json::json!({
                    "workspace": self.name,
                    "repo": entered.repo,
                    "repository": entered.name,
                    "finalization_error": error,
                }))
                .await;
        }
    }
}

/// What `vcs_land` answers on a sub-agent, which lands as it ends.
pub const SUB_AGENTS_DO_NOT_LAND: &str = "A sub-agent's commits land on its \
    caller when it ends, so it has nothing to propose: commit with \
    `vcs_commit`, then answer.";

/// A run's workspace as the kernel asks it ([`kernel::RunWorkspace`]):
/// its [`RunWorkspace`], for a run of its kind, whose turns its
/// [`TurnHooks`] hear. Clones share what they learn of the run.
#[derive(Clone)]
pub struct JjRunWorkspace {
    workspace: RunWorkspace,
    kind: RunKind,
    identity: Identity,
    turns: TurnHooks,
}

impl fmt::Debug for JjRunWorkspace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JjRunWorkspace")
            .field("workspace", &self.workspace)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl JjRunWorkspace {
    /// The workspace `name` in `checkout`, for a run of `kind`, with
    /// commits by `identity`.
    pub fn new(
        checkout: Checkout,
        name: impl Into<String>,
        kind: RunKind,
        identity: Identity,
    ) -> Result<Self, VcsError> {
        let turns = TurnHooks::default();
        let workspace = {
            let turns_on_turn = turns.clone();
            let turns_on_commit = turns.clone();
            RunWorkspace::new(checkout, name, identity.clone())?
                .on_turn(move |turn| {
                    turns_on_turn.turned(&TurnCommit {
                        change_id: turn.change_id.clone(),
                        paths: turn.paths.clone(),
                    })
                })
                .on_commit(move |committed| {
                    turns_on_commit.committed(&TurnCommit {
                        change_id: committed.change_id.clone(),
                        paths: committed.paths.clone(),
                    })
                })
        };
        Ok(Self {
            workspace,
            kind,
            identity,
            turns,
        })
    }

    /// Starts the run on `commit` ([`RunWorkspace::with_base`]).
    pub fn with_base(mut self, commit: impl Into<String>) -> Self {
        self.workspace = self.workspace.with_base(commit);
        self
    }

    /// The workspace's plugin.
    pub fn workspace(&self) -> &RunWorkspace {
        &self.workspace
    }
}

impl kernel::RunWorkspace for JjRunWorkspace {
    fn name(&self) -> &str {
        self.workspace.name()
    }

    fn dir(&self) -> PathBuf {
        self.workspace.dir()
    }

    fn turns(&self) -> TurnHooks {
        self.turns.clone()
    }

    /// A chat proposes its landing with `vcs_land`; a sub-agent declares
    /// it all the same, refusing, so every run's tools match and read
    /// each other's prompt cache (ADR 0022).
    fn agent_plugins(&self) -> Vec<Box<dyn Plugin>> {
        let turns = self.turns.clone();
        let tools = VcsPlugin::new(self.workspace.vcs().clone())
            .reaching(self.workspace.entered().clone())
            .claiming_run()
            .on_commit(move |commit| turns.committed(commit));
        let tools = match self.kind {
            RunKind::Chat => tools.landing(),
            RunKind::SubAgent => tools.refusing_landing(SUB_AGENTS_DO_NOT_LAND),
        };
        vec![Box::new(tools), Box::new(self.workspace.clone())]
    }

    fn set_home_name(&self, name: &str) {
        self.workspace.entered().set_home_name(name);
    }

    /// `other` must be jj's own: a workspace of another VCS is refused.
    fn enter<'a>(
        &'a self,
        repo: &'a str,
        name: &'a str,
        other: Arc<dyn kernel::RunWorkspace>,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            let Some(other) = other.as_any().downcast_ref::<Self>() else {
                anyhow::bail!(
                    "the run's workspace in {name} is not a jj workspace"
                );
            };
            self.workspace
                .enter(repo, name, other.workspace.clone())
                .await
        })
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn conflicts(&self) -> HostFuture<'_, anyhow::Result<Vec<String>>> {
        Box::pin(async move { Ok(self.workspace.vcs().conflicts().await?) })
    }

    /// Refuses while `@` holds changes, or new files too large to keep:
    /// the sub-agent could not see them.
    fn fork_child(
        &self,
        name: String,
    ) -> HostFuture<'_, Result<ChildWorkspace, String>> {
        Box::pin(async move {
            let working_copy = self
                .workspace
                .vcs()
                .working_copy()
                .await
                .map_err(|error| error.to_string())?;
            if !working_copy.too_large.is_empty() {
                return Err(VcsError::UntrackedLarge(
                    working_copy
                        .too_large
                        .iter()
                        .map(|file| file.path.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                )
                .to_string());
            }
            if !working_copy.paths.is_empty() {
                return Err(VcsError::Uncommitted(
                    working_copy.paths.join(", "),
                )
                .to_string());
            }
            let base = working_copy.head;
            let child = Self::new(
                self.workspace.checkout().clone(),
                name,
                RunKind::SubAgent,
                self.identity.clone(),
            )
            .map_err(|error| error.to_string())?
            .with_base(base.clone());
            Ok(ChildWorkspace {
                workspace: Arc::new(child),
                base,
            })
        })
    }

    /// A normal or limited outcome does not prove the finish hook
    /// committed everything, so it is checked through jj-lib before any
    /// landing, abandonment or workspace deletion.
    fn unlandable(&self) -> HostFuture<'_, Option<String>> {
        Box::pin(async move {
            if let Some(error) = self.workspace.finalization_error() {
                return Some(error);
            }
            match self.workspace.vcs().working_copy().await {
                Ok(copy) if copy.is_committed() => None,
                Ok(copy) => Some(format!(
                    "uncommitted paths: {}; oversized untracked paths: {}",
                    copy.paths.join(", "),
                    copy.too_large
                        .iter()
                        .map(|file| file.path.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                )),
                Err(error) => Some(error.to_string()),
            }
        })
    }

    fn keep_work<'a>(
        &'a self,
        run: &'a RunId,
        base: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<String>>> {
        Box::pin(async move {
            let (base, name, head) = (
                base.to_owned(),
                self.workspace.name().to_owned(),
                Head::Run(run.clone()),
            );
            let changes = self
                .workspace
                .checkout()
                .run(move |p| {
                    let changes = match p.head(&head)? {
                        Some(head) => p.changes_between(&base, &head)?,
                        None => Vec::new(),
                    };
                    if let Some(name) = crate::RunWorkspaceName::new(&name) {
                        p.forget_workspace(&name)?;
                    }
                    Ok::<_, VcsError>(changes)
                })
                .await?;
            Ok(changes.into_iter().map(|c| c.change_id).collect())
        })
    }

    fn drop_work<'a>(
        &'a self,
        run: &'a RunId,
        base: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            let (base, name, head) = (
                base.to_owned(),
                self.workspace.name().to_owned(),
                Head::Run(run.clone()),
            );
            self.workspace
                .checkout()
                .run(move |p| {
                    if let Some(wc) = p.workspace_head(&name)? {
                        p.abandon_between(&base, &wc)?;
                    }
                    if let Some(name) = crate::RunWorkspaceName::new(&name) {
                        p.forget_workspace(&name)?;
                    }
                    p.remove_head(&head)?;
                    Ok::<_, VcsError>(())
                })
                .await?;
            Ok(())
        })
    }

    fn tree_reader(&self) -> Option<Arc<dyn kernel::RepoTreeReader>> {
        Some(Arc::new(JjTreeReader(self.workspace.vcs.clone())))
    }
}

/// Zero-copy read-only [`kernel::RepoTreeReader`] backed by [`Vcs`].
struct JjTreeReader(Vcs);

impl kernel::RepoTreeReader for JjTreeReader {
    fn list_files<'a>(
        &'a self,
        prefix: Option<&'a str>,
        rev: Option<&'a str>,
        limit: usize,
    ) -> HostFuture<'a, Result<kernel::RepoFileList, String>> {
        let vcs = self.0.clone();
        let prefix = prefix.map(str::to_owned);
        let rev = rev.map(str::to_owned);
        Box::pin(async move {
            vcs.call(move |worker| {
                Ok::<_, VcsError>(crate::ops::tree_list_files(
                    worker,
                    prefix.as_deref(),
                    rev.as_deref(),
                    limit,
                ))
            })
            .await
            .map_err(|e| e.to_string())?
        })
    }

    fn read_file<'a>(
        &'a self,
        path: &'a str,
        start_line: Option<usize>,
        end_line: Option<usize>,
        rev: Option<&'a str>,
    ) -> HostFuture<'a, Result<kernel::RepoFileSlice, String>> {
        let vcs = self.0.clone();
        let path = path.to_owned();
        let rev = rev.map(str::to_owned);
        Box::pin(async move {
            vcs.call(move |worker| {
                Ok::<_, VcsError>(crate::ops::tree_read_file(
                    worker,
                    &path,
                    start_line,
                    end_line,
                    rev.as_deref(),
                ))
            })
            .await
            .map_err(|e| e.to_string())?
        })
    }
}
