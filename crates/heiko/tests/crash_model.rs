//! heiko closing at any point of a multi-step write (ADR 0009, 0024, 0026),
//! against a model of what the person did: chats fork from main, a
//! top-level run (ADR 0076), take messages, land on it or are dropped,
//! main commits and hands work to sub-agents that land on it as they
//! end, and trunk takes what came upstream.
//!
//! Its `crash` rule closes heiko in the middle of one of those: the store
//! and the checkout stand behind a [`Fuse`] that lets a drawn number of
//! writes through, then fails that one and every write after it, as if
//! the process had died there. The host is dropped with its runtime, and
//! a new one opens the same store, checkout and plugin directories, and
//! starts as heiko does: it finishes what it can, lands what waits, and
//! brings in what came upstream. jj's operations are atomic, so the fuse
//! sits between them: after a landing's restack and before its record,
//! between forgetting a workspace and removing a head, and so on.
//! [`every_write_is_a_place_to_close`] walks every write of each step
//! the same way, one after the other.
//!
//! What a start must leave, whatever was cut:
//! - every message the person sent that a turn took is in its chat;
//! - every chat is open, landed or dropped, and the store's word on it
//!   and the checkout agree: a landed chat's commits are on main's line
//!   once (main's head), and its head is gone; a dropped one's are
//!   nowhere; an open one keeps its head;
//! - nothing lands twice, and no workspace serves two runs;
//! - a sub-agent that finished lands on main, or waits in its queue;
//! - the queue is what its records give, and a second start finds
//!   nothing to finish and shows the same;
//! - every chat open takes a message again, its tools working;
//! - the projects are what they were (ADR 0075): heiko lists two or
//!   three, of one to three repositories each, beside the one the
//!   chats land in, the person hides and renames them, removes a
//!   repository and moves one, and starts chats in any of them; after
//!   any close and start every repository is in exactly one project,
//!   the list is as the last change left it, and every run is still at
//!   home in the repository it started in.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use futures_util::{FutureExt as _, future::BoxFuture};
use hegel::{
    TestCase,
    generators::{self as gs, Generator as _},
};
use heiko_agent::{agent::Agent, event::RunEvent, tool::RunId};
use heiko_ai::{
    llm::{EventStream, Llm, LlmError, LlmSession},
    message::{Message, Timestamp},
    responses::request::Settings,
};
use heiko_store::{
    AgentCost,
    Backend,
    Entry,
    NewRun,
    PluginCost,
    RunKind,
    RunRecord,
    Status,
    Store,
    StoreError,
    Table,
    TurnUsage,
};
use heiko_testing::{git::git, scripted::ScriptedModel};
use heiko_ui::{
    accounts::Credentials,
    host::{
        DrainReport,
        Host,
        HostConfig,
        QUEUE_PLUGIN,
        queue::{Lane, Record},
    },
};
use heiko_ui_plugin::{
    ProjectId,
    registry::HostFuture,
    vcs::{
        After,
        Discard,
        ExtractToRunOutcome,
        FileDiff,
        Held,
        Land,
        Landing,
        LandingRecord,
        Link,
        MegamergeStatus,
        MoveToRunOutcome,
        MoveToRunPreflight,
        Newest,
        Owner,
        Remote,
        Replayed,
        Repository,
        RunSpec,
        RunWorkspace,
        StackChange,
        UpdateFromMainOutcome,
        Updated,
    },
};
use heiko_ui_state::{
    models::ModelChoice,
    view::{Ending, LANDING_RECORD},
};
use heiko_vcs_host::{Checkout, CheckoutRepo, Head, Identity, JjRepository};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::common::{
    LuauSettings as _,
    projects::{self, assert_one_project_each},
};

const REPO: &str = "repo";
/// How long a run, or a host settling, has before the test fails.
const WAIT: Duration = Duration::from_secs(60);
/// What a write fails with once heiko has closed.
const CLOSED: &str = "heiko closed";

/// Where heiko closes: the fuse lets `left` writes through, then fails
/// the next and every one after it. Disarmed, every write goes through.
#[derive(Default)]
struct Fuse(Mutex<FuseState>);

#[derive(Default)]
struct FuseState {
    left: Option<usize>,
    /// It blows at the write called this, after letting that many of
    /// them through.
    at: Option<(String, usize)>,
    /// The write it blew at.
    blown: Option<String>,
    /// The writes since it was armed.
    counted: usize,
}

impl Fuse {
    fn arm(&self, left: usize) {
        let mut state = self.0.lock().unwrap();
        state.left = Some(left);
        state.counted = 0;
    }

    /// Arms it to blow at the write `what`, once `skip` of them went
    /// through.
    fn arm_at(&self, what: &str, skip: usize) {
        self.0.lock().unwrap().at = Some((what.to_owned(), skip));
    }

    /// Disarms it: how many writes went through since it was armed.
    fn disarm(&self) -> usize {
        let mut state = self.0.lock().unwrap();
        state.left = None;
        state.counted
    }

    /// Resets the fuse for a simulated restart.
    fn reset(&self) {
        *self.0.lock().unwrap() = FuseState::default();
    }

    fn blown(&self) -> Option<String> {
        self.0.lock().unwrap().blown.clone()
    }

    /// A write, called `what`, about to happen.
    fn write(&self, what: &str) -> anyhow::Result<()> {
        let mut state = self.0.lock().unwrap();
        if state.blown.is_some() {
            anyhow::bail!(CLOSED);
        }
        state.counted += 1;
        if let Some((at, skip)) = &mut state.at
            && at == what
        {
            if *skip == 0 {
                state.blown = Some(what.to_owned());
                anyhow::bail!(CLOSED)
            }
            *skip -= 1;
        }
        match state.left {
            Some(0) => {
                state.blown = Some(what.to_owned());
                anyhow::bail!(CLOSED)
            }
            Some(left) => state.left = Some(left - 1),
            None => {}
        }
        Ok(())
    }
}

/// The store behind a [`Fuse`]: reads always go through.
#[derive(Clone)]
struct FusedStore {
    inner: Store,
    fuse: Arc<Fuse>,
}

impl std::fmt::Debug for FusedStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FusedStore")
    }
}

impl FusedStore {
    fn write(&self, what: &str) -> heiko_store::Result<()> {
        self.fuse
            .write(what)
            .map_err(|_| StoreError::Database(CLOSED.into()))
    }
}

#[async_trait]
impl Backend for FusedStore {
    async fn query(
        &self,
        sql: &str,
        limit: usize,
    ) -> heiko_store::Result<Table> {
        self.inner.query(sql, limit).await
    }

    async fn create_run(&self, run: &NewRun<'_>) -> heiko_store::Result<()> {
        self.write("create_run")?;
        self.inner.create_run(run).await
    }

    async fn append_charged(
        &self,
        run: &str,
        entries: &[Entry],
        usage: TurnUsage,
        plugins: &[(&str, TurnUsage)],
    ) -> heiko_store::Result<i64> {
        let what = match entries {
            [Entry::Plugin { plugin, .. }, ..] => format!("record {plugin}"),
            [Entry::Message { role, .. }, ..] => format!("message {role}"),
            _ => "entries".to_owned(),
        };
        self.write(&what)?;
        self.inner
            .append_charged(run, entries, usage, plugins)
            .await
    }

    async fn append_idle(
        &self,
        run: &str,
        entries: &[Entry],
        usage: TurnUsage,
        plugins: &[(&str, TurnUsage)],
    ) -> heiko_store::Result<i64> {
        self.write("idle entries")?;
        self.inner.append_idle(run, entries, usage, plugins).await
    }

    async fn plugin_costs(
        &self,
        run: &str,
    ) -> heiko_store::Result<Vec<PluginCost>> {
        self.inner.plugin_costs(run).await
    }

    async fn charge_plugin(
        &self,
        plugin: &str,
        usage: TurnUsage,
    ) -> heiko_store::Result<()> {
        self.write("charge_plugin")?;
        self.inner.charge_plugin(plugin, usage).await
    }

    async fn plugin_spend(
        &self,
        since: &str,
    ) -> heiko_store::Result<Vec<(String, f64)>> {
        self.inner.plugin_spend(since).await
    }

    async fn transcript(&self, run: &str) -> heiko_store::Result<Vec<Entry>> {
        self.inner.transcript(run).await
    }

    async fn first_prompt(
        &self,
        run: &str,
    ) -> heiko_store::Result<Option<String>> {
        self.inner.first_prompt(run).await
    }

    async fn timeline(&self, run: &str) -> heiko_store::Result<Vec<Entry>> {
        self.inner.timeline(run).await
    }

    async fn records(
        &self,
        run: &str,
        plugin: &str,
    ) -> heiko_store::Result<Vec<String>> {
        self.inner.records(run, plugin).await
    }

    async fn finish_run(
        &self,
        run: &str,
        status: Status,
        result: Option<&str>,
        error: Option<&str>,
    ) -> heiko_store::Result<()> {
        self.write("finish_run")?;
        self.inner.finish_run(run, status, result, error).await
    }

    async fn interrupt_running(&self) -> heiko_store::Result<Vec<String>> {
        self.write("interrupt_running")?;
        self.inner.interrupt_running().await
    }

    async fn set_title(
        &self,
        run: &str,
        title: &str,
    ) -> heiko_store::Result<()> {
        self.write("set_title")?;
        self.inner.set_title(run, title).await
    }

    async fn set_ending(
        &self,
        run: &str,
        ending: &str,
    ) -> heiko_store::Result<()> {
        self.write("set_ending")?;
        self.inner.set_ending(run, ending).await
    }

    async fn set_megamerge_excluded(
        &self,
        run: &str,
        excluded: bool,
    ) -> heiko_store::Result<()> {
        self.write("set_megamerge_excluded")?;
        self.inner.set_megamerge_excluded(run, excluded).await
    }

    async fn reopen_run(
        &self,
        run: &str,
        model: &str,
    ) -> heiko_store::Result<RunRecord> {
        self.write("reopen_run")?;
        self.inner.reopen_run(run, model).await
    }

    async fn subagents(
        &self,
        parent: &str,
    ) -> heiko_store::Result<Vec<RunRecord>> {
        self.inner.subagents(parent).await
    }

    async fn run(&self, run: &str) -> heiko_store::Result<Option<RunRecord>> {
        self.inner.run(run).await
    }

    async fn recent_runs(
        &self,
        limit: u32,
    ) -> heiko_store::Result<Vec<RunRecord>> {
        self.inner.recent_runs(limit).await
    }

    async fn retained_runs(&self) -> heiko_store::Result<Vec<RunRecord>> {
        self.inner.retained_runs().await
    }

    async fn retention_entries(
        &self,
        run: &str,
    ) -> heiko_store::Result<Vec<(i64, String)>> {
        self.inner.retention_entries(run).await
    }

    async fn plugin_entries(
        &self,
        run: &str,
        plugin: &str,
    ) -> heiko_store::Result<Vec<(i64, String)>> {
        self.inner.plugin_entries(run, plugin).await
    }

    async fn plugin_entries_everywhere(
        &self,
        plugin: &str,
    ) -> heiko_store::Result<Vec<(String, String)>> {
        self.inner.plugin_entries_everywhere(plugin).await
    }

    async fn workflow_cost(
        &self,
        workflow: &str,
    ) -> heiko_store::Result<Vec<AgentCost>> {
        self.inner.workflow_cost(workflow).await
    }

    async fn tokens_since(
        &self,
        runs: &[String],
        since: &str,
    ) -> heiko_store::Result<u64> {
        self.inner.tokens_since(runs, since).await
    }
}

/// The checkout behind a [`Fuse`], as the kernel asks it: each call that
/// changes it is a write, one jj job of its own or a few.
struct FusedRepository {
    inner: Arc<dyn Repository>,
    fuse: Arc<Fuse>,
}

/// A call refused because heiko closed.
fn closed<'a, T: Send + 'a>(
    error: anyhow::Error,
) -> HostFuture<'a, anyhow::Result<T>> {
    Box::pin(async move { Err(error) })
}

impl Repository for FusedRepository {
    fn main_workspace(&self) -> &str {
        self.inner.main_workspace()
    }

    fn workspace_dir(&self, name: &str) -> PathBuf {
        self.inner.workspace_dir(name)
    }

    fn root(&self) -> &Path {
        self.inner.root()
    }

