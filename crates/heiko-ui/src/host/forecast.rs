//! What landing each finished fork would do, worked out in the
//! background: when the fork finishes, and whenever its parent's head
//! may have moved (the parent ended a turn, a sibling landed, a fork
//! closed). The sidebar reads from it whether a fork is ready to land
//! or would conflict ([`heiko_ui_remote::attention`]).
//!
//! When to forecast is decided here without the toolkit: a
//! [`ForecastPlanner`] reads the runs' shape and gives the forecasts to
//! start, and says whether one that finished is still the latest asked
//! for in its repository. `host::attach` watches the window's workspace
//! and shows what each forecast found.

use std::{
    collections::{BTreeMap, HashMap},
    time::Duration,
};

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    RepoId,
    vcs::{Newest, Onto},
};
use heiko_ui_remote::attention::Forecast;
use statig::{
    Outcome::{self, Handled, Transition},
    blocking::{IntoStateMachineExt as _, StateMachine},
    state_machine,
};

use super::{Host, landing::Reading};
use crate::update::HostUpdate;

/// How long a forecast waits for more changes before it starts: a
/// landing or a turn's end moves several runs at once.
pub(super) const SETTLE: Duration = Duration::from_millis(250);

impl Host {
    /// Waits `wait` for more changes before a forecast starts, in place
    /// of [`SETTLE`]: for a host whose runs end faster than a person's,
    /// as in tests.
    pub fn with_forecast_wait(mut self, wait: Duration) -> Self {
        self.forecast_wait = wait;
        self
    }
}

/// What landing a run would do in one of the repositories it works in
/// ([`Host::forecast_landings`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoForecast {
    pub repo: RepoId,
    /// The lines its work there adds and removes.
    pub added: usize,
    pub removed: usize,
    /// None when it has nothing to land there.
    pub forecast: Option<Forecast>,
}

impl Host {
    /// What landing `child` on its parent would do now: the preview's
    /// own reading ([`Self::land_dry`]), but one that writes nothing,
    /// neither catching the parent up with trunk nor making workspaces,
    /// so it can run while the person works. `None` when there is
    /// nothing to land.
    pub async fn forecast_landing(
        &self,
        child: &RunId,
    ) -> anyhow::Result<Option<Forecast>> {
        let repository = self.slot_of_run(child).await?.repository().await?;
        if repository.run_head(child).await?.is_none() {
            return Ok(None);
        }
        // A top-level run of a repository nothing landed in yet reads
        // trunk itself: a forecast makes nothing, not the run landings
        // go on either (ADR 0076).
        if self.known_land_target(child).await?.is_none() {
            let workspace = self.workspace_of(child).await?;
            let Newest::Commit(head) =
                repository.newest(child, &workspace).await?
            else {
                anyhow::bail!(
                    "{} has uncommitted or oversized untracked files",
                    child.0
                );
            };
            let landing = repository
                .land(heiko_ui_plugin::vcs::Land {
                    child: head,
                    workspace: repository.main_workspace().to_owned(),
                    onto: Onto::Trunk,
                    confirm: false,
                })
                .await?;
            return Ok(Some(Forecast::from(&landing)));
        }
        let landing = self.land_dry(child, Reading::Forecast).await?;
        Ok(Some(Forecast::from(&landing)))
    }

