//! [`RunWorkspace`]: a run's own jj workspace in a [`CheckoutRepo`]
//! (`docs/reference/vcs.md`, "Runs and turns").
//!
//! Start on trunk, or recover this session's own last turn from a
//! persisted snapshot. The model commits with `vcs_commit`. Each turn
//! records a [`Checkpoint`] to the exact commit and reports changed paths
//! through [`RunWorkspace::on_turn`]. Before a normal stop the model
//! gets one chance to commit. If there is still work, request a final
//! description and keep any failure with the session.
//!
//! A run may be allowed into other repositories of its project (ADR
//! 0075). Its workspace in the one it started in, its home, keeps those
//! it entered ([`RunWorkspace::enter`]): each turn snapshots and links
//! them too, the run's end commits what is left there, and the tools
//! reach them by name.
//!
//! [`JjRunWorkspace`] is a run's workspace as the kernel asks it
//! ([`kernel::RunWorkspace`]): the plugin and its tools.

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
    TurnCommit,
    TurnHooks,
    registry::HostFuture,
    vcs::{self as kernel, VCS},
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

/// A snapshot of `@` at a fixed commit. Its change id moves on the next edit.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Checkpoint {
    pub turn: u32,
    pub commit_id: String,
    pub repo: Option<String>,
}

/// The only records written by the workspace plugin.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub enum WorkspaceEntry {
    Snapshot(Checkpoint),
    SnapshotFailed {
        turn: u32,
        repo: Option<String>,
        error: String,
    },
    CommitFailed {
        repo: Option<String>,
        error: String,
    },
}

impl WorkspaceEntry {
    async fn save(self, ctx: &PluginCtx) {
        if let Err(error) = ctx.record(&self).await {
            eprintln!(
                "heiko-vcs: could not record workspace state for {}: {error}",
                ctx.run
            );
        }
    }
}

fn saved_snapshot(
    records: &[serde_json::Value],
) -> Result<Option<String>, PluginError> {
    use serde::Deserialize as _;
    for record in records.iter().rev() {
        if let WorkspaceEntry::Snapshot(Checkpoint {
            commit_id,
            repo: None,
            ..
        }) =
            WorkspaceEntry::deserialize(record).map_err(PluginError::other)?
        {
            return Ok(Some(commit_id));
        }
    }
    Ok(None)
}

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
    /// The run the workspace serves, once it has started.
    run: Arc<Mutex<Option<RunId>>>,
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
            run: Arc::default(),
            entered: EnteredRepos::default(),
        })
    }

    /// The head `run`'s commits move: its own.
    pub fn head_of(&self, run: &RunId) -> Head {
        Head::Run(run.clone())
    }

    /// The run this workspace serves, once it has started.
    pub fn run(&self) -> Option<RunId> {
        self.run.lock().expect("not poisoned").clone()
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
        VCS.name()
    }

    async fn start(
        &self,
        plan: &mut RunPlan,
        ctx: &PluginCtx,
    ) -> Result<Box<dyn PluginRun>, PluginError> {
        *self.run.lock().expect("not poisoned") = Some(ctx.run.clone());
        let saved = saved_snapshot(plan.records())?;
        let name = self.name.clone();
        let run_id = ctx.run.clone();
        let since =
            self.checkout
                .run(move |checkout| {
                    let trunk = checkout.trunk()?;
                    match &saved {
                        Some(commit) => checkout
                            .add_workspace_from_snapshot(&name, commit)?,
                        None => checkout.add_workspace(&name, &trunk)?,
                    };
                    checkout.set_run_base_if_absent(&run_id, &trunk)?;
                    checkout.workspace_head(&name).map(|head| head.or(saved))
                })
                .await?;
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
            observers: self.observers.clone(),
            commit_observers: self.commit_observers.clone(),
            model: plan.model().to_owned(),
            task: plan.input.clone(),
            since,
            held: false,
            head: self.head_of(&ctx.run),
            entered: self.entered.clone(),
        }))
    }
}

struct Turns {
    vcs: Vcs,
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
    /// The other repositories the run works in.
    entered: EnteredRepos,
}