    fn trunk_name(&self) -> HostFuture<'_, anyhow::Result<String>> {
        self.inner.trunk_name()
    }

    fn run_head<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Option<String>>> {
        self.inner.run_head(run)
    }

    fn current(
        &self,
        links: Vec<Link>,
    ) -> HostFuture<'_, anyhow::Result<Vec<Link>>> {
        self.inner.current(links)
    }

    fn diff<'a>(
        &'a self,
        from: &'a str,
        to: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<FileDiff>>> {
        self.inner.diff(from, to)
    }

    fn update(&self, from: Remote) -> HostFuture<'_, anyhow::Result<Updated>> {
        match self.fuse.write("update") {
            Ok(()) => self.inner.update(from),
            Err(error) => closed(error),
        }
    }

    fn replay_run<'a>(
        &'a self,
        run: &'a RunId,
        after: Option<After>,
    ) -> HostFuture<'a, anyhow::Result<Replayed>> {
        self.inner.replay_run(run, after)
    }

    fn push_branch(
        &self,
        to: Remote,
        branch: String,
        expected: Option<String>,
        head: String,
    ) -> HostFuture<'_, anyhow::Result<String>> {
        match self.fuse.write("push_branch") {
            Ok(()) => self.inner.push_branch(to, branch, expected, head),
            Err(error) => closed(error),
        }
    }

    fn workspaces(&self) -> HostFuture<'_, anyhow::Result<Vec<String>>> {
        self.inner.workspaces()
    }

    fn catch_up<'a>(
        &'a self,
        workspace: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        match self.fuse.write("catch_up") {
            Ok(()) => self.inner.catch_up(workspace),
            Err(error) => closed(error),
        }
    }

    fn conflicts<'a>(
        &'a self,
        workspace: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<String>>> {
        self.inner.conflicts(workspace)
    }

    // A run's own workspace and what it does in it go straight to the
    // checkout, as before the slot: the fuse stands only between the
    // kernel and the checkout.
    fn run_workspace(
        &self,
        spec: RunSpec,
    ) -> HostFuture<'_, anyhow::Result<Arc<dyn RunWorkspace>>> {
        self.inner.run_workspace(spec)
    }

    fn newest<'a>(
        &'a self,
        run: &'a RunId,
        workspace: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Newest>> {
        self.inner.newest(run, workspace)
    }

    fn ready_workspace<'a>(
        &'a self,
        name: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        match self.fuse.write("ready_workspace") {
            Ok(()) => self.inner.ready_workspace(name),
            Err(error) => closed(error),
        }
    }

    fn ready_fork_workspace<'a>(
        &'a self,
        name: &'a str,
        parent_run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        match self.fuse.write("ready_fork_workspace") {
            Ok(()) => self.inner.ready_fork_workspace(name, parent_run),
            Err(error) => closed(error),
        }
    }

    fn land(&self, land: Land) -> HostFuture<'_, anyhow::Result<Landing>> {
        // Only a landing that lands writes.
        if land.confirm
            && let Err(error) = self.fuse.write("land")
        {
            return closed(error);
        }
        self.inner.land(land)
    }

    fn landed<'a>(
        &'a self,
        child: &'a str,
    ) -> HostFuture<'a, anyhow::Result<heiko_ui_plugin::vcs::LandingLookup>>
    {
        self.inner.landed(child)
    }

    fn clear_landing_receipt<'a>(
        &'a self,
        child: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        match self.fuse.write("clear_landing_receipt") {
            Ok(()) => self.inner.clear_landing_receipt(child),
            Err(error) => closed(error),
        }
    }

    fn forget_workspaces(
        &self,
        names: Vec<String>,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        match self.fuse.write("forget_workspaces") {
            Ok(()) => self.inner.forget_workspaces(names),
            Err(error) => closed(error),
        }
    }

    fn forget_run<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        match self.fuse.write("forget_run") {
            Ok(()) => self.inner.forget_run(run),
            Err(error) => closed(error),
        }
    }

    fn discard(&self, discard: Discard) -> HostFuture<'_, anyhow::Result<()>> {
        match self.fuse.write("discard") {
            Ok(()) => self.inner.discard(discard),
            Err(error) => closed(error),
        }
    }

    fn held(&self) -> HostFuture<'_, anyhow::Result<Held>> {
        self.inner.held()
    }

    fn sweep(
        &self,
        owners: Vec<Owner>,
        held: Held,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        match self.fuse.write("sweep") {
            Ok(()) => self.inner.sweep(owners, held),
            Err(error) => closed(error),
        }
    }

    fn trunk(&self) -> HostFuture<'_, anyhow::Result<String>> {
        self.inner.trunk()
    }

    fn files_under<'a>(
        &'a self,
        commit: &'a str,
        prefix: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<(String, Vec<u8>)>>> {
        self.inner.files_under(commit, prefix)
    }

    fn description_of<'a>(
        &'a self,
        commit: &'a str,
    ) -> HostFuture<'a, anyhow::Result<String>> {
        self.inner.description_of(commit)
    }

    fn change_id_of<'a>(
        &'a self,
        commit: &'a str,
    ) -> HostFuture<'a, anyhow::Result<String>> {
        self.inner.change_id_of(commit)
    }

    fn commit_folder_on_trunk<'a>(
        &'a self,
        folder: &'a str,
        files: &'a [(String, Vec<u8>)],
        description: &'a str,
    ) -> HostFuture<'a, anyhow::Result<String>> {
        match self.fuse.write("commit_folder_on_trunk") {
            Ok(()) => {
                self.inner
                    .commit_folder_on_trunk(folder, files, description)
            }
            Err(error) => closed(error),
        }
    }

    fn refresh_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>> {
        match self.fuse.write("refresh_megamerge") {
            Ok(()) => self.inner.refresh_megamerge(project, dir, included_runs),
            Err(error) => closed(error),
        }
    }

    fn snapshot_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>> {
        self.inner.snapshot_megamerge(project, dir, included_runs)
    }

    fn resolve_megamerge_from_working_copy(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
        paths: Vec<String>,
        choice: Option<heiko_ui_plugin::vcs::ManualConflictChoice>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>> {
        match self.fuse.write("resolve_megamerge_from_working_copy") {
            Ok(()) => self.inner.resolve_megamerge_from_working_copy(
                project,
                dir,
                included_runs,
                paths,
                choice,
            ),
            Err(error) => closed(error),
        }
    }

    fn discard_megamerge_edits(
        &self,
        project: ProjectId,
        dir: PathBuf,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<MegamergeStatus>> {
        match self.fuse.write("discard_megamerge_edits") {
            Ok(()) => {
                self.inner
                    .discard_megamerge_edits(project, dir, included_runs)
            }
            Err(error) => closed(error),
        }
    }

    fn preflight_move_to_run(
        &self,
        project: ProjectId,
        dir: PathBuf,
        target_run: RunId,
        included_runs: Vec<RunId>,
        pinned: Option<heiko_ui_plugin::vcs::PinnedPatch>,
    ) -> HostFuture<'_, anyhow::Result<MoveToRunPreflight>> {
        self.inner.preflight_move_to_run(
            project,
            dir,
            target_run,
            included_runs,
            pinned,
        )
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
        pinned: Option<heiko_ui_plugin::vcs::PinnedPatch>,
    ) -> HostFuture<'_, anyhow::Result<MoveToRunOutcome>> {
        match self.fuse.write("move_megamerge_to_run") {
            Ok(()) => self.inner.move_megamerge_to_run(
                project,
                dir,
                target_run,
                target_run_dir,
                message,
                included_runs,
                pinned,
            ),
            Err(error) => closed(error),
        }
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
        pinned: Option<heiko_ui_plugin::vcs::PinnedPatch>,
    ) -> HostFuture<'_, anyhow::Result<ExtractToRunOutcome>> {
        match self.fuse.write("extract_megamerge_to_new_run") {
            Ok(()) => self.inner.extract_megamerge_to_new_run(
                project,
                dir,
                new_run,
                new_workspace_name,
                new_workspace_dir,
                message,
                included_runs,
                pinned,
            ),
            Err(error) => closed(error),
        }
    }

    fn update_megamerge_from_main(
        &self,
        project: ProjectId,
        dir: PathBuf,
        idle_runs: Vec<RunId>,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<UpdateFromMainOutcome>> {
        match self.fuse.write("update_megamerge_from_main") {
            Ok(()) => self.inner.update_megamerge_from_main(
                project,
                dir,
                idle_runs,
                included_runs,
            ),
            Err(error) => closed(error),
        }
    }

    fn rebase_run_onto_main(
        &self,
        project: ProjectId,
        dir: PathBuf,
        run: RunId,
        included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<(Vec<String>, MegamergeStatus)>> {
        match self.fuse.write("rebase_run_onto_main") {
            Ok(()) => self.inner.rebase_run_onto_main(
                project,
                dir,
                run,
                included_runs,
            ),
            Err(error) => closed(error),
        }
    }

    fn detach_run_from_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
        dropping_run: RunId,
        remaining_included_runs: Vec<RunId>,
    ) -> HostFuture<'_, anyhow::Result<Option<MegamergeStatus>>> {
        match self.fuse.write("detach_run_from_megamerge") {
            Ok(()) => self.inner.detach_run_from_megamerge(
                project,
                dir,
                dropping_run,
                remaining_included_runs,
            ),
            Err(error) => closed(error),
        }
    }

    fn forget_megamerge(
        &self,
        project: ProjectId,
        dir: PathBuf,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        match self.fuse.write("forget_megamerge") {
            Ok(()) => self.inner.forget_megamerge(project, dir),
            Err(error) => closed(error),
        }
    }
}

/// What the model answers, read from the turn's message: `«write f»`
/// writes and commits `f` in [`REPO`], `«write f in r»` in `r`, `«spawn
/// f»` hands writing `f` to a sub-agent; anything else, heiko's own
/// messages included, is answered in words. A file is written by its
/// repository's name (`@r/f`): a chat has every repository of its
/// project mounted (ADR 0076), main and sub-agents work in theirs.
#[derive(Debug, Clone, PartialEq)]
enum Reply {
    Text,
    /// The file, and the repository it goes in.
    Write(String, String),
    Commit(String),
    Spawn(String),
}

/// The marker `«verb arg»` in `text`.
fn marker(text: &str) -> Option<(&str, &str)> {
    let start = text.find('«')? + '«'.len_utf8();
    let end = start + text[start..].find('»')?;
    text[start..end].split_once(' ')
}

/// The reply to `transcript`, by the message its turn started with and
/// how many replies the turn has had.
fn reply(transcript: &[Message]) -> Reply {
    let Some(at) = transcript
        .iter()
        .rposition(|message| matches!(message, Message::User(_)))
    else {
        return Reply::Text;
    };
    let Message::User(user) = &transcript[at] else {
        unreachable!()
    };
    let text = user.content.text();
    let step = transcript[at..]
        .iter()
        .filter(|message| matches!(message, Message::Assistant(_)))
        .count();
    // heiko's reports quote the sub-agents' tasks.
    if text.contains("from heiko") {
        return Reply::Text;
    }
    // Held for files a turn cut off left: committed.
    if let Some((_, files)) = text.split_once("Uncommitted: ") {
        return match step {
            0 => Reply::Commit(files.trim().trim_end_matches('.').to_owned()),
            _ => Reply::Text,
        };
    }
    match (marker(&text), step) {
        (Some(("write", file)), 0) => {
            let (file, repo) = file.split_once(" in ").unwrap_or((file, REPO));
            Reply::Write(file.to_owned(), repo.to_owned())
        }
        (Some(("write", file)), 1) => {
            let (file, _) = file.split_once(" in ").unwrap_or((file, REPO));
            Reply::Commit(file.to_owned())
        }
        (Some(("spawn", file)), 0) => Reply::Spawn(file.to_owned()),
        _ => Reply::Text,
    }
}

/// A model that answers every request as [`reply`] says, whichever run
/// asks and in whatever order: runs and sub-agents go side by side.
#[derive(Clone, Default)]
struct Coder {
    model: ScriptedModel,
    /// Held from scripting a turn to drawing it, so a session draws its
    /// own.
    drawing: Arc<Mutex<()>>,
}

impl Llm for Coder {
    fn open(
        &self,
        settings: Settings,
    ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
        // A plugin's side request, such as a title, has no tools.
        let side = settings.tools.is_empty();
        let (coder, open) = (self.clone(), self.model.open(settings));
        async move {
            let inner = open.await?;
            Ok(Box::new(Session { coder, inner, side }) as Box<dyn LlmSession>)
        }
        .boxed()
    }
}

struct Session {
    coder: Coder,
    inner: Box<dyn LlmSession>,
    side: bool,
}

impl LlmSession for Session {
    fn settings(&self) -> &Settings {
        self.inner.settings()
    }

    fn set_reasoning(
        &mut self,
        effort: Option<heiko_ai::responses::request::ReasoningEffort>,
    ) {
        self.inner.set_reasoning(effort);
    }

    fn respond(
        &mut self,
        transcript: &[Message],
        timestamp: Timestamp,
    ) -> EventStream {
        let reply = match self.side {
            true => Reply::Text,
            false => reply(transcript),
        };
        let _drawing = self.coder.drawing.lock().unwrap();
        let _ = self.coder.model.clone().turn(|turn| match reply {
            Reply::Text => turn.text("Done."),
            Reply::Write(file, repo) => turn.tool_call(
                "write",
                serde_json::json!({
                    "path": format!("@{repo}/{file}"),
                    "content": format!("{file}\n"),
                }),
            ),
            Reply::Commit(file) => turn.tool_call(
                "codemode",
                crate::common::script_call(
                    "vcs_commit",
                    &serde_json::json!({ "message": format!("feat: {file}") }),
                ),
            ),
            Reply::Spawn(file) => turn.tool_call(
                "spawn",
                serde_json::json!({ "task": format!("«write {file}»") }),
            ),
        });
        self.inner.respond(transcript, timestamp)
    }
}

/// What outlives heiko: the upstream repository, the checkout, the store,
/// the repository list and the plugins' directories.
struct Disk {
    dir: tempfile::TempDir,
    upstream: tempfile::TempDir,
    /// Trunk as the checkout was made: what every change counted is after.
    base: String,
    /// The projects heiko lists as it first starts, each with its
    /// repositories by name: the first is [`REPO`]'s.
    layout: Vec<Vec<String>>,
}

/// One project, of [`REPO`] alone.
fn alone() -> Vec<Vec<String>> {
    vec![vec![REPO.to_owned()]]
}