    /// What landing `child`, which works in several repositories (ADR
    /// 0075), would do in each it has not landed in, with the lines its
    /// work there adds and removes: read as
    /// [`Host::forecast_landing`] reads, writing nothing. Empty for a
    /// run of one repository. A repository whose main chat is going, or
    /// that cannot be read now, is left out.
    pub async fn forecast_landings(
        &self,
        child: &RunId,
    ) -> anyhow::Result<Vec<RepoForecast>> {
        // Read before the targets, which make what they land on.
        if self.repos_of(child).await?.len() < 2 {
            return Ok(Vec::new());
        }
        let targets = self.landing_targets(child).await?;
        let mut found = Vec::new();
        for target in targets {
            if self.landed_on(child, &target.on).await? {
                continue;
            }
            self.settle(&target.on).await;
            if self.is_running(&target.on) {
                continue;
            }
            let Some(slot) = self.slot(&target.name) else {
                continue;
            };
            let repository = slot.repository().await?;
            let landing = match self
                .land_dry_on(child, &target.on, Reading::Forecast)
                .await
            {
                Ok(landing) => landing,
                Err(error) => {
                    eprintln!(
                        "heiko-ui: cannot forecast landing {} in {}: {error:#}",
                        child.0, target.name
                    );
                    continue;
                }
            };
            // What its changes add and remove, against the trunk they
            // would land on.
            let (mut added, mut removed) = (0, 0);
            if !landing.changes.is_empty()
                && let Ok(trunk) = repository.trunk().await
                && let Ok(files) = repository.diff(&trunk, &landing.head).await
            {
                added = files.iter().map(|file| file.added).sum();
                removed = files.iter().map(|file| file.removed).sum();
            }
            found.push(RepoForecast {
                repo: target.repo,
                added,
                removed,
                forecast: (!landing.changes.is_empty())
                    .then(|| Forecast::from(&landing)),
            });
        }
        Ok(found)
    }

    /// Works out what landing each of `forks` in `repo` would do, as
    /// forecast `generation` of the repository, after waiting
    /// [`Self::with_forecast_wait`] for more changes. Gives up, finding
    /// nothing, once a later forecast is asked for there
    /// ([`Self::ask_forecast`]). A fork or a parent still going keeps the
    /// forecast it had.
    pub(super) async fn forecast_forks(
        &self,
        repo: &str,
        generation: u64,
        forks: Vec<RunId>,
    ) -> Forecasts {
        tokio::time::sleep(self.forecast_wait).await;
        let mut found = Forecasts::default();
        for fork in forks {
            if !self.forecast_current(repo, generation) {
                return Forecasts::default();
            }
            // Known, not made: a forecast writes nothing.
            let Ok(parent) = self.known_land_target(&fork).await else {
                continue;
            };
            self.settle(&fork).await;
            if let Some(parent) = &parent {
                self.settle(parent).await;
            }
            if self.is_running(&fork)
                || parent.as_ref().is_some_and(|p| self.is_running(p))
            {
                continue;
            }
            // One that works in several repositories: each one's.
            match self.forecast_landings(&fork).await {
                Ok(repos) => found
                    .elsewhere
                    .extend(repos.into_iter().map(|repo| (fork.clone(), repo))),
                Err(error) => eprintln!(
                    "heiko-ui: cannot forecast landing {}: {error:#}",
                    fork.0
                ),
            }
            match self.forecast_landing(&fork).await {
                Ok(forecast) => found.landings.push((fork, forecast)),
                Err(error) => eprintln!(
                    "heiko-ui: cannot forecast landing {}: {error:#}",
                    fork.0
                ),
            }
        }
        found
    }

    /// Asks for forecast `generation` in `repo`: one still working out
    /// an earlier one there gives up ([`Self::forecast_forks`]).
    pub(super) fn ask_forecast(&self, repo: &str, generation: u64) {
        self.repo_state_by_name(repo)
            .forecast_seq
            .store(generation, std::sync::atomic::Ordering::Release);
    }

    /// Whether `generation` is still the latest forecast asked for in
    /// `repo`.
    fn forecast_current(&self, repo: &str, generation: u64) -> bool {
        self.repo_state_by_name(repo)
            .forecast_seq
            .load(std::sync::atomic::Ordering::Acquire)
            == generation
    }
}

/// What one forecast found: what landing each fork would do on its
/// parent, and in each other repository it works in.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Forecasts {
    pub landings: Vec<(RunId, Option<Forecast>)>,
    pub elsewhere: Vec<(RunId, RepoForecast)>,
}

