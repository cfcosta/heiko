//! What landing each finished fork would do, worked out in the
//! background: when the fork finishes, and whenever its parent's head
//! may have moved (the parent ended a turn, a sibling landed, a fork
//! closed). The sidebar reads from it whether a fork is ready to land
//! or would conflict ([`heiko_ui_remote::attention`]).

use std::{cell::RefCell, rc::Rc, time::Duration};

use heiko_ui_remote::attention::Forecast;

use super::{landing::Reading, *};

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

/// What a repository's runs look like, as far as forecasts go: each
/// run, whether it is going or closed, and its turn. A change in it may
/// have moved a parent's head or finished a fork.
type Shape = Vec<(RunId, bool, bool, u32)>;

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

    /// Whether `generation` is still the latest forecast asked for in
    /// `repo`.
    fn forecast_current(&self, repo: &str, generation: u64) -> bool {
        self.forecasts.lock().expect("not poisoned").get(repo)
            == Some(&generation)
    }
}

/// Keeps the workspace's landing forecasts current: each time a
/// repository's runs change shape, its finished forks get new ones.
pub(super) fn follow(
    host: &Arc<Host>,
    workspace: &Entity<Workspace>,
    cx: &mut App,
) {
    let shapes: Rc<RefCell<HashMap<String, Shape>>> = Rc::default();
    let last_version = Rc::new(std::cell::Cell::new(u64::MAX));
    let host = host.clone();
    cx.observe(workspace, move |workspace, cx| {
        let version = workspace.read(cx).runs_shape_version();
        if last_version.get() == version {
            return;
        }
        last_version.set(version);
        let changed: Vec<(String, Vec<RunId>)> = {
            let ws = workspace.read(cx);
            let mut shapes = shapes.borrow_mut();
            ws.catalog()
                .repos
                .iter()
                .filter_map(|repo| {
                    let shape: Shape = ws
                        .runs()
                        .iter()
                        .filter(|run| ws.repo_of(run) == repo.name)
                        .map(|run| {
                            (
                                run.id.clone(),
                                run.status.is_live(),
                                ws.is_closed(&run.id),
                                run.turn,
                            )
                        })
                        .collect();
                    if shapes.get(&repo.name) == Some(&shape) {
                        return None;
                    }
                    shapes.insert(repo.name.clone(), shape);
                    Some((repo.name.clone(), ws.finished_forks(&repo.name)))
                })
                .collect()
        };
        for (repo, forks) in changed {
            forecast_in_background(&host, repo, forks, workspace.clone(), cx);
        }
    })
    .detach();
}

/// Works out what landing each of `forks` in `repo` would do, off the
/// interface's thread, and shows it. A later call for the same
/// repository overtakes this one: it then shows nothing. A fork or a
/// parent still going keeps the forecast it had.
fn forecast_in_background(
    host: &Arc<Host>,
    repo: String,
    forks: Vec<RunId>,
    workspace: Entity<Workspace>,
    cx: &mut App,
) {
    let generation = {
        let mut forecasts = host.forecasts.lock().expect("not poisoned");
        let generation = forecasts.entry(repo.clone()).or_default();
        *generation += 1;
        *generation
    };
    if forks.is_empty() {
        return;
    }
    let counted = host.job();
    let job = {
        let (worker, repo) = (host.clone(), repo.clone());
        host.runtime.spawn(async move {
            let host = worker;
            tokio::time::sleep(host.forecast_wait).await;
            let mut found = Vec::new();
            let mut elsewhere = Vec::new();
            for fork in forks {
                if !host.forecast_current(&repo, generation) {
                    return (Vec::new(), Vec::new());
                }
                // Known, not made: a forecast writes nothing.
                let Ok(parent) = host.known_land_target(&fork).await else {
                    continue;
                };
                host.settle(&fork).await;
                if let Some(parent) = &parent {
                    host.settle(parent).await;
                }
                if host.is_running(&fork)
                    || parent.as_ref().is_some_and(|p| host.is_running(p))
                {
                    continue;
                }
                // One that works in several repositories: each one's.
                match host.forecast_landings(&fork).await {
                    Ok(repos) => elsewhere.extend(
                        repos.into_iter().map(|repo| (fork.clone(), repo)),
                    ),
                    Err(error) => eprintln!(
                        "heiko-ui: cannot forecast landing {}: {error:#}",
                        fork.0
                    ),
                }
                match host.forecast_landing(&fork).await {
                    Ok(forecast) => found.push((fork, forecast)),
                    Err(error) => eprintln!(
                        "heiko-ui: cannot forecast landing {}: {error:#}",
                        fork.0
                    ),
                }
            }
            (found, elsewhere)
        })
    };
    let host = host.clone();
    let workspace = workspace.downgrade();
    cx.spawn(async move |cx| {
        let _counted = counted;
        let Ok((found, elsewhere)) = job.await else {
            return;
        };
        if !host.forecast_current(&repo, generation) {
            return;
        }
        let _ = workspace.update(cx, |ws, cx| {
            for (run, forecast) in found {
                ws.apply(HostUpdate::Forecast { run, forecast }, cx);
            }
            for (run, repo) in elsewhere {
                ws.apply(
                    HostUpdate::RepoForecast {
                        run,
                        repo: repo.repo,
                        added: repo.added,
                        removed: repo.removed,
                        forecast: repo.forecast,
                    },
                    cx,
                );
            }
        });
    })
    .detach();
}