/// Two or three projects of one to three repositories each, the first
/// [`REPO`]'s: at most four repositories beside it.
fn layout(tc: &TestCase) -> Vec<Vec<String>> {
    let projects = tc.draw(gs::integers::<usize>().min_value(2).max_value(3));
    let mut left = 5 - projects;
    [REPO, "other", "third"][..projects]
        .iter()
        .map(|home| {
            let more = tc.draw(gs::integers::<usize>().max_value(left.min(2)));
            left -= more;
            std::iter::once((*home).to_owned())
                .chain(["b", "c"][..more].iter().map(|n| format!("{home}-{n}")))
                .collect()
        })
        .collect()
}

/// A repository with one commit as `clone`, imported beside it as
/// `checkout`: made once, and copied for each repository beside
/// [`REPO`].
fn seed_other() -> &'static Path {
    static TEMPLATE: std::sync::OnceLock<tempfile::TempDir> =
        std::sync::OnceLock::new();
    TEMPLATE
        .get_or_init(|| {
            let root = tempfile::tempdir().unwrap();
            let clone = root.path().join("clone");
            std::fs::create_dir_all(&clone).unwrap();
            git(&clone, &["init", "--quiet"]);
            git(
                &clone,
                &["commit", "--quiet", "--allow-empty", "-m", "first"],
            );
            CheckoutRepo::import(
                clone.to_str().unwrap(),
                root.path().join("checkout"),
                Identity::default(),
            )
            .unwrap();
            root
        })
        .path()
}

fn copy_dir_all(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir_all(&path, &target);
        } else {
            std::fs::copy(&path, &target).unwrap();
        }
    }
}

fn seed_upstream() -> &'static Path {
    static TEMPLATE: std::sync::OnceLock<tempfile::TempDir> =
        std::sync::OnceLock::new();
    TEMPLATE
        .get_or_init(|| {
            let upstream = tempfile::tempdir().unwrap();
            git(upstream.path(), &["init", "--quiet"]);
            std::fs::write(upstream.path().join("README.md"), "hello\n")
                .unwrap();
            git(upstream.path(), &["add", "README.md"]);
            git(upstream.path(), &["commit", "--quiet", "-m", "first"]);
            upstream
        })
        .path()
}

impl Disk {
    fn new(layout: Vec<Vec<String>>) -> Self {
        let upstream = tempfile::tempdir().unwrap();
        copy_dir_all(seed_upstream(), upstream.path());
        let dir = tempfile::tempdir().unwrap();
        for repo in layout.iter().flatten().filter(|repo| *repo != REPO) {
            copy_dir_all(seed_other(), &dir.path().join("others").join(repo));
        }
        let checkout = CheckoutRepo::import(
            upstream.path().to_str().unwrap(),
            dir.path().join("p"),
            Identity::default(),
        )
        .unwrap();
        let base = checkout.trunk().unwrap();
        Self {
            dir,
            upstream,
            base,
            layout,
        }
    }

    /// The repositories beside [`REPO`], by name.
    fn others(&self) -> impl Iterator<Item = &String> {
        self.layout.iter().flatten().filter(|repo| *repo != REPO)
    }

    fn db(&self) -> PathBuf {
        self.dir.path().join("runs.db")
    }

    /// A commit upstream that adds `file`.
    fn push_upstream(&self, file: &str) {
        let src = self.upstream.path();
        std::fs::write(src.join(file), format!("{file}\n")).unwrap();
        git(src, &["add", file]);
        git(src, &["commit", "--quiet", "-m", &format!("up: {file}")]);
    }

    fn remote(&self) -> Remote {
        Remote {
            url: self.upstream.path().to_str().unwrap().to_owned(),
            token: None,
        }
    }
}

/// One run of heiko over the [`Disk`], from its start to its close.
struct Life {
    host: Host,
    events: UnboundedReceiver<RunEvent>,
    fuse: Arc<Fuse>,
    /// The store as it is, past the fuse: what a later start reads.
    raw: Store,
    repository: Arc<dyn Repository>,
    checkout: Checkout,
    /// The events since the last [`Life::mark`].
    seen: Vec<RunEvent>,
}

impl Life {
    /// heiko started on what is on disk: everything opened again, nothing
    /// done yet.
    fn open(disk: &Disk) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(8)
            .thread_keep_alive(Duration::from_millis(200))
            .enable_all()
            .build()
            .unwrap();
        let fuse = Arc::new(Fuse::default());
        let raw = runtime
            .block_on(heiko_store_sqlite::open(disk.db()))
            .unwrap();
        let store: Store = Arc::new(FusedStore {
            inner: raw.clone(),
            fuse: fuse.clone(),
        });
        let root = disk.dir.path();
        // heiko lists only repositories from GitHub, as this one stands for:
        // so the list keeps its main chat across starts.
        let list = root.join("projects.json");
        let first = !list.exists();
        if let Ok(text) = std::fs::read_to_string(&list) {
            let mut saved: serde_json::Value =
                serde_json::from_str(&text).unwrap();
            for repo in saved["repos"].as_array_mut().into_iter().flatten() {
                repo["forge"] = serde_json::json!("owner/repo");
            }
            std::fs::write(&list, saved.to_string()).unwrap();
        }
        let config = HostConfig {
            credentials: Credentials::new(root.join("config")),
            model: Some("gpt-6-luna".into()),
            store: disk.db(),
            repos: root.join("repos"),
            settings: root.join("models.json"),
            project_list: list,
            home: Some(root.join("home")),
            services: Default::default(),
        };
        let agent = Agent::new(Coder::default()).name("coder");
        heiko::install();
        let (host, events) =
            Host::with_agent_no_jobs(runtime, agent, store, config);
        // Memory's pass after each run would ask the model on the side.
        let host = host.with_luau_settings(
            heiko_luau_plugins::names::MEMORY,
            serde_json::json!({ "after_each_run": false }),
        );
        let checkout = Checkout::from(
            CheckoutRepo::open(root.join("p"), Identity::default()).unwrap(),
        );
        let repository: Arc<dyn Repository> = Arc::new(FusedRepository {
            inner: Arc::new(JjRepository::new(
                checkout.clone(),
                Identity::default(),
            )),
            fuse: fuse.clone(),
        });
        let host = host.with_repository(REPO, repository.clone());
        // The other repositories, whose checkouts no fuse stands before:
        // what closes heiko is a write of the chats' own.
        let host = disk.others().fold(host, |host, repo| {
            let checkout = CheckoutRepo::open(
                root.join("others").join(repo).join("checkout"),
                Identity::default(),
            )
            .map(Checkout::from)
            .unwrap();
            host.with_repository(
                repo,
                Arc::new(JjRepository::new(checkout, Identity::default())),
            )
        });
        // Each is listed as a project of its own: the first time, a
        // project's others join its home. Later starts find them where
        // they were left.
        if first {
            for project in &disk.layout {
                let home = host.project_of(&project[0]).expect("listed");
                for repo in &project[1..] {
                    host.block_on(host.move_repo(repo, &home)).unwrap();
                }
            }
        }
        Self {
            host,
            events,
            fuse,
            raw,
            repository,
            checkout,
            seen: Vec::new(),
        }
    }

    /// Forgets the events so far: what comes next is the next step's.
    fn mark(&mut self) {
        while self.events.try_recv().is_ok() {}
        self.seen.clear();
    }

    fn take_events(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            self.seen.push(event);
        }
    }

    fn ended(&self, run: &RunId) -> bool {
        self.seen.iter().any(
            |event| matches!(event, RunEvent::RunEnd { run: ended, .. } if ended == run),
        )
    }

    /// Whether a turn of `run` started since the mark: it stored the
    /// message it started on.
    fn took(&self, run: &RunId) -> bool {
        self.seen.iter().any(
            |event| matches!(event, RunEvent::TurnStart { run: started, .. } if started == run),
        )
    }

    /// Waits for `run` to stop: it ended, or heiko closed under it.
    /// Whether it ended.
    fn wait(&mut self, run: &RunId) -> bool {
        let deadline = Instant::now() + WAIT;
        loop {
            self.take_events();
            let stopped = !self.host.is_running(run);
            if self.ended(run) && stopped {
                return true;
            }
            if stopped && self.fuse.blown().is_some() {
                return false;
            }
            assert!(Instant::now() < deadline, "{} did not stop", run.0);
            std::thread::sleep(Duration::from_micros(500));
        }
    }

    /// The sub-agents main started since the mark.
    fn sub_agents(&mut self, main: &RunId) -> Vec<RunId> {
        self.take_events();
        self.seen
            .iter()
            .filter_map(|event| match event {
                RunEvent::RunStart {
                    run,
                    parent: Some(parent),
                    ..
                } if parent == main => Some(run.clone()),
                _ => None,
            })
            .collect()
    }

    /// Does what the interface does with a drain: heiko's turn on main
    /// with what it reports, then main's turn's end, until nothing more
    /// is reported. `None` when heiko closed in between.
    fn follow(&mut self, report: anyhow::Result<DrainReport>) -> Option<()> {
        let mut report = match report {
            Ok(report) => report,
            Err(_) if self.fuse.blown().is_some() => return None,
            Err(error) => panic!("a drain failed: {error:#}"),
        };
        for _ in 0..8 {
            let Some(prompt) = report.resolve.take() else {
                return Some(());
            };
            let main = report.main.clone();
            self.mark();
            match self
                .host
                .block_on(self.host.start_resolving(&main, &prompt))
            {
                Ok(()) => {}
                Err(_) if self.fuse.blown().is_some() => return None,
                Err(error) => panic!("heiko's turn did not start: {error:#}"),
            }
            if !self.wait(&main) {
                return None;
            }
            report = match self.host.block_on(self.host.main_turn_ended(&main))
            {
                Ok(report) => report,
                Err(_) if self.fuse.blown().is_some() => return None,
                Err(error) => panic!("main's end failed: {error:#}"),
            };
        }
        panic!("heiko kept reporting to main");
    }

    /// Starts as heiko does: finishes what the last heiko left, lands what
    /// waits, and brings in what came upstream. The landings it
    /// finished.
    fn start(&mut self, disk: &Disk) -> Vec<LandingRecord> {
        let finished = self.host.block_on(self.host.recover()).unwrap();
        self.mark();
        for report in self.host.block_on(self.host.drain_all()) {
            self.follow(Ok(report)).unwrap();
        }
        self.host
            .block_on(self.repository.update(disk.remote()))
            .unwrap();
        finished
    }

    /// The tool results `run` got in its last turn that failed.
    fn failed_tools(&self, run: &RunId, text: &str) -> Vec<String> {
        let transcript =
            self.host.block_on(self.raw.transcript(&run.0)).unwrap();
        let messages: Vec<Message> = transcript
            .iter()
            .filter_map(|entry| match entry {
                Entry::Message { body, .. } => serde_json::from_str(body).ok(),
                _ => None,
            })
            .collect();
        // Plugins may hold the turn's stop with messages of their own.
        let last = messages
            .iter()
            .rposition(|message| match message {
                Message::User(user) => user.content.text().contains(text),
                _ => false,
            })
            .unwrap_or(0);
        messages[last..]
            .iter()
            .filter_map(|message| match message {
                Message::ToolResult(result) if result.is_error => {
                    Some(format!("{}: {:?}", result.tool_name, result.content))
                }
                _ => None,
            })
            .collect()
    }

    /// The sub-agent `spawn` started in `run`'s turn on `text`.
    fn spawned(&self, run: &RunId, text: &str) -> Option<RunId> {
        let transcript =
            self.host.block_on(self.raw.transcript(&run.0)).unwrap();
        let messages: Vec<Message> = transcript
            .iter()
            .filter_map(|entry| match entry {
                Entry::Message { body, .. } => serde_json::from_str(body).ok(),
                _ => None,
            })
            .collect();
        let at = messages.iter().rposition(|message| match message {
            Message::User(user) => user.content.text().contains(text),
            _ => false,
        })?;
        messages[at..].iter().find_map(|message| match message {
            Message::ToolResult(result)
                if result.tool_name == "spawn" && !result.is_error =>
            {
                let details = result.details.as_ref()?;
                Some(RunId(details["run"].as_str()?.into()))
            }
            _ => None,
        })
    }

    /// The person's messages stored in `run`.
    fn said(&self, run: &RunId) -> Vec<String> {
        // A run never stored has said nothing.
        let timeline = self
            .host
            .block_on(self.raw.timeline(&run.0))
            .unwrap_or_default();
        timeline
            .iter()
            .filter_map(|entry| match entry {
                Entry::Message { role, body } if role == "user" => {
                    match serde_json::from_str::<Message>(body) {
                        Ok(Message::User(user)) => Some(user.content.text()),
                        _ => None,
                    }
                }
                _ => None,
            })
            .collect()
    }

    fn status(&self, run: &RunId) -> Option<Status> {
        self.host
            .block_on(self.raw.run(&run.0))
            .unwrap()
            .map(|record| record.status)
    }

    /// What the person sees of heiko's state, as stored: every run's view
    /// and main's queue.
    fn shown(&self, main: &RunId) -> String {
        let mut views = self.host.block_on(self.host.history()).unwrap();
        views.sort_by(|a, b| a.id.0.cmp(&b.id.0));
        let queue = self.host.block_on(self.host.landing_queue(main)).unwrap();
        format!("{views:#?}\n{queue:#?}")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
    Open,
    Landed,
    Dropped,
}

#[derive(Debug, Clone)]
struct Chat {
    id: RunId,
    fate: Fate,
    /// The files its turns committed.
    files: Vec<String>,
    /// Files a turn heiko's closing cut off was writing: in its last
    /// commit or not.
    maybe: Vec<String>,
}

#[derive(Debug, Clone)]
struct SubAgent {
    id: RunId,
    file: String,
}

