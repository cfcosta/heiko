//! The landing queue on the host (ADR 0024, 0026): the [`Lane`] of each
//! run whose sub-agents land on it, restored from its stored records,
//! and the run they land on as a [`Main`]. Everything here blocks: call
//! it off the interface's thread.

use heiko_ui_state::queue::{MainConflicts, Waiting, conflicts_remain};

pub use super::queue::QUEUE_PLUGIN;
use super::{
    queue::{Drained, Lane, Main, Preview, Record, Unlandable, drain},
    *,
};

/// What a drain of a run's landing queue did, for the interface.
#[derive(Debug)]
pub struct DrainReport {
    /// The run its queue lands on.
    pub main: RunId,
    /// Its repository.
    pub repo: String,
    /// The chats that landed, in order, with what each landing did.
    pub landed: Vec<(RunId, Landing)>,
    /// The chats that could not land, and why: they left the queue.
    pub failed: Vec<(RunId, String)>,
    /// heiko's turn on the run, with this message: it reports the
    /// sub-agents the drain landed or dropped (ADR 0026), and resolves
    /// what the last landing left.
    pub resolve: Option<String>,
    /// Conflicts newly left on the run, to tell the person of.
    pub notify: Option<Vec<String>>,
    /// The queue and the mark as the drain left them.
    pub queue: Vec<Waiting>,
    pub conflicts: Option<MainConflicts>,
}

/// Hears that conflicts are still on a run after its turn: the run, its
/// repository, and the files. The coordinator wires it to the desktop's
/// notifications.
pub type ConflictsHook = Arc<dyn Fn(&RunId, &str, &[String]) + Send + Sync>;

/// The run a drain lands its queue on.
struct OnRepo<'a> {
    host: &'a Host,
    main: RunId,
    landings: Vec<(RunId, Landing)>,
}

impl Main for OnRepo<'_> {
    async fn busy(&self) -> bool {
        self.host.settle(&self.main).await;
        self.host.is_running(&self.main)
    }

    async fn conflicts(&mut self) -> anyhow::Result<Vec<String>> {
        self.host.main_conflicts(&self.main).await
    }

    async fn preview(&mut self, run: &str) -> Result<Preview, Unlandable> {
        let child = RunId(run.into());
        self.unlandable(&child).await?;
        self.host
            .preview_landing_on(&child, &self.main)
            .await
            .map(|landing| Preview {
                changes: landing.changes.len(),
                conflicts: landing.conflicts,
            })
            .map_err(|error| self.why(error))
    }

    async fn land(&mut self, run: &str) -> Result<Vec<String>, Unlandable> {
        let child = RunId(run.into());
        self.unlandable(&child).await?;
        // `wait` may take a sub-agent first: it lands it itself.
        if !self.host.take_sub_agent(&child) {
            return Err(Unlandable::Gone);
        }
        let landing = self
            .host
            .land_on(&child, &self.main)
            .await
            .map_err(|error| self.why(error))?;
        let conflicts = landing.conflicts.clone();
        self.landings.push((child, landing));
        Ok(conflicts)
    }

    async fn title(&self, run: &str) -> String {
        self.host
            .title_of(&RunId(run.into()))
            .await
            .unwrap_or_else(|_| run.to_owned())
    }

    fn taken(&self, run: &str) -> bool {
        self.host.sub_agent_taken(&RunId(run.into()))
    }

    async fn store(&mut self, record: &Record) -> anyhow::Result<()> {
        self.host.store_queue_record(&self.main, record).await
    }
}