fn too_large_paths(files: &[crate::TooLarge]) -> String {
    files
        .iter()
        .map(|file| file.path.as_str())
        .collect::<Vec<_>>()
        .join(", ")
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
            return Err(VcsError::UntrackedLarge(too_large_paths(
                &working_copy.too_large,
            ))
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

    async fn record_turn_end(
        &self,
        vcs: &Vcs,
        head: Head,
        since: Option<String>,
        turn: u32,
        repo: Option<&str>,
        ctx: &PluginCtx,
    ) -> Option<TurnSnapshot> {
        let repo = repo.map(str::to_owned);
        match vcs.end_turn(head, since).await {
            Ok(snapshot) => {
                WorkspaceEntry::Snapshot(Checkpoint {
                    turn,
                    commit_id: snapshot.commit_id.clone(),
                    repo,
                })
                .save(ctx)
                .await;
                Some(snapshot)
            }
            Err(error) => {
                WorkspaceEntry::SnapshotFailed {
                    turn,
                    repo,
                    error: error.to_string(),
                }
                .save(ctx)
                .await;
                None
            }
        }
    }

    async fn commit_or_record_failure(
        &self,
        vcs: &Vcs,
        head: Head,
        repo: Option<&str>,
        ctx: &PluginCtx,
    ) {
        if let Err(error) = self.commit_pending(vcs, head, ctx).await {
            WorkspaceEntry::CommitFailed {
                repo: repo.map(str::to_owned),
                error: error.to_string(),
            }
            .save(ctx)
            .await;
        }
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
            if let Some(snapshot) = self
                .record_turn_end(
                    entered.vcs(),
                    Head::Run(ctx.run.clone()),
                    since,
                    *turn,
                    Some(&entered.repo),
                    ctx,
                )
                .await
            {
                *entered.since.lock().expect("not poisoned") =
                    Some(snapshot.commit_id);
            }
        }
        if let Some(snapshot) = self
            .record_turn_end(
                &self.vcs,
                self.head.clone(),
                self.since.clone(),
                *turn,
                None,
                ctx,
            )
            .await
        {
            for observer in &self.observers {
                observer(&snapshot);
            }
            self.since = Some(snapshot.commit_id);
        }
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
        self.commit_or_record_failure(&self.vcs, self.head.clone(), None, ctx)
            .await;
        // Each repository the run entered on its own: one that fails
        // keeps its error, and the others still commit.
        for entered in self.entered.all() {
            self.commit_or_record_failure(
                entered.vcs(),
                Head::Run(ctx.run.clone()),
                Some(&entered.repo),
                ctx,
            )
            .await;
        }
    }
}

/// A run's workspace as the kernel asks it ([`kernel::RunWorkspace`]):
/// its [`RunWorkspace`], whose turns its
/// [`TurnHooks`] hear. Clones share what they learn of the run.
#[derive(Clone)]
pub struct JjRunWorkspace {
    workspace: RunWorkspace,
    turns: TurnHooks,
}

impl fmt::Debug for JjRunWorkspace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JjRunWorkspace")
            .field("workspace", &self.workspace)
            .finish_non_exhaustive()
    }
}

impl JjRunWorkspace {
    /// The workspace `name` in `checkout`, with
    /// commits by `identity`.
    pub fn new(
        checkout: Checkout,
        name: impl Into<String>,
        identity: Identity,
    ) -> Result<Self, VcsError> {
        let turns = TurnHooks::default();
        let workspace = {
            let turns_on_turn = turns.clone();
            let turns_on_commit = turns.clone();
            RunWorkspace::new(checkout, name, identity)?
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
        Ok(Self { workspace, turns })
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

    fn agent_plugins(&self) -> Vec<Box<dyn Plugin>> {
        let turns = self.turns.clone();
        let tools = VcsPlugin::new(self.workspace.vcs().clone())
            .reaching(self.workspace.entered().clone())
            .claiming_run()
            .on_commit(move |commit| turns.committed(commit));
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

    fn tree_source(&self) -> Option<Arc<dyn kernel::RepoTreeSource>> {
        Some(Arc::new(self.workspace.vcs.clone()))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::saved_snapshot;

    #[test]
    fn restore_uses_the_last_completed_snapshot() {
        let records = [
            json!({"Snapshot":{"turn":1,"commit_id":"a1"}}),
            json!({"Snapshot":{"turn":2,"commit_id":"b2"}}),
            json!({"SnapshotFailed":{"turn":3,"error":"snapshot interrupted"}}),
            json!({"CommitFailed":{"error":"cannot commit"}}),
        ];
        assert_eq!(saved_snapshot(&records).unwrap().as_deref(), Some("b2"));
        assert_eq!(saved_snapshot(&records[2..]).unwrap(), None);
        assert_eq!(saved_snapshot(&[]).unwrap(), None);
    }

    #[test]
    fn corrupt_snapshots_cannot_silently_move_a_session_backwards() {
        let records = [
            json!({"Snapshot":{"turn":1,"commit_id":"a1"}}),
            json!({"Snapshot":{"turn":2}}),
        ];
        assert!(saved_snapshot(&records).is_err());
    }
}