/// What the person does, each with a drawn place for heiko to close.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    StartChat,
    WriteToChat,
    WriteToMain,
    Spawn,
    Land,
    Drop,
    Upstream,
    RefreshWorkspace,
    ToggleExcluded,
    MoveWorkspaceToMain,
}

/// The steps heiko closes in, landings twice as often: they have the
/// most steps of their own.
const STEPS: [Step; 11] = [
    Step::StartChat,
    Step::WriteToChat,
    Step::WriteToMain,
    Step::Spawn,
    Step::Land,
    Step::Land,
    Step::Drop,
    Step::Upstream,
    Step::RefreshWorkspace,
    Step::ToggleExcluded,
    Step::MoveWorkspaceToMain,
];

struct Machine {
    disk: Disk,
    life: Option<Life>,
    main: RunId,
    chats: Vec<Chat>,
    /// Files on main's line for sure ([`main_line`]): main's, landed
    /// chats' and sub-agents', upstream's.
    on_trunk: BTreeSet<String>,
    /// Files a step heiko's closing cut off was bringing to main's line.
    maybe_on_trunk: BTreeSet<String>,
    sub_agents: Vec<SubAgent>,
    /// Each message a turn took, by run.
    said: Vec<(RunId, String)>,
    /// Each workspace name with the run that worked in it first.
    workspaces: BTreeMap<String, String>,
    /// Chats heiko closed while starting, before the host answered, by
    /// message and file: found once it starts again, or never made.
    pending_starts: Vec<(String, String)>,
    /// Chats heiko closed while landing or dropping.
    unsure: BTreeSet<RunId>,
    /// A turn of main's heiko's closing cut off may have left files in its
    /// working copy.
    main_dirty: bool,
    next: usize,
    /// The projects as the last change to them left them: what every
    /// start must list.
    listing: Listing,
    /// Chats started in the other repositories, each with its home's
    /// name.
    elsewhere: Vec<(RunId, String)>,
    /// Unrouted user edits written directly into `<data>/projects/<id>/workspace/repo/`
    /// (`megamerge@`) that must never be lost across crashes, sweeps, or restarts.
    workspace_dirty: BTreeMap<ProjectId, Vec<String>>,
    /// User edits a crashed `MoveWorkspaceToMain` was routing onto `main`:
    /// after restart, each is either committed on `main` or still on disk in `megamerge@`.
    maybe_routed: BTreeMap<ProjectId, Vec<String>>,
}

use projects::Listing;

impl Machine {
    /// heiko with [`REPO`] alone.
    fn new() -> Self {
        Self::in_layout(alone())
    }

    fn in_layout(layout: Vec<Vec<String>>) -> Self {
        let disk = Disk::new(layout);
        let mut life = Life::open(&disk);
        life.start(&disk);
        let catalog = life.host.block_on(life.host.catalog());
        assert_one_project_each(&catalog);
        let mut machine = Self {
            listing: projects::listing(&catalog),
            elsewhere: Vec::new(),
            workspace_dirty: BTreeMap::new(),
            maybe_routed: BTreeMap::new(),
            disk,
            life: Some(life),
            // Made below, with its first turn.
            main: RunId("".into()),
            chats: Vec::new(),
            on_trunk: BTreeSet::new(),
            maybe_on_trunk: BTreeSet::new(),
            sub_agents: Vec::new(),
            said: Vec::new(),
            workspaces: BTreeMap::new(),
            pending_starts: Vec::new(),
            unsure: BTreeSet::new(),
            main_dirty: false,
            next: 0,
        };
        // Main, the top-level run chats fork from: its first turn commits
        // a file, which forks start on.
        let file = machine.file("m");
        let text = format!("«write {file}»");
        let life = machine.life();
        let main = life
            .host
            .block_on(life.host.start(
                text.as_str(),
                &ModelChoice::default(),
                REPO,
            ))
            .unwrap()
            .id;
        machine.main = main.clone();
        assert!(machine.life().wait(&main), "main's first turn ended");
        machine.turn_whole(&main, &text);
        machine.on_trunk.insert(file);
        // Materialize the project's always-on megamerge workspace (ADR 0078)
        // so every step, crash cut, and startup sweep runs with it live.
        let home_proj = machine.life().host.project_of(REPO).expect("listed");
        let life = machine.life();
        life.host
            .block_on(life.host.refresh_project_megamerge(&home_proj))
            .unwrap();
        machine
    }

    fn life(&mut self) -> &mut Life {
        self.life.as_mut().unwrap()
    }

    fn file(&mut self, prefix: &str) -> String {
        self.next += 1;
        format!("{prefix}{}.txt", self.next)
    }

    fn blown(&self) -> bool {
        self.life.as_ref().unwrap().fuse.blown().is_some()
    }

    /// A chat to act on: an open one, mostly; sometimes one that ended,
    /// which must refuse.
    fn pick(&self, tc: &TestCase) -> RunId {
        let open: Vec<&Chat> = self
            .chats
            .iter()
            .filter(|chat| chat.fate == Fate::Open)
            .collect();
        let any = tc.draw(gs::integers::<u8>().max_value(4)) == 0;
        let from: Vec<&Chat> = match open.is_empty() || any {
            true => self.chats.iter().collect(),
            false => open,
        };
        from[tc.draw(gs::integers().max_value(from.len() - 1))]
            .id
            .clone()
    }

    fn chat_mut(&mut self, id: &RunId) -> &mut Chat {
        self.chats.iter_mut().find(|chat| chat.id == *id).unwrap()
    }

    /// A turn of `run` on `text` ended: it took the message and its
    /// tools worked.
    fn turn_whole(&mut self, run: &RunId, text: &str) {
        let life = self.life.as_ref().unwrap();
        assert!(life.took(run), "{} did not take {text:?}", run.0);
        assert_eq!(life.status(run), Some(Status::Done), "{text:?}");
        let mut failed = life.failed_tools(run, text);
        // A turn cut off may leave main with files it never committed:
        // `spawn` refuses until main commits them, which its turn does
        // as it is held for them.
        if *run == self.main && self.main_dirty {
            failed.retain(|failure| !failure.contains("uncommitted changes"));
        }
        assert!(failed.is_empty(), "{text:?}: {failed:?}");
        self.said.push((run.clone(), text.to_owned()));
    }

    /// The host took the message `text` to `run`, and heiko may have closed
    /// since: the host answers once the message is stored, so it is kept.
    fn sent(&mut self, run: &RunId, text: &str) {
        assert!(
            self.life.as_ref().unwrap().took(run),
            "the host answered before {} took {text:?}",
            run.0
        );
        self.said.push((run.clone(), text.to_owned()));
    }

    fn start_chat(&mut self) {
        let file = self.file("c");
        let text = format!("«write {file}»");
        let main = self.main.clone();
        let life = self.life();
        life.mark();
        let started = life.host.block_on(life.host.fork(
            &main,
            None,
            text.as_str(),
            &ModelChoice::default(),
        ));
        let id = match started {
            Ok(view) => view.id,
            Err(_) if self.blown() => {
                // It may be stored already: found again once heiko starts.
                self.pending_starts.push((text, file));
                return;
            }
            Err(error) => panic!("a chat did not start: {error:#}"),
        };
        let ended = self.life().wait(&id);
        if ended && !self.blown() {
            self.turn_whole(&id, &text);
            self.chats.push(Chat {
                id,
                fate: Fate::Open,
                files: vec![file],
                maybe: Vec::new(),
            });
        } else {
            // The host answered once the chat and its message were
            // stored: it is there, whatever came of its turn.
            self.sent(&id, &text);
            self.chats.push(Chat {
                id,
                fate: Fate::Open,
                files: Vec::new(),
                maybe: vec![file],
            });
        }
    }

    /// A chat starts in `repo`, another repository than the one chats
    /// land in, writes a file there and ends.
    fn start_elsewhere(&mut self, repo: &str) {
        let file = self.file("e");
        let text = format!("«write {file} in {repo}»");
        let life = self.life();
        life.mark();
        let view = life
            .host
            .block_on(life.host.start(
                text.as_str(),
                &ModelChoice::default(),
                repo,
            ))
            .unwrap_or_else(|error| panic!("no chat in {repo}: {error:#}"));
        assert!(self.life().wait(&view.id), "{repo}'s chat did not end");
        self.turn_whole(&view.id, &text);
        self.elsewhere.push((view.id, repo.to_owned()));
    }

    /// The person hides a project, renames one, removes a repository or
    /// moves one: the list is saved before the host answers, so heiko
    /// closing after it keeps it. The project the chats land in is not
    /// hidden, nor its repository removed: landing there goes on.
    fn change_projects(&mut self, tc: &TestCase) {
        let life = self.life.as_ref().unwrap();
        let host = &life.host;
        let catalog = host.block_on(host.catalog());
        let home = host.project_of(REPO).expect("listed");
        let ids: Vec<ProjectId> = catalog
            .projects
            .iter()
            .filter(|project| catalog.project_kind(&project.id).is_none())
            .map(|project| project.id.clone())
            .collect();
        let project = tc.draw(gs::sampled_from(ids).print_as_debug());
        let others: Vec<String> = catalog
            .repos
            .iter()
            .filter(|repo| repo.kind.is_none() && repo.name != REPO)
            .map(|repo| repo.name.clone())
            .collect();
        match tc.draw(gs::integers::<u8>().max_value(3)) {
            0 => {
                if project == home {
                    tc.reject();
                }
                let _ = host.hide_project_crdt(project.as_str(), None);
                host.block_on(host.save_crdt()).unwrap();
                host.block_on(host.hide_project(&project)).unwrap();
            }
            1 => {
                self.next += 1;
                let name = format!("named {}", self.next);
                host.block_on(host.rename_project(&project, &name)).unwrap();
            }
            2 => {
                if others.is_empty() {
                    tc.reject();
                }
                let repo = tc.draw(gs::sampled_from(others));
                // Refused for a project's last repository: no change.
                let _ = host.block_on(host.remove_repo(&repo));
            }
            _ => {
                // The chats' own repository moves too, and its runs
                // with it.
                let mut repos = others;
                repos.push(REPO.to_owned());
                let repo = tc.draw(gs::sampled_from(repos));
                let _ = host.block_on(host.move_repo(&repo, &project));
                if host.project_of(REPO).as_ref() != Some(&home) {
                    // Moving REPO out of `home` forgets `home`'s REPO megamerge dir.
                    self.workspace_dirty.remove(&home);
                }
            }
        }
        let catalog = host.block_on(host.catalog());
        assert_one_project_each(&catalog);
        self.listing = projects::listing(&catalog);
    }

    fn write_to_chat(&mut self, tc: &TestCase) {
        if self.chats.is_empty() {
            tc.reject();
        }
        let id = self.pick(tc);
        self.write_to(&id);
    }

    /// The person writes to the chat `id`: it writes and commits a file.
    fn write_to(&mut self, id: &RunId) {
        let id = id.clone();
        let fate = self.chat_mut(&id).fate;
        let file = self.file("c");
        let text = format!("«write {file}»");
        let life = self.life();
        life.mark();
        let resumed = life.host.block_on(life.host.resume(
            &id,
            text.as_str(),
            &ModelChoice::default(),
        ));
        match (resumed, fate) {
            // A chat that ended for good takes no more messages.
            (Ok(()), Fate::Landed | Fate::Dropped) => {
                panic!("{} took a message after it ended", id.0)
            }
            (Err(_), Fate::Landed | Fate::Dropped) => return,
            (Err(_), Fate::Open) if self.blown() => return,
            (Err(error), Fate::Open) => {
                panic!("an open chat refused a message: {error:#}")
            }
            (Ok(()), Fate::Open) => {}
        }
        let ended = self.life().wait(&id);
        if ended && !self.blown() {
            self.turn_whole(&id, &text);
            let chat = self.chat_mut(&id);
            // What a cut turn wrote is committed with this one.
            chat.files.push(file);
        } else {
            self.sent(&id, &text);
            self.chat_mut(&id).maybe.push(file);
        }
    }

    /// Main's turn on `text`, and what the interface does as it ends.
    /// Whether it ran whole.
    fn main_turn(&mut self, text: &str) -> bool {
        let main = self.main.clone();
        let life = self.life();
        life.mark();
        let resumed = life.host.block_on(life.host.resume(
            &main,
            text,
            &ModelChoice::default(),
        ));
        match resumed {
            Ok(()) => {}
            Err(_) if self.blown() => {
                self.main_dirty = true;
                return false;
            }
            Err(error) => panic!("main refused a message: {error:#}"),
        }
        let ended = self.life().wait(&main);
        if !ended || self.blown() {
            self.sent(&main, text);
            self.main_dirty = true;
            return false;
        }
        self.turn_whole(&main, text);
        true
    }

    /// Main's turn ended: what waits lands.
    fn main_ended(&mut self) -> bool {
        let main = self.main.clone();
        let life = self.life();
        let report = life.host.block_on(life.host.main_turn_ended(&main));
        life.follow(report).is_some()
    }

    fn write_to_main(&mut self) {
        let file = self.file("m");
        let text = format!("«write {file}»");
        if self.main_turn(&text) && self.main_ended() {
            // Its commit took whatever a cut turn left.
            self.main_dirty = false;
            self.on_trunk.insert(file);
        } else {
            self.maybe_on_trunk.insert(file);
        }
    }