impl Forecasts {
    /// The updates that show what was found.
    pub(super) fn into_updates(self) -> Vec<HostUpdate> {
        let landings = self
            .landings
            .into_iter()
            .map(|(run, forecast)| HostUpdate::Forecast { run, forecast });
        let elsewhere = self.elsewhere.into_iter().map(|(run, repo)| {
            HostUpdate::RepoForecast {
                run,
                repo: repo.repo,
                added: repo.added,
                removed: repo.removed,
                forecast: repo.forecast,
            }
        });
        landings.chain(elsewhere).collect()
    }
}

/// A run as forecasts see it: a change in any of this may have moved a
/// parent's head or finished a fork.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunShape {
    /// The repository it works in, as the catalog names it.
    pub repo: String,
    pub run: RunId,
    pub live: bool,
    pub closed: bool,
    pub turn: u32,
}

/// Each repository's runs as last seen, to tell which changed shape.
#[derive(Debug, Default)]
pub(crate) struct RepoShapeTracker {
    /// The workspace's `runs_shape_version` when last read: the runs
    /// are only read again once it moves.
    version: Option<u64>,
    /// Each repository's runs, in the workspace's order.
    shapes: HashMap<String, Vec<RunShape>>,
}

impl RepoShapeTracker {
    /// The repositories among `repos` whose runs changed shape since
    /// last seen, each with its finished forks (`finished_forks`), at
    /// the workspace's `version`; none while it has not moved. The runs
    /// are read (`runs`) only when it has.
    pub(crate) fn reshaped(
        &mut self,
        version: u64,
        repos: &[String],
        runs: impl FnOnce() -> Vec<RunShape>,
        finished_forks: impl Fn(&str) -> Vec<RunId>,
    ) -> Vec<(String, Vec<RunId>)> {
        if self.version == Some(version) {
            return Vec::new();
        }
        self.version = Some(version);
        let mut by_repo: BTreeMap<&str, Vec<RunShape>> = repos
            .iter()
            .map(|repo| (repo.as_str(), Vec::new()))
            .collect();
        for run in runs() {
            if let Some(shape) = by_repo.get_mut(run.repo.as_str()) {
                shape.push(run);
            }
        }
        repos
            .iter()
            .filter_map(|repo| {
                let shape = by_repo.remove(repo.as_str())?;
                if self.shapes.get(repo) == Some(&shape) {
                    return None;
                }
                self.shapes.insert(repo.clone(), shape);
                Some((repo.clone(), finished_forks(repo)))
            })
            .collect()
    }
}

/// What a repository's forecast is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ForecastInput {
    /// The repository's runs changed shape: a new forecast is asked for,
    /// of this many finished forks.
    Reshape { forks: usize },
    /// The forecast of `generation` finished.
    Finish { generation: u64 },
}

/// One repository's forecasts, from the interface's side: idle, or
/// working out the latest one asked for. A reshape overtakes the
/// forecast going on; one that finishes after being overtaken is
/// stale, and shows nothing.
#[derive(Debug, Default)]
pub(crate) struct RepoForecastMachine {
    /// The latest forecast asked for, counted from 1.
    latest: u64,
}

#[state_machine(
    initial = "State::idle()",
    state(derive(Debug, Clone, Copy, PartialEq, Eq))
)]
impl RepoForecastMachine {
    #[state]
    fn idle(
        &mut self,
        context: &mut bool,
        event: &ForecastInput,
    ) -> Outcome<State> {
        *context = false;
        match *event {
            ForecastInput::Reshape { forks } => self.reshape(forks),
            // Nothing is going on: whatever finished was overtaken.
            ForecastInput::Finish { .. } => Handled,
        }
    }

    #[state]
    fn computing(
        &mut self,
        generation: &mut u64,
        context: &mut bool,
        event: &ForecastInput,
    ) -> Outcome<State> {
        *context = false;
        match *event {
            ForecastInput::Reshape { forks } => self.reshape(forks),
            ForecastInput::Finish { generation: done }
                if done == *generation =>
            {
                *context = true;
                Transition(State::idle())
            }
            ForecastInput::Finish { .. } => Handled,
        }
    }
}