impl OnRepo<'_> {
    /// A chat that ended for good leaves the queue; one that is going
    /// again keeps its place.
    async fn unlandable(&self, child: &RunId) -> Result<(), Unlandable> {
        if self.host.sub_agent_taken(child) {
            return Err(Unlandable::Gone);
        }
        match self.host.ending_of(child).await {
            Ok(Some(_)) => return Err(Unlandable::Gone),
            Ok(None) => {}
            Err(error) => return Err(Unlandable::Failed(format!("{error:#}"))),
        }
        // One that works in several repositories lands here once.
        match self.host.landed_on(child, &self.main).await {
            Ok(true) => return Err(Unlandable::Gone),
            Ok(false) => {}
            Err(error) => return Err(Unlandable::Failed(format!("{error:#}"))),
        }
        if self.host.is_running(&self.main) {
            return Err(Unlandable::Busy);
        }
        Ok(())
    }

    fn why(&self, error: anyhow::Error) -> Unlandable {
        if self.host.is_running(&self.main) {
            Unlandable::Busy
        } else {
            Unlandable::Failed(format!("{error:#}"))
        }
    }
}

impl Host {
    /// Calls `hook` when conflicts are still on a run after its turn.
    pub fn on_conflicts_on_main(mut self, hook: ConflictsHook) -> Self {
        self.conflicts_hook = Some(hook);
        self
    }

    /// Whether sub-agents ever waited to land on `run` this session: its
    /// turns then hold and drain its queue.
    pub(super) fn has_lane(&self, run: &RunId) -> bool {
        self.run_table()
            .get(run)
            .is_some_and(|entry| entry.lane.is_some())
    }

    /// Does `f` with `main`'s lane, restored from the store the first
    /// time.
    pub(super) async fn with_lane<R>(
        &self,
        main: &RunId,
        f: impl FnOnce(&mut Lane) -> R,
    ) -> anyhow::Result<R> {
        let mut f = Some(f);
        if let Some(lane) = self
            .run_table()
            .get_mut(main)
            .and_then(|entry| entry.lane.as_mut())
        {
            return Ok(f.take().expect("once")(lane));
        }
        let records: Vec<Record> = self
            .store
            .plugin_entries(&main.0, QUEUE_PLUGIN)
            .await?
            .iter()
            .filter_map(|(_, body)| serde_json::from_str(body).ok())
            .collect();
        // Restored once: another call may have restored it meanwhile.
        let mut rt = self.run_table();
        let lane = rt
            .entry(main)
            .lane
            .get_or_insert_with(|| Lane::restore(&records));
        Ok(f.take().expect("once")(lane))
    }

    async fn store_queue_record(
        &self,
        main: &RunId,
        record: &Record,
    ) -> anyhow::Result<()> {
        self.store
            .append_turn(
                &main.0,
                &[Entry::Plugin {
                    plugin: QUEUE_PLUGIN.to_owned(),
                    body: serde_json::to_string(record)?,
                }],
                TurnUsage::default(),
            )
            .await?;
        Ok(())
    }

    /// Carries out what `main`'s lane asked for outside a drain.
    pub(super) async fn perform(
        &self,
        main: &RunId,
        actions: Vec<super::queue::Action>,
    ) -> anyhow::Result<Drained> {
        let mut drained = Drained::default();
        let mut repo = OnRepo {
            host: self,
            main: main.clone(),
            landings: Vec::new(),
        };
        drained.perform(&mut repo, actions).await?;
        Ok(drained)
    }

    /// The files `main`'s workspace holds in conflict: none before its
    /// first turn made one. `main` must be idle.
    pub async fn main_conflicts(
        &self,
        main: &RunId,
    ) -> anyhow::Result<Vec<String>> {
        let Ok(workspace) = self.workspace_of(main).await else {
            return Ok(Vec::new());
        };
        let repository = self.slot_of_run(main).await?.repository().await?;
        repository.conflicts(&workspace).await
    }

    /// `main`'s landing queue and the conflicts on it, as stored.
    pub async fn landing_queue(
        &self,
        main: &RunId,
    ) -> anyhow::Result<(Vec<Waiting>, Option<MainConflicts>)> {
        self.with_lane(main, |lane| {
            (lane.waiting().to_vec(), lane.conflicts().cloned())
        })
        .await
    }

    /// Why a chat may not fork `main` now, if it may not: a landing left
    /// conflicts on it.
    pub(super) async fn refuse_fork_of(
        &self,
        main: &RunId,
    ) -> anyhow::Result<()> {
        if let Some(why) =
            self.with_lane(main, |lane| lane.refuse_chat()).await?
        {
            anyhow::bail!(why);
        }
        Ok(())
    }