    fn spawn(&mut self) {
        let file = self.file("s");
        let text = format!("«spawn {file}»");
        let whole = self.main_turn(&text);
        let main = self.main.clone();
        // A whole turn says what `spawn` started; a cut one, maybe the
        // sub-agent's own start.
        let started = match whole {
            true => self.life().spawned(&main, &text).into_iter().collect(),
            false => self.life().sub_agents(&main),
        };
        assert!(started.len() <= 1, "{started:?}");
        let Some(child) = started.first().cloned() else {
            assert!(!whole || self.main_dirty, "main spawned no sub-agent");
            // Its turn ended all the same: what waits on main may land.
            if whole && !self.blown() {
                self.main_ended();
            }
            self.maybe_on_trunk.insert(file);
            return;
        };
        self.sub_agents.push(SubAgent {
            id: child.clone(),
            file: file.clone(),
        });
        // The interface's order: main's end, then the sub-agent's. Main's
        // turn ended whatever its sub-agent does: the interface says so
        // as it does, and what waits on main's queue may land then.
        let main_ended = whole && !self.blown() && self.main_ended();
        let ended = self.life().wait(&child);
        let landed = main_ended && ended && !self.blown() && {
            let life = self.life();
            let report = life
                .host
                .block_on(life.host.sub_agent_ended(&child, Vec::new()));
            life.follow(report).is_some()
        };
        if landed {
            self.on_trunk.insert(file);
        } else {
            self.maybe_on_trunk.insert(file);
        }
    }

    fn land(&mut self, tc: &TestCase) {
        if self.chats.is_empty() {
            tc.reject();
        }
        let id = self.pick(tc);
        self.land_now(&id);
    }

    /// Lands `id` on main, as the person lands a fork.
    fn land_now(&mut self, id: &RunId) {
        let chat = self.chat_mut(id).clone();
        let life = self.life();
        let landed = life.host.block_on(life.host.land(id));
        match (landed, chat.fate) {
            (Ok(_), Fate::Landed | Fate::Dropped) => {
                panic!("{} landed after it ended", id.0)
            }
            (Err(_), Fate::Landed | Fate::Dropped) => {}
            (Err(_), Fate::Open) if self.blown() => self.cut_landing(id),
            // Only a chat a crash cut off can have work it never
            // committed.
            (Err(error), Fate::Open) => assert!(
                !chat.maybe.is_empty(),
                "{} could not land: {error:#}",
                id.0
            ),
            (Ok(_), Fate::Open) => self.chat_mut(id).fate = Fate::Landed,
        }
    }

    /// heiko closed while `id` was landing: it landed, or it did not.
    fn cut_landing(&mut self, id: &RunId) {
        self.unsure.insert(id.clone());
    }

    fn drop_chat(&mut self, tc: &TestCase) {
        if self.chats.is_empty() {
            tc.reject();
        }
        let id = self.pick(tc);
        self.drop_one(&id);
    }

    /// Drops `id`.
    fn drop_one(&mut self, id: &RunId) {
        let id = id.clone();
        let fate = self.chat_mut(&id).fate;
        let life = self.life();
        let dropped = life.host.block_on(life.host.drop_child(&id));
        match (dropped, fate) {
            (Ok(()), Fate::Landed) => {
                panic!("{} dropped after it landed", id.0)
            }
            (Err(_), Fate::Landed) => {}
            // Dropping again finds nothing left to drop.
            (_, Fate::Dropped) => {}
            (Err(_), Fate::Open) if self.blown() => {
                self.unsure.insert(id);
            }
            (Err(error), Fate::Open) => panic!("dropping failed: {error:#}"),
            (Ok(()), Fate::Open) => self.chat_mut(&id).fate = Fate::Dropped,
        }
    }

    fn upstream(&mut self) {
        let file = self.file("u");
        self.disk.push_upstream(&file);
        let remote = self.disk.remote();
        let life = self.life();
        let updated = life.host.block_on(life.repository.update(remote));
        match updated {
            Ok(_) => {
                self.on_trunk.insert(file);
            }
            Err(_) if self.blown() => {
                // The next start brings it in.
                self.on_trunk.insert(file);
            }
            Err(error) => panic!("the update failed: {error:#}"),
        }
    }

    fn repo_workspace_dir(&self, project: &ProjectId) -> PathBuf {
        self.disk
            .dir
            .path()
            .join("projects")
            .join(project.as_str())
            .join("workspace")
            .join(REPO)
    }

    fn refresh_workspace(&mut self) {
        let project = self.life().host.project_of(REPO).expect("listed");
        let refreshed = {
            let life = self.life();
            life.host
                .block_on(life.host.refresh_project_megamerge(&project))
        };
        match refreshed {
            Ok(_) => {
                // Seed an external editor save in `megamerge@` if none is sitting there,
                // so subsequent steps, sweeps, and crashes exercise non-empty `@` preservation.
                let dir = self.repo_workspace_dir(&project);
                if dir.join(".jj").exists()
                    && self
                        .workspace_dirty
                        .get(&project)
                        .is_none_or(Vec::is_empty)
                {
                    let file = self.file("ws");
                    std::fs::write(dir.join(&file), format!("{file}\n"))
                        .unwrap();
                    self.workspace_dirty.entry(project).or_default().push(file);
                }
            }
            Err(_) if self.blown() => {}
            Err(error) => panic!("refresh_project_megamerge failed: {error:#}"),
        }
    }

    fn toggle_excluded(&mut self) {
        let project = self.life().host.project_of(REPO).expect("listed");
        let main = self.main.clone();
        let toggled = {
            let life = self.life();
            let current = life
                .host
                .block_on(life.raw.run(&main.0))
                .unwrap()
                .expect("main stored")
                .megamerge_excluded;
            life.host.block_on(
                life.host
                    .set_run_workspace_excluded(&project, &main, !current),
            )
        };
        match toggled {
            Ok(_) => {}
            Err(_) if self.blown() => {}
            Err(error) => {
                panic!("set_run_workspace_excluded failed: {error:#}")
            }
        }
    }

    fn move_workspace_to_main(&mut self) {
        let project = self.life().host.project_of(REPO).expect("listed");
        let dir = self.repo_workspace_dir(&project);
        if !dir.join(".jj").exists() {
            let refreshed = {
                let life = self.life();
                life.host
                    .block_on(life.host.refresh_project_megamerge(&project))
            };
            if refreshed.is_err() {
                assert!(self.blown(), "refresh before move failed");
                return;
            }
        }
        if self.workspace_dirty.get(&project).is_none_or(Vec::is_empty) {
            let file = self.file("wm");
            std::fs::write(dir.join(&file), format!("{file}\n")).unwrap();
            self.workspace_dirty
                .entry(project.clone())
                .or_default()
                .push(file);
        }
        let files = self
            .workspace_dirty
            .get(&project)
            .cloned()
            .unwrap_or_default();
        let main = self.main.clone();
        let title = format!("feat: {}", files.join(", "));
        let (main_excluded, moved) = {
            let life = self.life();
            let excluded = life
                .host
                .block_on(life.raw.run(&main.0))
                .unwrap()
                .expect("main stored")
                .megamerge_excluded;
            let res =
                life.host
                    .block_on(life.host.move_project_workspace_to_run(
                        &project, &main, &title,
                    ));
            (excluded, res)
        };
        match moved {
            Ok(_) => {
                self.workspace_dirty.remove(&project);
                self.on_trunk.extend(files);
            }
            Err(_) if self.blown() => {
                if let Some(pending) = self.workspace_dirty.remove(&project) {
                    self.maybe_routed
                        .entry(project)
                        .or_default()
                        .extend(pending);
                }
            }
            Err(_) if main_excluded => {
                // Moving onto an excluded run is cleanly refused without touching `@`.
            }
            Err(error) => {
                panic!("move_project_workspace_to_run failed: {error:#}")
            }
        }
    }

    fn step(&mut self, tc: &TestCase, step: Step) {
        match step {
            Step::StartChat => self.start_chat(),
            Step::WriteToChat => self.write_to_chat(tc),
            Step::WriteToMain => self.write_to_main(),
            Step::Spawn => self.spawn(),
            Step::Land => self.land(tc),
            Step::Drop => self.drop_chat(tc),
            Step::Upstream => self.upstream(),
            Step::RefreshWorkspace => self.refresh_workspace(),
            Step::ToggleExcluded => self.toggle_excluded(),
            Step::MoveWorkspaceToMain => self.move_workspace_to_main(),
        }
    }

    /// heiko closes, and starts again on what it left.
    fn reopen(&mut self) -> Vec<LandingRecord> {
        drop(self.life.take());
        let mut life = Life::open(&self.disk);
        let finished = life.start(&self.disk);
        self.life = Some(life);
        finished
    }

    /// After heiko started again, what the steps it cut off came to.
    fn settle_cut(&mut self) {
        let life = self.life.as_ref().unwrap();
        // Chats a cut start may have made, by their first message.
        let runs = life.host.block_on(life.raw.retained_runs()).unwrap();
        for (text, file) in std::mem::take(&mut self.pending_starts) {
            let found = runs.iter().find(|record| {
                matches!(&record.kind, RunKind::Fork { parent, .. } if *parent == *self.main.0)
                    && life
                        .host
                        .block_on(life.raw.first_prompt(&record.id))
                        .unwrap()
                        .as_deref()
                        == Some(text.as_str())
            });
            if let Some(record) = found {
                self.chats.push(Chat {
                    id: RunId(record.id.as_str().into()),
                    fate: Fate::Open,
                    files: Vec::new(),
                    maybe: vec![file],
                });
            }
        }
        // A landing or a drop cut off happened, or did not: the store
        // says which, and the checks hold it to the checkout.
        for id in std::mem::take(&mut self.unsure) {
            let ending = life.host.block_on(life.host.ending_of(&id)).unwrap();
            let fate = match ending {
                None => Fate::Open,
                Some(Ending::Landed { .. } | Ending::Merged { .. }) => {
                    Fate::Landed
                }
                Some(Ending::Dropped) => Fate::Dropped,
            };
            if let Some(chat) = self.chats.iter_mut().find(|chat| chat.id == id)
            {
                chat.fate = fate;
            }
        }
        // Sub-agents a cut turn of main's started, by their task.
        let life = self.life.as_ref().unwrap();
        let called = life
            .host
            .block_on(life.raw.subagents(&self.main.0))
            .unwrap();
        for record in called {
            if self.sub_agents.iter().any(|sub| *sub.id.0 == record.id) {
                continue;
            }
            let task = life
                .host
                .block_on(life.raw.first_prompt(&record.id))
                .unwrap()
                .unwrap_or_default();
            if let Some(("write", file)) = marker(&task) {
                self.sub_agents.push(SubAgent {
                    id: RunId(record.id.as_str().into()),
                    file: file.to_owned(),
                });
                self.maybe_on_trunk.insert(file.to_owned());
            }
        }
        // What a cut step brought to trunk is there for good, or never.
        let maybe = std::mem::take(&mut self.maybe_on_trunk);
        for file in maybe {
            let there = committed(
                life.checkout.blocking(),
                &self.disk.base,
                &self.main,
                &file,
            );
            if there {
                self.on_trunk.insert(file);
            }
        }
        // Files a crashed `MoveWorkspaceToMain` was routing either committed
        // onto `main` before the crash, or remained untouched on disk in `megamerge@`.
        let maybe_routed = std::mem::take(&mut self.maybe_routed);
        for (proj, files) in maybe_routed {
            for file in files {
                let there = committed(
                    life.checkout.blocking(),
                    &self.disk.base,
                    &self.main,
                    &file,
                );
                if there {
                    self.on_trunk.insert(file);
                } else {
                    self.workspace_dirty
                        .entry(proj.clone())
                        .or_default()
                        .push(file);
                }
            }
        }
    }

    fn crash_in(&mut self, tc: &TestCase) {
        let step = STEPS[tc.draw(gs::integers().max_value(STEPS.len() - 1))];
        // About as many as the step has, so that heiko closes inside it.
        let most = match step {
            Step::StartChat | Step::WriteToChat => 11,
            Step::WriteToMain => 14,
            Step::Spawn => 44,
            Step::Land => 13,
            Step::Drop => 4,
            Step::Upstream | Step::RefreshWorkspace => 2,
            Step::ToggleExcluded => 3,
            Step::MoveWorkspaceToMain => 5,
        };
        let writes: usize = tc.draw(gs::integers().max_value(most));
        // A step that has nothing to act on is rejected before the fuse
        // is armed.
        if matches!(step, Step::WriteToChat | Step::Land | Step::Drop)
            && self.chats.is_empty()
        {
            tc.reject();
        }
        if step == Step::MoveWorkspaceToMain {
            let main = self.main.clone();
            let (project, excluded) = {
                let life = self.life();
                let proj = life.host.project_of(REPO).expect("listed");
                let ex = life
                    .host
                    .block_on(life.raw.run(&main.0))
                    .unwrap()
                    .expect("main stored")
                    .megamerge_excluded;
                (proj, ex)
            };
            if excluded
                || !self.repo_workspace_dir(&project).join(".jj").exists()
            {
                tc.reject();
            }
        }
        tc.note(&format!("heiko closes in {step:?} after {writes} writes"));
        self.life().fuse.arm(writes);
        self.step(tc, step);
        let life = self.life.as_ref().unwrap();
        let Some(at) = life.fuse.blown() else {
            let counted = life.fuse.disarm();
            tc.note(&format!("{step:?} ran whole, in {counted} writes"));
            return;
        };
        tc.note(&format!("heiko closed at {at}"));
        self.closed();
    }