impl RepoForecastMachine {
    /// Asks for the next forecast: of `forks` forks, worked out from now;
    /// of none, nothing to work out.
    fn reshape(&mut self, forks: usize) -> Outcome<State> {
        self.latest += 1;
        if forks == 0 {
            Transition(State::idle())
        } else {
            Transition(State::computing(self.latest))
        }
    }
}

/// A forecast to start: the `generation`-th asked for in `repo`, of its
/// finished `forks`. One of no forks starts nothing, but still overtakes
/// the forecast going on there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ForecastJob {
    pub repo: String,
    pub generation: u64,
    pub forks: Vec<RunId>,
}

/// Decides when the workspace's landing forecasts are worked out, and
/// which finished ones are shown: each time a repository's runs change
/// shape, its finished forks get a new forecast, which overtakes the
/// one going on there.
#[derive(Default)]
pub(crate) struct ForecastPlanner {
    shapes: RepoShapeTracker,
    repos: HashMap<String, StateMachine<RepoForecastMachine>>,
}

impl ForecastPlanner {
    /// The forecasts to start now that the workspace is at `version`
    /// ([`RepoShapeTracker::reshaped`]).
    pub(crate) fn plan(
        &mut self,
        version: u64,
        repos: &[String],
        runs: impl FnOnce() -> Vec<RunShape>,
        finished_forks: impl Fn(&str) -> Vec<RunId>,
    ) -> Vec<ForecastJob> {
        let mut current = false;
        self.shapes
            .reshaped(version, repos, runs, finished_forks)
            .into_iter()
            .map(|(repo, forks)| {
                let machine = self.machine(&repo);
                machine.handle_with_context(
                    &ForecastInput::Reshape { forks: forks.len() },
                    &mut current,
                );
                let generation = machine.inner().latest;
                ForecastJob {
                    repo,
                    generation,
                    forks,
                }
            })
            .collect()
    }

    /// Forecast `generation` of `repo` finished: whether it is still the
    /// latest asked for there, so what it found is shown.
    pub(crate) fn finish(&mut self, repo: &str, generation: u64) -> bool {
        let mut current = false;
        self.machine(repo).handle_with_context(
            &ForecastInput::Finish { generation },
            &mut current,
        );
        current
    }