    /// Main started a turn: nothing lands until it ends.
    pub(super) async fn main_started(&self, main: &RunId) {
        if let Err(error) = self.with_lane(main, Lane::started).await {
            eprintln!("heiko-ui: cannot read the landing queue: {error:#}");
        }
    }

    /// Whether the person's landing of `child` waits in its parent's
    /// queue (ADR 0076: a fork lands on its parent, queuing while the
    /// parent runs): the parent is going, or others wait before it. The
    /// queue lands a fork in its home repository, so one that changed
    /// several lands in all at once when its parent stops, instead.
    pub async fn lands_by_queue(&self, child: &RunId) -> anyhow::Result<bool> {
        let Some(parent) = self.known_land_target(child).await? else {
            return Ok(false);
        };
        self.settle(&parent).await;
        let waits = self.is_running(&parent)
            || self
                .with_lane(&parent, |lane| {
                    !lane.waiting().is_empty() || lane.conflicts().is_some()
                })
                .await?;
        let touched = super::history::touched_by(&self.store, &child.0).await?;
        Ok(waits && touched.len() <= 1)
    }

    /// The person asked to land `child`: it joins its parent's queue,
    /// with the conflicts they saw in its last preview as confirmed, and
    /// what may land now lands. Queued already, it takes the conflicts
    /// its last preview found as confirmed, in its place.
    pub async fn queue_landing(
        &self,
        child: &RunId,
    ) -> anyhow::Result<DrainReport> {
        let parent = self.land_target(child).await?;
        let state = self.repo_state_of(&parent).await?;
        let _draining = state.draining.lock().await;
        match self.ending_of(child).await? {
            None => {}
            Some(Ending::Landed { .. } | Ending::Merged { .. }) => {
                anyhow::bail!("{} landed already", child.0)
            }
            Some(Ending::Dropped) => {
                anyhow::bail!("{} was dropped; it cannot land", child.0)
            }
        }
        self.settle(child).await;
        if self.is_running(child) {
            anyhow::bail!(
                "{} is still running; land it once it finishes",
                child.0
            );
        }
        // A chat never previewed lands only cleanly: nobody confirmed
        // conflicts for it.
        let seen = self
            .run_table()
            .get(child)
            .and_then(|entry| entry.previews.get(&parent))
            .cloned()
            .unwrap_or_default();
        let title = self.title_of(child).await?;
        let actions = self
            .with_lane(&parent, |lane| {
                let known = lane.waiting().iter().find(|w| *w.run == *child.0);
                let waiting = match known {
                    Some(known) => Waiting {
                        confirmed: known.conflicts.clone(),
                        title,
                        ..known.clone()
                    },
                    None => Waiting {
                        run: child.0.to_string(),
                        title,
                        changes: seen.changes,
                        conflicts: seen.conflicts.clone(),
                        confirmed: seen.conflicts,
                        sub_agent: None,
                    },
                };
                lane.queue(waiting)
            })
            .await?;
        self.perform(&parent, actions).await?;
        let (drained, landings) = self.drain_locked(&parent).await?;
        self.report(&parent, drained, landings).await
    }

    /// Takes `child` out of its parent's queue; what may land now lands.
    pub async fn unqueue(&self, child: &RunId) -> anyhow::Result<DrainReport> {
        let main = self.land_target(child).await?;
        self.unqueue_from(child, &main).await
    }

    /// Takes `child` out of `main`'s queue; what may land there now
    /// lands.
    pub async fn unqueue_from(
        &self,
        child: &RunId,
        main: &RunId,
    ) -> anyhow::Result<DrainReport> {
        let main = main.clone();
        let state = self.repo_state_of(&main).await?;
        let _draining = state.draining.lock().await;
        let actions =
            self.with_lane(&main, |lane| lane.unqueue(&child.0)).await?;
        self.perform(&main, actions).await?;
        let (drained, landings) = self.drain_locked(&main).await?;
        self.report(&main, drained, landings).await
    }