    /// heiko closed: it starts again on what it left, and the model learns
    /// what the step it cut off came to. Started again on the same disk,
    /// heiko then finds nothing more to finish, and shows the same.
    fn closed(&mut self) {
        self.reopen();
        self.settle_cut();
        let shown = self.life.as_ref().unwrap().shown(&self.main);
        let finished = self.reopen();
        assert!(finished.is_empty(), "a second start finished {finished:?}");
        assert_eq!(self.life.as_ref().unwrap().shown(&self.main), shown);
    }
}

/// The runs waiting in `main`'s queue.
fn queued(life: &Life, main: &RunId) -> Vec<String> {
    life.host
        .block_on(life.host.landing_queue(main))
        .unwrap()
        .0
        .into_iter()
        .map(|waiting| waiting.run)
        .collect()
}

#[hegel::state_machine]
impl Machine {
    #[rule(weight = 3)]
    fn start_a_chat(&mut self, tc: TestCase) {
        self.step(&tc, Step::StartChat);
    }

    #[rule(weight = 2)]
    fn write_to_a_chat(&mut self, tc: TestCase) {
        self.step(&tc, Step::WriteToChat);
    }

    #[rule]
    fn write_to_main_chat(&mut self, tc: TestCase) {
        self.step(&tc, Step::WriteToMain);
    }

    #[rule]
    fn hand_work_to_a_sub_agent(&mut self, tc: TestCase) {
        self.step(&tc, Step::Spawn);
    }

    #[rule(weight = 2)]
    fn land_a_chat(&mut self, tc: TestCase) {
        self.step(&tc, Step::Land);
    }

    #[rule]
    fn drop_a_chat(&mut self, tc: TestCase) {
        self.step(&tc, Step::Drop);
    }

    #[rule]
    fn bring_in_upstream(&mut self, tc: TestCase) {
        self.step(&tc, Step::Upstream);
    }

    #[rule]
    fn refresh_the_project_workspace(&mut self, tc: TestCase) {
        self.step(&tc, Step::RefreshWorkspace);
    }

    #[rule]
    fn toggle_main_in_project_workspace(&mut self, tc: TestCase) {
        self.step(&tc, Step::ToggleExcluded);
    }

    #[rule]
    fn move_project_workspace_edits_to_main(&mut self, tc: TestCase) {
        self.step(&tc, Step::MoveWorkspaceToMain);
    }

    /// heiko closes in the middle of a step, after a drawn number of its
    /// writes, and starts again.
    #[rule(weight = 4)]
    fn crash(&mut self, tc: TestCase) {
        self.crash_in(&tc);
    }

    /// heiko closes between steps, and starts again.
    #[rule]
    fn restart(&mut self, _tc: TestCase) {
        let finished = self.reopen();
        assert!(finished.is_empty(), "{finished:?}");
    }

    /// A chat starts in one of the other repositories, of any project.
    #[rule]
    fn start_a_chat_elsewhere(&mut self, tc: TestCase) {
        let listed: Vec<String> = {
            let host = &self.life.as_ref().unwrap().host;
            let catalog = host.block_on(host.catalog());
            catalog
                .listed()
                .map(|repo| repo.name.clone())
                .filter(|name| name != REPO)
                .collect()
        };
        if listed.is_empty() {
            tc.reject();
        }
        let repo = tc.draw(gs::sampled_from(listed));
        self.start_elsewhere(&repo);
    }

    #[rule(weight = 2)]
    fn change_the_projects(&mut self, tc: TestCase) {
        self.change_projects(&tc);
    }

    #[invariant(always_run)]
    fn the_host_is_the_model(&mut self, _tc: TestCase) {
        check(self);
    }
}

/// Main's line: trunk, which takes what came upstream, and main's head,
/// which takes its commits and what lands on it, and the changes either
/// has since `base`, each once.
fn main_line(
    checkout: &CheckoutRepo,
    base: &str,
    main: &RunId,
) -> (Vec<String>, Vec<StackChange>) {
    let mut tips = vec![checkout.trunk().unwrap()];
    if let Some(head) = checkout
        .head(&heiko_vcs_host::Head::Run(main.clone()))
        .unwrap()
    {
        tips.push(head);
    }
    let mut changes: Vec<StackChange> = Vec::new();
    for tip in &tips {
        for change in checkout.changes_between(base, tip).unwrap() {
            if !changes
                .iter()
                .any(|known| known.commit_id == change.commit_id)
            {
                changes.push(change);
            }
        }
    }
    (tips, changes)
}

/// Whether a commit described `description` brings `file`: `feat: a`,
/// or `feat: a, b` for what a turn cut off left.
fn brings(description: &str, file: &str) -> bool {
    description
        .strip_prefix("feat: ")
        .is_some_and(|files| files.split(", ").any(|known| known == file))
}

/// Whether a commit that brings `file` is on main's line. A turn cut
/// off may have left it written in main's working copy, but not
/// committed.
fn committed(
    checkout: &CheckoutRepo,
    base: &str,
    main: &RunId,
    file: &str,
) -> bool {
    main_line(checkout, base, main).1.iter().any(|change| {
        let description = change.description.trim();
        brings(description, file)
            || description.strip_prefix("up: ") == Some(file)
    })
}

/// Everything a start must leave, against the model.
fn check(machine: &mut Machine) {
    let life = machine.life.as_ref().unwrap();
    let main = &machine.main;
    let host = &life.host;
    let checkout = life.checkout.blocking();
    let (tips, changes) = main_line(checkout, &machine.disk.base, main);
    let mut descriptions: Vec<&str> = changes
        .iter()
        .map(|change| change.description.trim())
        .filter(|description| !description.is_empty())
        .collect();
    descriptions.sort_unstable();
    let before = descriptions.len();
    descriptions.dedup();
    assert_eq!(
        before,
        descriptions.len(),
        "a change is on main's line twice"
    );
    // On trunk (upstream's) or at main's head (main's, and what landed
    // on it).
    let on_trunk = |file: &str| {
        tips.iter()
            .any(|tip| checkout.file_at(tip, file).unwrap().is_some())
            && descriptions.iter().any(|description| {
                brings(description, file)
                    || description.strip_prefix("up: ") == Some(file)
            })
    };
    for file in &machine.on_trunk {
        assert!(on_trunk(file), "{file} is not on main's line");
    }

    let records: Vec<LandingRecord> = host
        .block_on(life.raw.plugin_entries(&main.0, LANDING_RECORD))
        .unwrap()
        .iter()
        .filter_map(|(_, body)| serde_json::from_str(body).ok())
        .collect();
    for chat in &machine.chats {
        let id = &chat.id;
        let ending = host.block_on(host.ending_of(id)).unwrap();
        let landings = records
            .iter()
            .filter(|record| *record.from == *id.0)
            .count();
        let head = checkout.head(&Head::Run(id.clone())).unwrap();
        match chat.fate {
            Fate::Open => {
                assert_eq!(ending, None, "{}", id.0);
                assert_eq!(landings, 0, "{} has a landing's record", id.0);
                for file in &chat.files {
                    assert!(!on_trunk(file), "{file} of open {} landed", id.0);
                }
                // It keeps the head its commits are on.
                if !chat.files.is_empty() {
                    assert!(head.is_some(), "open {} lost its head", id.0);
                }
            }
            Fate::Landed => {
                assert!(
                    matches!(ending, Some(Ending::Landed { ref on, .. }) if on == main),
                    "{}: {ending:?}",
                    id.0
                );
                assert_eq!(landings, 1, "{} landed {landings} times", id.0);
                for file in &chat.files {
                    assert!(
                        on_trunk(file),
                        "{file} of landed {} is gone",
                        id.0
                    );
                }
                assert_eq!(head, None, "landed {} keeps its head", id.0);
            }
            Fate::Dropped => {
                assert_eq!(ending, Some(Ending::Dropped), "{}", id.0);
                assert_eq!(landings, 0, "dropped {} landed", id.0);
                for file in chat.files.iter().chain(&chat.maybe) {
                    assert!(!on_trunk(file), "{file} of dropped {}", id.0);
                }
            }
        }
    }

    // The queue is what its records give, and holds only what may land.
    let stored: Vec<Record> = host
        .block_on(life.raw.plugin_entries(&main.0, QUEUE_PLUGIN))
        .unwrap()
        .iter()
        .filter_map(|(_, body)| serde_json::from_str(body).ok())
        .collect();
    let lane = host.block_on(host.landing_queue(main)).unwrap();
    assert_eq!(Lane::restore(&stored).waiting(), lane.0.as_slice());
    for waiting in &lane.0 {
        let chat = machine.chats.iter().find(|chat| *chat.id.0 == waiting.run);
        assert!(
            chat.is_none_or(|chat| chat.fate == Fate::Open),
            "{} waits after it ended",
            waiting.run
        );
    }

    // Each message a turn took is in its chat.
    for (run, text) in &machine.said {
        let said = life.said(run);
        assert!(
            said.iter().any(|said| said.contains(text.as_str())),
            "{}'s message {text:?} is lost: {said:?}",
            run.0
        );
    }

    // No workspace serves two runs.
    let runs = host.block_on(life.raw.retained_runs()).unwrap();
    for record in &runs {
        let entries = host
            .block_on(
                life.raw
                    .plugin_entries(&record.id, heiko_ui_plugin::HOST_RECORD),
            )
            .unwrap();
        for (_, body) in entries {
            let Ok(tag) =
                serde_json::from_str::<heiko_ui_plugin::HostRecord>(&body)
            else {
                continue;
            };
            let Some(dir) = tag.workspace else { continue };
            // Each repository has its own workspaces: the name is one
            // of its home's.
            let home = tag.repos.first().map(|id| id.0.as_str());
            let name = format!(
                "{}/{}",
                home.unwrap_or_default(),
                Path::new(&dir).file_name().unwrap().to_string_lossy()
            );
            let first = machine
                .workspaces
                .entry(name.clone())
                .or_insert_with(|| record.id.clone());
            assert_eq!(*first, record.id, "{name} served two runs");
        }
    }

    // The projects are as the last change left them, every repository
    // in exactly one; and every run is at home where it started, in a
    // repository the catalog still has, removed or not.
    let catalog = host.block_on(host.catalog());
    assert_one_project_each(&catalog);
    assert_eq!(
        projects::listing(&catalog),
        machine.listing,
        "a start changed the projects"
    );
    let views = host.block_on(host.history()).unwrap();
    let home_of = |run: &RunId| {
        let view = views.iter().find(|view| view.id == *run)?;
        Some(catalog.repo_by_id(view.repos.first()?)?.name.clone())
    };
    for (run, repo) in &machine.elsewhere {
        assert_eq!(home_of(run).as_deref(), Some(&**repo), "{}", run.0);
    }
    for chat in &machine.chats {
        assert_eq!(home_of(&chat.id).as_deref(), Some(REPO), "{}", chat.id.0);
    }
    // Every top-level run is one the person started: main, and the
    // chats of other repositories. Nothing heiko does makes one of its
    // own: a repository has no "main" run (ADR 0076), and landing
    // checks once made one on first use, several at once in a race.
    let top_level: BTreeSet<String> = host
        .block_on(life.raw.retained_runs())
        .unwrap()
        .into_iter()
        .filter(|record| matches!(record.kind, RunKind::Root))
        .map(|record| record.id)
        .collect();
    let started: BTreeSet<String> = std::iter::once(main.0.to_string())
        .chain(machine.elsewhere.iter().map(|(run, _)| run.0.to_string()))
        .collect();
    assert_eq!(top_level, started, "a top-level run nobody started");
    for view in &views {
        let home = view.repos.first().expect("a run has a home");
        let repo = catalog.repo_by_id(home).expect("its home is listed");
        // Its project is the one its home is in now.
        assert!(
            catalog.in_project(&repo.project, home),
            "{} is of no project",
            view.id.0
        );
    }

    // A sub-agent that finished lands on main, or waits to.
    let queued = queued(life, main);
    for sub in &machine.sub_agents {
        if life.status(&sub.id) == Some(Status::Done)
            && !queued.contains(&sub.id.0.to_string())
            && !machine.maybe_on_trunk.contains(&sub.file)
        {
            assert!(on_trunk(&sub.file), "sub-agent {} is stranded", sub.id.0);
        }
    }

    // ADR 0078 Layer 5 megamerge crash-recovery invariants:
    // 1. Any unrouted user edits in `<data>/projects/<id>/workspace/repo/` (`megamerge@`)
    //    survive crashes, sweeps, drops, and restarts byte-for-byte.
    // 2. Materialized `heiko-megamerge-<project>` workspaces are never swept while listed.
    // 3. `Head::Megamerge` never pollutes the ancestry of `main` or any fork (`PR branch purity`).
    let home_proj = host.project_of(REPO).expect("REPO is always listed");
    if let Some(dirty_files) = machine.workspace_dirty.get(&home_proj) {
        let ws_dir = machine.repo_workspace_dir(&home_proj);
        for file in dirty_files {
            let path = ws_dir.join(file);
            assert!(
                path.exists(),
                "unrouted megamerge@ user edit {file} was lost at {}",
                path.display()
            );
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                format!("{file}\n"),
                "unrouted megamerge@ user edit {file} corrupted"
            );
        }
    }
    if let Some(mm_commit) =
        checkout.head(&Head::Megamerge(home_proj.clone())).unwrap()
    {
        let mm_dir = machine.repo_workspace_dir(&home_proj);
        assert!(
            mm_dir.join(".jj").exists(),
            "active project megamerge checkout {} missing after sweep",
            mm_dir.display()
        );
        for run_id in std::iter::once(main.clone()).chain(
            machine
                .chats
                .iter()
                .filter(|c| c.fate == Fate::Open)
                .map(|c| c.id.clone()),
        ) {
            if let Some(run_head) =
                checkout.head(&Head::Run(run_id.clone())).unwrap()
            {
                let mm_in_run_ancestry = run_head == mm_commit
                    || checkout
                        .changes_between(&machine.disk.base, &run_head)
                        .unwrap()
                        .iter()
                        .any(|c| c.commit_id == mm_commit);
                assert!(
                    !mm_in_run_ancestry,
                    "Head::Megamerge polluted PR branch ancestry of {}",
                    run_id.0
                );
            }
        }
        let main_excluded = host
            .block_on(life.raw.run(&main.0))
            .unwrap()
            .expect("main stored")
            .megamerge_excluded;
        let snap = host
            .block_on(host.snapshot_project_megamerge(&home_proj))
            .expect("snapshot_project_megamerge succeeds after recovery");
        if let Some(main_entry) = snap.runs.iter().find(|r| &r.run == main) {
            assert_eq!(
                main_entry.excluded, main_excluded,
                "snapshot excluded flag disagrees with SQLite runs.megamerge_excluded"
            );
        }
    }
}