    fn machine(
        &mut self,
        repo: &str,
    ) -> &mut StateMachine<RepoForecastMachine> {
        self.repos
            .entry(repo.to_owned())
            .or_insert_with(|| RepoForecastMachine::default().state_machine())
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    const REPOS: [&str; 2] = ["alpha", "beta"];
    const RUNS: [&str; 3] = ["r1", "r2", "r3"];

    fn repos() -> Vec<String> {
        REPOS.iter().map(|repo| (*repo).to_owned()).collect()
    }

    fn shape(repo: &str, run: &str, live: bool, turn: u32) -> RunShape {
        RunShape {
            repo: repo.to_owned(),
            run: RunId(run.into()),
            live,
            closed: false,
            turn,
        }
    }

    fn state_of(planner: &ForecastPlanner, repo: &str) -> Option<State> {
        planner.repos.get(repo).map(|machine| *machine.state())
    }

    /// The planner against a record of each repository's last shape,
    /// latest forecast and the one being worked out.
    struct Planning {
        planner: ForecastPlanner,
        /// The workspace's `runs_shape_version` last observed (`None` before
        /// the first observation, which starts at `0`).
        version: Option<u64>,
        /// Each repository's runs as last planned on.
        shapes: HashMap<String, Vec<RunShape>>,
        /// The latest forecast asked for in each repository.
        latest: HashMap<String, u64>,
        /// The forecast each repository is working out.
        computing: HashMap<String, u64>,
        /// Every forecast started, finished or not.
        started: Vec<(String, u64)>,
    }

    #[hegel::state_machine]
    impl Planning {
        /// The workspace changed: its version moved, or not, and its runs
        /// are drawn anew.
        #[rule]
        fn workspace_changed(&mut self, tc: TestCase) {
            let bump = tc.draw(gs::booleans());
            let runs: Vec<RunShape> = REPOS
                .iter()
                .flat_map(|repo| RUNS.iter().map(move |run| (*repo, *run)))
                .filter(|_| tc.draw(gs::booleans()))
                .map(|(repo, run)| {
                    let live = tc.draw(gs::booleans());
                    let closed = tc.draw(gs::booleans());
                    let turn = tc.draw(gs::integers::<u32>().max_value(2));
                    RunShape {
                        repo: repo.to_owned(),
                        run: RunId(run.into()),
                        live,
                        closed,
                        turn,
                    }
                })
                .collect();
            let forks: HashMap<String, Vec<RunId>> = REPOS
                .iter()
                .map(|repo| {
                    let ids: Vec<RunId> = RUNS
                        .iter()
                        .filter(|_| tc.draw(gs::booleans()))
                        .map(|run| RunId((*run).into()))
                        .collect();
                    ((*repo).to_owned(), ids)
                })
                .collect();
            let (version, moved) = match self.version {
                None => (0, true),
                Some(v) if bump => (v + 1, true),
                Some(v) => (v, false),
            };
            self.version = Some(version);
            let read = runs.clone();
            let jobs = self.planner.plan(
                version,
                &repos(),
                move || {
                    assert!(
                        moved,
                        "the runs are read only once the version moves"
                    );
                    read
                },
                |repo| forks[repo].clone(),
            );
            let mut expected = Vec::new();
            if moved {
                for repo in REPOS {
                    let now: Vec<RunShape> = runs
                        .iter()
                        .filter(|run| run.repo == repo)
                        .cloned()
                        .collect();
                    if self.shapes.get(repo) == Some(&now) {
                        continue;
                    }
                    self.shapes.insert(repo.to_owned(), now);
                    let generation =
                        self.latest.entry(repo.to_owned()).or_default();
                    *generation += 1;
                    let forks = forks[repo].clone();
                    if forks.is_empty() {
                        self.computing.remove(repo);
                    } else {
                        self.computing.insert(repo.to_owned(), *generation);
                        self.started.push((repo.to_owned(), *generation));
                    }
                    expected.push(ForecastJob {
                        repo: repo.to_owned(),
                        generation: *generation,
                        forks,
                    });
                }
            }
            assert_eq!(jobs, expected);
        }

        /// A forecast finishes (either one started earlier or an arbitrary
        /// generation): shown only if it is still the latest computing one in
        /// its repository.
        #[rule]
        fn forecast_finished(&mut self, tc: TestCase) {
            let (repo, generation) = if !self.started.is_empty()
                && tc.draw(gs::booleans())
            {
                tc.draw(gs::sampled_from(self.started.clone()))
            } else {
                let repo = tc.draw(gs::sampled_from(REPOS.to_vec()));
                let max_gen = self.latest.get(repo).copied().unwrap_or(0) + 1;
                let generation =
                    tc.draw(gs::integers::<u64>().max_value(max_gen));
                (repo.to_owned(), generation)
            };
            let shown = self.planner.finish(&repo, generation);
            let current = self.computing.get(&repo) == Some(&generation);
            assert_eq!(shown, current, "{repo} forecast {generation}");
            if current {
                self.computing.remove(&repo);
            }
        }

        /// Each repository computes exactly the forecast the record says.
        #[invariant(always_run)]
        fn machines_match_the_record(&self, _tc: TestCase) {
            for repo in REPOS {
                let expected = match self.computing.get(repo) {
                    Some(&generation) => Some(State::Computing { generation }),
                    None if self.latest.contains_key(repo) => {
                        Some(State::Idle {})
                    }
                    None => state_of(&self.planner, repo)
                        .filter(|s| *s == State::Idle {}),
                };
                assert_eq!(state_of(&self.planner, repo), expected, "{repo}");
            }
        }
    }

    #[hegel::test(test_cases = 200)]
    fn only_the_latest_forecast_of_a_repository_is_shown(tc: TestCase) {
        let planning = Planning {
            planner: ForecastPlanner::default(),
            version: None,
            shapes: HashMap::new(),
            latest: HashMap::new(),
            computing: HashMap::new(),
            started: Vec::new(),
        };
        hegel::stateful::machine(planning).steps(40).run(tc);
    }

    fn plan(
        planner: &mut ForecastPlanner,
        version: u64,
        runs: Vec<RunShape>,
        forks: &[&str],
    ) -> Vec<ForecastJob> {
        let forks: Vec<RunId> =
            forks.iter().map(|run| RunId((*run).into())).collect();
        planner.plan(version, &repos(), || runs, |_| forks.clone())
    }

    /// The first look forecasts every repository, a run's turn moving
    /// forecasts its own again, and nothing else.
    #[test]
    fn a_repository_is_forecast_again_only_when_its_runs_change_shape() {
        let mut planner = ForecastPlanner::default();
        let jobs = plan(
            &mut planner,
            0,
            vec![shape("alpha", "r1", false, 1)],
            &["r1"],
        );
        let planned: Vec<(&str, u64)> = jobs
            .iter()
            .map(|job| (job.repo.as_str(), job.generation))
            .collect();
        assert_eq!(planned, [("alpha", 1), ("beta", 1)]);
        assert!(
            plan(
                &mut planner,
                1,
                vec![shape("alpha", "r1", false, 1)],
                &["r1"]
            )
            .is_empty()
        );
        let jobs = plan(
            &mut planner,
            2,
            vec![shape("alpha", "r1", false, 2)],
            &["r1"],
        );
        assert_eq!(
            jobs,
            [ForecastJob {
                repo: "alpha".into(),
                generation: 2,
                forks: vec![RunId("r1".into())],
            }]
        );
    }

    /// While the workspace's version stays, its runs are not read.
    #[test]
    fn runs_are_not_read_while_the_version_stays() {
        let mut planner = ForecastPlanner::default();
        plan(&mut planner, 7, Vec::new(), &[]);
        let jobs = planner.plan(
            7,
            &repos(),
            || panic!("read the runs at the same version"),
            |_| panic!("read the forks at the same version"),
        );
        assert!(jobs.is_empty());
    }

    /// A forecast overtaken by a later one shows nothing, even once the
    /// later one finished; the later one shows.
    #[test]
    fn a_forecast_overtaken_by_a_later_one_shows_nothing() {
        let mut planner = ForecastPlanner::default();
        plan(
            &mut planner,
            0,
            vec![shape("alpha", "r1", true, 1)],
            &["r1"],
        );
        plan(
            &mut planner,
            1,
            vec![shape("alpha", "r1", false, 1)],
            &["r1"],
        );
        assert_eq!(
            state_of(&planner, "alpha"),
            Some(State::Computing { generation: 2 })
        );
        assert!(!planner.finish("alpha", 1));
        assert!(planner.finish("alpha", 2));
        assert!(!planner.finish("alpha", 1));
        assert!(!planner.finish("alpha", 2), "shown once");
        assert_eq!(state_of(&planner, "alpha"), Some(State::Idle {}));
    }

    /// A reshape that leaves no finished fork still overtakes the
    /// forecast going on: it shows nothing when it finishes.
    #[test]
    fn a_reshape_with_no_forks_overtakes_the_forecast_going_on() {
        let mut planner = ForecastPlanner::default();
        plan(
            &mut planner,
            0,
            vec![shape("alpha", "r1", false, 1)],
            &["r1"],
        );
        let jobs =
            plan(&mut planner, 1, vec![shape("alpha", "r1", true, 2)], &[]);
        assert_eq!(jobs[0].generation, 2);
        assert!(jobs[0].forks.is_empty());
        assert_eq!(state_of(&planner, "alpha"), Some(State::Idle {}));
        assert!(!planner.finish("alpha", 1));
    }
}