    /// The person will resolve `main`'s conflicts themselves.
    pub async fn dismiss_conflicts(
        &self,
        main: &RunId,
    ) -> anyhow::Result<DrainReport> {
        let state = self.repo_state_of(main).await?;
        let _draining = state.draining.lock().await;
        let actions = self.with_lane(main, Lane::dismiss).await?;
        self.perform(main, actions).await?;
        self.report(main, Drained::default(), Vec::new()).await
    }

    /// The message heiko's turn resolving `main`'s conflicts starts with
    /// again: the last one, or one naming the files.
    pub async fn resolve_again_prompt(
        &self,
        main: &RunId,
    ) -> anyhow::Result<String> {
        self.with_lane(main, |lane| match lane.conflicts() {
            Some(conflicts) if !conflicts.prompt.is_empty() => {
                Ok(conflicts.prompt.clone())
            }
            Some(conflicts) => Ok(conflicts_remain(&conflicts.files)),
            None => Err(anyhow::anyhow!("main has no conflicts left")),
        })
        .await?
    }

    /// `main`'s turn ended: what it left in conflict marks it, or its
    /// mark goes, and what may land now lands.
    pub async fn main_turn_ended(
        &self,
        main: &RunId,
    ) -> anyhow::Result<DrainReport> {
        let state = self.repo_state_of(main).await?;
        let _draining = state.draining.lock().await;
        self.settle(main).await;
        if self.is_running(main) {
            return self.report(main, Drained::default(), Vec::new()).await;
        }
        let files = self.main_conflicts(main).await?;
        let actions = self.with_lane(main, |lane| lane.ended(files)).await?;
        let mut drained = self.perform(main, actions).await?;
        let (more, landings) = self.drain_locked(main).await?;
        drained.landed.extend(more.landed);
        drained.failed.extend(more.failed);
        drained.reported.extend(more.reported);
        drained.resolve = more.resolve;
        drained.notify = drained.notify.or(more.notify);
        self.report(main, drained, landings).await
    }

    /// The person stopped `main`'s turn: what it left in conflict marks
    /// it, or its mark goes, but nothing lands and heiko starts no turn on
    /// it. What waits lands after its next turn, or when a sub-agent
    /// ends.
    pub async fn main_turn_stopped(
        &self,
        main: &RunId,
    ) -> anyhow::Result<DrainReport> {
        let state = self.repo_state_of(main).await?;
        let _draining = state.draining.lock().await;
        self.settle(main).await;
        if self.is_running(main) {
            return self.report(main, Drained::default(), Vec::new()).await;
        }
        let files = self.main_conflicts(main).await?;
        let actions = self.with_lane(main, |lane| lane.ended(files)).await?;
        let drained = self.perform(main, actions).await?;
        self.report(main, drained, Vec::new()).await
    }

    /// heiko's resolving turn on `main` did not start: main is idle with
    /// what the landing left on it.
    pub async fn resolving_failed(
        &self,
        main: &RunId,
    ) -> anyhow::Result<DrainReport> {
        let state = self.repo_state_of(main).await?;
        let _draining = state.draining.lock().await;
        let files = self.main_conflicts(main).await?;
        let actions = self
            .with_lane(main, |lane| lane.not_resolving(files))
            .await?;
        let drained = self.perform(main, actions).await?;
        self.report(main, drained, Vec::new()).await
    }

    /// Lands what may land on `main` now (`queue::drain`).
    pub async fn drain_main(
        &self,
        main: &RunId,
    ) -> anyhow::Result<DrainReport> {
        let state = self.repo_state_of(main).await?;
        let _draining = state.draining.lock().await;
        let (drained, landings) = self.drain_locked(main).await?;
        self.report(main, drained, landings).await
    }