fn run_machine(tc: TestCase, steps: i64) {
    let layout = layout(&tc);
    hegel::stateful::machine(Machine::in_layout(layout))
        .steps(steps)
        .run(tc);
}

#[hegel::test(
    test_cases = 50,
    suppress_health_check = [hegel::HealthCheck::TooSlow]
)]
fn a_crash_anywhere_loses_nothing(tc: TestCase) {
    run_machine(tc, 12);
}

#[ignore = "nightly"]
#[hegel::test(profile = "nightly_slow")]
fn a_crash_anywhere_loses_nothing_nightly(tc: TestCase) {
    run_machine(tc, 30);
}

/// A sub-agent finished, and heiko closed as main's turn ended, before it
/// took the sub-agent's end (found by `a_crash_anywhere_loses_nothing`).
/// Started again, heiko puts it in main's queue as if it had never closed,
/// and it lands.
#[test]
fn a_sub_agent_that_finished_as_heiko_closed_lands_at_start() {
    let mut machine = Machine::new();
    // Main's turn catches up as it starts, then again as it ends.
    machine.life().fuse.arm_at("catch_up", 1);
    machine.spawn();
    assert!(machine.blown());
    machine.reopen();
    machine.settle_cut();
    check(&mut machine);
}

/// heiko closed as a chat started, right after its message and before
/// its first answer (found by `every_write_is_a_place_to_close` once a
/// run had a project and a home: the chat came back with neither, and
/// the interface lists such a run under whichever project comes first).
/// Where a chat works goes in the same write as its message (ADR 0076: a
/// top-level chat has no parent to say it; it records no issue as it
/// starts, ADR 0075), so started again it is at home where it started,
/// works in its project's other repository too, and is of that project.
#[test]
fn a_chat_cut_off_before_its_first_answer_is_at_home() {
    let mut machine = Machine::in_layout(vec![
        vec![REPO.to_owned(), "repo-b".to_owned()],
        vec!["other".to_owned()],
    ]);
    let life = machine.life();
    life.fuse.arm_at("message assistant", 0);
    let started = life.host.block_on(life.host.start(
        "«write c1.txt»",
        &ModelChoice::default(),
        REPO,
    ));
    let chat = started.expect("the chat and its message were stored").id;
    life.wait(&chat);
    assert!(machine.blown(), "its first answer was cut off");
    machine.reopen();
    let host = &machine.life.as_ref().unwrap().host;
    let views = host.block_on(host.history()).unwrap();
    let view = views.iter().find(|view| view.id == chat).unwrap();
    let catalog = host.block_on(host.catalog());
    let home = catalog.repo(REPO).unwrap();
    let other = catalog.repo("repo-b").unwrap();
    assert_eq!(
        view.repos,
        [home.id.clone(), other.id.clone()],
        "at home where it started, and in its project's other repository"
    );
    assert_eq!(view.project, home.project, "and of its project");
}

/// A chat in a project of two repositories lands where it worked, and
/// that ends it: the other repository, mounted (ADR 0076) and never
/// touched, has nothing to land (found by
/// `a_crash_anywhere_loses_nothing`: the chat stayed open).
#[test]
fn a_chat_that_changed_one_of_two_repositories_ends_once_landed_there() {
    let mut machine =
        Machine::in_layout(vec![vec![REPO.to_owned(), "repo-b".to_owned()]]);
    machine.start_chat();
    let chat = machine.chats[0].id.clone();
    machine.land_now(&chat);
    check(&mut machine);
}

/// The host answers a new chat, or a message to one, only once the
/// person's message is stored: heiko closing before then fails it, and
/// what it answered outlives heiko closing (found by
/// `a_crash_anywhere_loses_nothing`: the host showed a chat whose run it
/// never stored, and it was gone at the next start).
#[test]
fn a_chat_heiko_showed_outlives_heiko_closing() {
    // Before anything of the chat is stored, then before its message.
    for at in ["create_run", "message user"] {
        let mut machine = Machine::new();
        let text = "«write c1.txt»";
        let life = machine.life();
        life.fuse.arm_at(at, 0);
        let started = life.host.block_on(life.host.start(
            text,
            &ModelChoice::default(),
            REPO,
        ));
        if let Ok(view) = &started {
            life.wait(&view.id);
        }
        assert!(machine.blown());
        machine.reopen();
        if let Ok(view) = started {
            let said = machine.life().said(&view.id);
            assert!(
                said.iter().any(|said| said.contains(text)),
                "heiko closed at {at}: the chat heiko showed is gone"
            );
        }
    }
    // A message to a chat, cut off before it is stored.
    let mut machine = Machine::new();
    machine.start_chat();
    let chat = machine.chats[0].id.clone();
    let text = "«write c9.txt»";
    let life = machine.life();
    life.fuse.arm_at("message user", 0);
    let resumed = life.host.block_on(life.host.resume(
        &chat,
        text,
        &ModelChoice::default(),
    ));
    life.wait(&chat);
    assert!(machine.blown());
    machine.reopen();
    if resumed.is_ok() {
        let said = machine.life().said(&chat);
        assert!(
            said.iter().any(|said| said.contains(text)),
            "the message heiko took is gone: {said:?}"
        );
    }
}

/// heiko closed as a chat started, before its first turn recorded more
/// than its message (found by `a_crash_anywhere_loses_nothing`: cut
/// before the chat recorded where it works, it took no message after,
/// as it worked in no listed repository). Its place is stored with its
/// message (ADR 0076), so started again it takes a message whole.
#[test]
fn a_chat_cut_off_before_its_first_turn_takes_a_message() {
    let mut machine = Machine::new();
    machine.life().fuse.arm_at("message assistant", 0);
    machine.start_chat();
    assert!(machine.blown());
    machine.reopen();
    machine.settle_cut();
    let chat = machine
        .chats
        .first()
        .expect("the chat is stored")
        .id
        .clone();
    machine.write_to(&chat);
    let files = &machine.chat_mut(&chat).files;
    assert_eq!(files.len(), 1, "it took the message whole");
    check(&mut machine);
}

/// When a repository moves to another project (`Host::move_repo`), its open
/// top-level runs move with their home repository so the new project's
/// Workspace immediately recognizes and accepts `Move to run` onto them
/// (found by `a_crash_anywhere_loses_nothing`).
#[test]
fn moving_a_repo_to_another_project_carries_its_runs_into_the_new_project_workspace()
 {
    let mut machine = Machine::in_layout(vec![
        vec![REPO.to_owned()],
        vec!["other".to_owned()],
    ]);
    let other_project = machine
        .life()
        .host
        .project_of("other")
        .expect("other listed");
    {
        let life = machine.life();
        life.host
            .block_on(life.host.move_repo(REPO, &other_project))
            .unwrap();
        let catalog = life.host.block_on(life.host.catalog());
        machine.listing = projects::listing(&catalog);
    }
    machine.move_workspace_to_main();
    check(&mut machine);
}

/// What [`every_write_is_a_place_to_close`] cuts off.
#[derive(Debug, Clone, Copy)]
enum Cut {
    StartChat,
    WriteToChat,
    WriteToMain,
    Spawn,
    LandNow,
    Drop,
    Upstream,
    RefreshWorkspace,
    ToggleExcluded,
    MoveWorkspaceToMain,
}

/// Each step, with heiko closing before each of its writes in turn, from
/// the first to the last: what the drawn crashes of
/// [`a_crash_anywhere_loses_nothing`] reach by chance, walked whole.
/// After each start, the checks hold, and every chat open and main take
/// a message again.
#[test]
fn every_write_is_a_place_to_close() {
    let cuts = [
        Cut::StartChat,
        Cut::WriteToChat,
        Cut::WriteToMain,
        Cut::Spawn,
        Cut::LandNow,
        Cut::Drop,
        Cut::Upstream,
        Cut::RefreshWorkspace,
        Cut::ToggleExcluded,
        Cut::MoveWorkspaceToMain,
    ];
    fn run_cut(cut: Cut, machine: &mut Machine, chat: &RunId) {
        match cut {
            Cut::StartChat => machine.start_chat(),
            Cut::WriteToChat => machine.write_to(chat),
            Cut::WriteToMain => machine.write_to_main(),
            Cut::Spawn => machine.spawn(),
            Cut::LandNow => machine.land_now(chat),
            Cut::Drop => machine.drop_one(chat),
            Cut::Upstream => machine.upstream(),
            Cut::RefreshWorkspace => machine.refresh_workspace(),
            Cut::ToggleExcluded => machine.toggle_excluded(),
            Cut::MoveWorkspaceToMain => machine.move_workspace_to_main(),
        }
    }

    // Measure how many writes each cut performs (in parallel) so every
    // `(cut, writes)` boundary can be distributed evenly across workers —
    // otherwise the longest cut (`Spawn`, ~50+ writes) dominates wall time.
    let mut work: Vec<(Cut, usize)> = Vec::new();
    let counts: Vec<(Cut, usize)> = std::thread::scope(|scope| {
        let handles: Vec<_> = cuts
            .into_iter()
            .map(|cut| {
                scope.spawn(move || {
                    let mut machine = Machine::new();
                    machine.write_to_main();
                    machine.start_chat();
                    let chat = machine.chats[0].id.clone();
                    machine.life().fuse.arm(usize::MAX);
                    run_cut(cut, &mut machine, &chat);
                    let counted = machine.life().fuse.disarm();
                    (cut, counted)
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    for (cut, count) in counts {
        // Walk a small margin past the probed count in case a write order
        // varies slightly; workers stop once `!machine.blown()`.
        for writes in 0..count + 4 {
            work.push((cut, writes));
        }
    }

    let next = std::sync::atomic::AtomicUsize::new(0);
    let workers = std::thread::available_parallelism()
        .map(|n| n.get().clamp(4, 16))
        .unwrap_or(8);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let idx =
                        next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(&(cut, writes)) = work.get(idx) else {
                        break;
                    };
                    // Main with a commit, and a chat with one.
                    let mut machine = Machine::new();
                    machine.write_to_main();
                    machine.start_chat();
                    let chat = machine.chats[0].id.clone();
                    machine.life().fuse.arm(writes);
                    run_cut(cut, &mut machine, &chat);
                    if !machine.blown() {
                        continue;
                    }
                    let at = machine.life.as_ref().unwrap().fuse.blown();
                    eprintln!(
                        "{cut:?}: heiko closed at write {writes}, {at:?}"
                    );
                    machine.closed();
                    check(&mut machine);
                    let open: Vec<RunId> = machine
                        .chats
                        .iter()
                        .filter(|chat| chat.fate == Fate::Open)
                        .map(|chat| chat.id.clone())
                        .collect();
                    for chat in open {
                        machine.write_to(&chat);
                    }
                    machine.write_to_main();
                    check(&mut machine);
                }
            });
        }
    });
}

/// The threads this process has, by comm name.
fn thread_names() -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for entry in std::fs::read_dir("/proc/self/task").unwrap() {
        let entry = entry.unwrap();
        let name = std::fs::read_to_string(entry.path().join("comm"))
            .unwrap_or_default()
            .trim()
            .to_owned();
        *out.entry(name).or_default() += 1;
    }
    out
}

/// The threads this process has.
fn threads() -> usize {
    std::fs::read_dir("/proc/self/task").unwrap().count()
}

/// heiko closing lets go of all it opened: the store's connections and
/// their threads too (found by `a_crash_anywhere_loses_nothing_nightly`:
/// heiko-mcp's tools outside runs, among the host's services, kept a
/// `HostCx`, which carries those services, and the host's model, also
/// among them, kept the slots, whose fillers keep a `HostCx`: so every
/// start's store outlived it, until no thread could be made).
#[test]
fn closing_lets_go_of_what_heiko_opened() {
    let mut machine = Machine::new();
    machine.reopen();
    let before = threads();
    let before_names = thread_names();
    for _ in 0..8 {
        machine.reopen();
    }
    // A connection's thread ends a moment after its store is dropped.
    let mut after = threads();
    for _ in 0..50 {
        if after <= before + 4 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        after = threads();
    }
    assert!(
        after <= before + 4,
        "{before} threads, then {after}\nbefore: {before_names:?}\nafter:  {:?}",
        thread_names()
    );
}

/// Issue #38: When `add_local` completes in-place setup but saving the
/// project catalog fails, retrying after restart adopts the existing setup
/// and ID without allocating duplicates or a second main workspace.
#[test]
fn add_local_recovers_setup_after_catalog_write_failure() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let repo_dir = root.join("local-repo");
    std::fs::create_dir_all(&repo_dir).unwrap();
    git(&repo_dir, &["init", "--quiet", "-b", "main"]);
    std::fs::write(repo_dir.join("hello.txt"), "hi\n").unwrap();
    git(&repo_dir, &["add", "hello.txt"]);
    git(&repo_dir, &["commit", "--quiet", "-m", "first"]);

    let list_path = root.join("projects.json");
    let repos_dir = root.join("repos");
    // Block saving `projects.json` by placing a directory at its path.
    std::fs::create_dir_all(&list_path).unwrap();

    heiko::install();
    let open_host = |db_path: PathBuf| {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let store: Store = rt.block_on(async {
            Arc::new(
                heiko_store_sqlite::SqliteStore::open(&db_path)
                    .await
                    .unwrap(),
            )
        });
        let config = HostConfig {
            credentials: Credentials::new(root.join("config")),
            model: Some("gpt-6-luna".into()),
            store: db_path,
            repos: repos_dir.clone(),
            settings: root.join("models.json"),
            project_list: list_path.clone(),
            home: Some(root.join("home")),
            services: Default::default(),
        };
        let agent = Agent::new(Coder::default()).name("coder");
        let handle = rt.handle().clone();
        let (host, _events) =
            Host::with_agent_no_jobs(rt, agent, store, config);
        (handle, host)
    };

    let db_path = root.join("runs.db");
    let (handle, host) = open_host(db_path.clone());
    let err = handle
        .block_on(
            host.add_local(&repo_dir, |_| std::ops::ControlFlow::Continue(())),
        )
        .unwrap_err();
    assert!(
        matches!(err, heiko_ui::host::NotAdded::Failed(_)),
        "expected catalog write failure, got {err:?}"
    );
    let local_root = repos_dir.join("local");
    let dirs_before: Vec<PathBuf> = std::fs::read_dir(&local_root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(dirs_before.len(), 1);
    drop(handle);
    drop(host);

    // Unblock `projects.json`, restart a fresh Host, and retry `add_local`.
    std::fs::remove_dir_all(&list_path).unwrap();
    let (handle2, restarted) = open_host(db_path);
    let added = handle2
        .block_on(
            restarted
                .add_local(&repo_dir, |_| std::ops::ControlFlow::Continue(())),
        )
        .unwrap();
    let dirs_after: Vec<PathBuf> = std::fs::read_dir(&local_root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(
        dirs_after, dirs_before,
        "retry must adopt the existing local setup ID instead of allocating a duplicate"
    );
    assert_eq!(added.name, "local-repo");
    drop(handle2);
    drop(restarted);
}

#[test]
fn cross_repo_workspace_move_and_extract_recover_after_partial_write() {
    use heiko_testing::git::git;
    use heiko_ui::accounts::Credentials;
    use heiko_ui_plugin::vcs::WORKSPACE_PLUGIN;
    use heiko_ui_state::models::ModelChoice;
    use heiko_vcs_host::{Checkout, CheckoutRepo, Identity, JjRepository};

    let tmp = tempfile::tempdir().unwrap();
    let data_root = tmp.path().join("data");
    std::fs::create_dir_all(&data_root).unwrap();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let db_path = data_root.join("runs.db");
    let store = runtime
        .block_on(heiko_store_sqlite::open(&db_path))
        .unwrap();

    let config = HostConfig {
        credentials: Credentials::new(data_root.join("config")),
        model: Some("gpt-6-luna".into()),
        store: db_path,
        repos: data_root.join("repos"),
        settings: data_root.join("models.json"),
        project_list: data_root.join("projects.json"),
        home: Some(data_root.join("home")),
        services: Default::default(),
    };
    heiko::install();
    let (mut host, _events) = Host::with_agent(
        runtime,
        Agent::new(ScriptedModel::default()).name("coder"),
        store.clone(),
        config,
    );

    let fuse_b = Arc::new(Fuse::default());
    let mut checkouts = std::collections::HashMap::new();
    for name in ["repo-a", "repo-b"] {
        let upstream = tmp.path().join(format!("up-{name}"));
        std::fs::create_dir_all(&upstream).unwrap();
        git(&upstream, &["init", "-b", "main", "--quiet"]);
        std::fs::write(upstream.join("base.txt"), "base\n").unwrap();
        git(&upstream, &["add", "."]);
        git(&upstream, &["commit", "--quiet", "-m", "initial"]);

        let checkout_root = data_root.join("repos").join(name);
        let identity = Identity::default();
        let repo = CheckoutRepo::open_or_import(
            upstream.to_str().unwrap(),
            &checkout_root,
            identity.clone(),
        )
        .unwrap();
        let checkout = Checkout::from(repo);
        let jj_repo: Arc<dyn Repository> =
            Arc::new(JjRepository::new(checkout.clone(), identity));
        let wrapped: Arc<dyn Repository> = if name == "repo-b" {
            Arc::new(FusedRepository {
                inner: jj_repo,
                fuse: fuse_b.clone(),
            })
        } else {
            jj_repo
        };
        host = host.with_repository(name, wrapped);
        checkouts.insert(name, checkout);
    }

    let project = host.project_of("repo-a").unwrap();
    host.block_on(host.move_repo("repo-b", &project)).unwrap();
    host.block_on(host.refresh_project_megamerge(&project))
        .unwrap();

    let ws_a = data_root
        .join("projects")
        .join(&project.0)
        .join("workspace")
        .join("repo-a");
    let ws_b = data_root
        .join("projects")
        .join(&project.0)
        .join("workspace")
        .join("repo-b");
    let journal_path = data_root
        .join("projects")
        .join(&project.0)
        .join("pending-workspace-op.json");

    // 1. Two-repo Extract (`start_run_from_project_workspace`) with Fuse
    //    blowing on repo-b after repo-a commits.
    std::fs::write(ws_a.join("ext_a.txt"), "extracted a\n").unwrap();
    std::fs::write(ws_b.join("ext_b.txt"), "extracted b\n").unwrap();
    fuse_b.arm(0);
    let extract_res = host.block_on(host.start_run_from_project_workspace(
        &project,
        "feat: two-repo extract",
        &ModelChoice::default(),
    ));
    assert!(extract_res.is_err(), "repo-b fuse must fail extract");
    assert!(
        journal_path.exists(),
        "durable journal must remain on disk after partial extract"
    );

    // Reset fuse (restart) and run `Host::sweep`: must recover repo-b idempotently!
    fuse_b.reset();
    host.block_on(host.sweep()).unwrap();
    assert!(
        !journal_path.exists(),
        "journal must be removed after recovery"
    );

    let runs = host.block_on(store.retained_runs()).unwrap();
    assert_eq!(runs.len(), 1);
    let extracted_run = RunId(runs[0].id.as_str().into());
    assert_eq!(runs[0].status, heiko_store::Status::Done);
    let extract_links = host
        .block_on(store.records(&extracted_run.0, WORKSPACE_PLUGIN))
        .unwrap();
    assert_eq!(
        extract_links.len(),
        2,
        "both repo-a and repo-b Link records must exist after recovery"
    );
    assert!(
        checkouts["repo-a"]
            .blocking()
            .head(&heiko_vcs_host::Head::Run(extracted_run.clone()))
            .unwrap()
            .is_some()
    );
    assert!(
        checkouts["repo-b"]
            .blocking()
            .head(&heiko_vcs_host::Head::Run(extracted_run.clone()))
            .unwrap()
            .is_some()
    );

    // 2. Two-repo Move (`move_project_workspace_to_run`) onto `extracted_run`
    //    with Fuse blowing on repo-b after repo-a commits.
    std::fs::write(ws_a.join("move_a.txt"), "moved a\n").unwrap();
    std::fs::write(ws_b.join("move_b.txt"), "moved b\n").unwrap();
    fuse_b.arm(0);
    let move_res = host.block_on(host.move_project_workspace_to_run(
        &project,
        &extracted_run,
        "feat: two-repo move",
    ));
    assert!(move_res.is_err(), "repo-b fuse must fail move");
    assert!(
        journal_path.exists(),
        "durable journal must remain on disk after partial move"
    );

    fuse_b.reset();
    host.block_on(host.sweep()).unwrap();
    assert!(
        !journal_path.exists(),
        "journal must be removed after move recovery"
    );
    let move_links = host
        .block_on(store.records(&extracted_run.0, WORKSPACE_PLUGIN))
        .unwrap();
    assert_eq!(
        move_links.len(),
        4,
        "2 extract links + 2 move links must exist after move recovery"
    );
    let snap = host
        .block_on(host.refresh_project_megamerge(&project))
        .unwrap();
    assert!(snap.dirty_files.is_empty());
    assert_eq!(
        std::fs::read_to_string(ws_a.join("move_a.txt")).unwrap(),
        "moved a\n"
    );
    assert_eq!(
        std::fs::read_to_string(ws_b.join("move_b.txt")).unwrap(),
        "moved b\n"
    );
}

/// Issue #53: Simulate a crash after VCS landing restack but before SQLite
/// commits `LANDING_RECORD`, then perform 1,001 unrelated describe operations
/// in another workspace AND create a merged concurrent operation. Restarting
/// `Host` must find the durable receipt and finalize exactly once without
/// re-landing, then clear the receipt only after SQLite commits the record.
#[test]
fn landing_recovery_survives_1001_unrelated_ops_and_merged_concurrent_op() {
    use heiko_agent::{plugin::Plugin as _, tool::ToolCtx};
    use heiko_ui::host::LandingStep;

    let mut machine = Machine::new();
    machine.start_chat();
    let main = machine.main.clone();
    let child = machine.chats[0].id.clone();
    let fork_file = machine.chats[0].files[0].clone();

    let child_head = {
        let life = machine.life();
        life.host
            .block_on(life.repository.run_head(&child))
            .unwrap()
            .expect("fork committed")
    };

    // Simulate a crash right after VCS restack (before SQLite LANDING_RECORD).
    {
        let life = machine.life();
        life.host.cut_landing_after(Some(LandingStep::Restack));
        assert!(
            life.host.block_on(life.host.land(&child)).is_err(),
            "landing should simulate crash after Restack"
        );
    }

    // Durable receipt must exist on disk before SQLite commits LANDING_RECORD.
    let checkout_path = machine.disk.dir.path().join("p");
    let checkout =
        CheckoutRepo::open(&checkout_path, Identity::default()).unwrap();
    let receipt_path = checkout
        .layout()
        .repo_path()
        .join("heiko")
        .join("landings")
        .join(format!("{child_head}.json"));
    assert!(
        receipt_path.exists(),
        "durable landing receipt must exist after Restack: {}",
        receipt_path.display()
    );

    // Perform 1,001 unrelated describe operations in another workspace of the
    // same repository, AND create a merged concurrent operation via `jj`.
    let trunk = checkout.trunk().unwrap();
    let other_ws = checkout.add_workspace("other-unrelated", &trunk).unwrap();
    let describe_tool = heiko_vcs_host::VcsPlugin::new(other_ws.clone())
        .tools()
        .into_iter()
        .find(|t| t.name() == "vcs_describe")
        .expect("vcs_describe tool");
    for i in 0..1001 {
        heiko_testing::block_on(describe_tool.call(
            serde_json::json!({ "message": format!("unrelated {i}") }),
            ToolCtx::detached(),
        ))
        .unwrap();
    }
    if let Ok(jj) = std::env::var("HEIKO_TEST_JJ") {
        let base_op = String::from_utf8(
            std::process::Command::new(&jj)
                .current_dir(other_ws.root())
                .args([
                    "--no-pager",
                    "--color=never",
                    "op",
                    "log",
                    "--no-graph",
                    "-n",
                    "1",
                    "-T",
                    "id",
                ])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        let base_op = base_op.trim().to_owned();
        for side in ["concurrent-a", "concurrent-b"] {
            let out = std::process::Command::new(&jj)
                .current_dir(other_ws.root())
                .args([
                    "--ignore-working-copy",
                    "--at-op",
                    &base_op,
                    "describe",
                    "-m",
                    side,
                ])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "jj concurrent describe failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        let out = std::process::Command::new(&jj)
            .current_dir(other_ws.root())
            .args(["--ignore-working-copy", "describe", "-m", "merged"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "jj merge describe failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    drop(describe_tool);
    drop(other_ws);
    drop(checkout);

    // Drop the crashed Host and restart a fresh Host on the same Disk.
    machine.life.take();
    let restarted = Life::open(&machine.disk);
    let finished = restarted
        .host
        .block_on(restarted.host.finish_landings())
        .unwrap();
    assert_eq!(
        finished.len(),
        1,
        "expected exactly one recovered landing, got {finished:?}"
    );
    assert!(finished[0].recovered);
    assert_eq!(finished[0].from, child.0.as_ref());
    assert!(
        !receipt_path.exists(),
        "durable landing receipt must be cleared after SQLite commits LANDING_RECORD"
    );

    // Landed bytes remain intact on the parent's head and a second call finds
    // nothing left to finish.
    let checkout =
        CheckoutRepo::open(&checkout_path, Identity::default()).unwrap();
    let parent_head = checkout
        .head(&Head::Run(main))
        .unwrap()
        .expect("parent has landed head");
    assert_eq!(
        checkout.file_at(&parent_head, &fork_file).unwrap(),
        Some((format!("{fork_file}\n").into_bytes(), false))
    );
    assert!(
        restarted
            .host
            .block_on(restarted.host.finish_landings())
            .unwrap()
            .is_empty(),
        "subsequent finish_landings must not re-land"
    );
}