    pub(super) async fn drain_locked(
        &self,
        main: &RunId,
    ) -> anyhow::Result<(Drained, Vec<(RunId, Landing)>)> {
        // A copy: the interface reads the lane meanwhile, and what changes
        // it is serialized by `draining`.
        let mut lane = self.with_lane(main, |lane| lane.clone()).await?;
        let mut repo = OnRepo {
            host: self,
            main: main.clone(),
            landings: Vec::new(),
        };
        let drained = drain(&mut lane, &mut repo).await;
        let landings = std::mem::take(&mut repo.landings);
        // The lane goes back whatever the drain came to: what it did is
        // stored as it went.
        self.with_lane(main, |kept| {
            // A turn main started meanwhile still counts.
            if kept.is_busy() {
                lane.started();
            }
            *kept = lane;
        })
        .await?;
        Ok((drained?, landings))
    }

    pub(super) async fn report(
        &self,
        main: &RunId,
        drained: Drained,
        landings: Vec<(RunId, Landing)>,
    ) -> anyhow::Result<DrainReport> {
        let (queue, conflicts) = self.landing_queue(main).await?;
        let resolve = self
            .report_prompt(&drained.reported, &landings, drained.resolve)
            .await;
        let failed = drained.failed;
        Ok(DrainReport {
            main: main.clone(),
            repo: self
                .slot_of_run(main)
                .await
                .map(|slot| slot.name)
                .unwrap_or_default(),
            landed: landings,
            failed: failed
                .into_iter()
                .map(|(run, why)| (RunId(run.as_str().into()), why))
                .collect(),
            resolve,
            notify: drained.notify,
            queue,
            conflicts,
        })
    }

    /// Drains every run that ever had a queue, as heiko starts: what
    /// waited when it closed lands now, and the conflicts on each are
    /// read again.
    pub async fn drain_all(&self) -> Vec<DrainReport> {
        let queued =
            match self.store.plugin_entries_everywhere(QUEUE_PLUGIN).await {
                Ok(entries) => entries,
                Err(error) => {
                    eprintln!(
                        "heiko-ui: cannot read the landing queues: {error:#}"
                    );
                    return Vec::new();
                }
            };
        let mut runs: Vec<RunId> = Vec::new();
        for (run, _) in queued {
            let run = RunId(run.into());
            if !runs.contains(&run) {
                runs.push(run);
            }
        }
        let mut reports = Vec::new();
        for main in runs {
            match self.drain_main(&main).await {
                Ok(report) => reports.push(report),
                Err(error) => eprintln!(
                    "heiko-ui: cannot land what waits on {}: {error:#}",
                    main.0
                ),
            }
        }
        reports
    }
}

/// Holds a resolving turn's stop once while conflicts remain on its run:
/// "Conflicts remain in a.rs, b.rs. Resolve them and commit."
pub(super) struct ResolveHold {
    pub(super) workspace: Arc<dyn RunWorkspace>,
}

#[async_trait]
impl Plugin for ResolveHold {
    fn name(&self) -> &str {
        "heiko-resolve-hold"
    }

    async fn start(
        &self,
        _plan: &mut RunPlan,
        _ctx: &PluginCtx,
    ) -> Result<Box<dyn PluginRun>, PluginError> {
        Ok(Box::new(HoldOnce {
            workspace: self.workspace.clone(),
            held: false,
        }))
    }
}

struct HoldOnce {
    workspace: Arc<dyn RunWorkspace>,
    held: bool,
}

#[async_trait]
impl PluginRun for HoldOnce {
    async fn before_stop(
        &mut self,
        _message: &heiko_ai::message::AssistantMessage,
        _ctx: &PluginCtx,
    ) -> Result<heiko_agent::plugin::StopDecision, PluginError> {
        use heiko_agent::plugin::StopDecision;
        if self.held {
            return Ok(StopDecision::Stop);
        }
        let files = self
            .workspace
            .conflicts()
            .await
            .map_err(|error| PluginError::from(format!("{error:#}")))?;
        if files.is_empty() {
            return Ok(StopDecision::Stop);
        }
        self.held = true;
        Ok(StopDecision::Continue(conflicts_remain(&files)))
    }
}
