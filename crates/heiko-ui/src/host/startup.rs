//! What the host finishes as it starts, for what the last heiko left
//! when it closed: workspaces and heads no open run owns.

use heiko_ui_plugin::vcs::{Keep, Owner, Standing};

use super::*;

/// What the store says of every run, for deciding what a sweep keeps.
struct Runs {
    records: Vec<heiko_store::RunRecord>,
    /// How each run started, by id: its repository and workspace.
    tags: HashMap<String, HostRecord>,
}

async fn runs(store: &Store) -> anyhow::Result<Runs> {
    // How each started, with every repository it works in by now.
    let tags = stored_tags(store).await?;
    Ok(Runs {
        records: store.retained_runs().await?,
        tags,
    })
}

/// What heiko tells a run it resumes after heiko closed in its middle, as
/// the message that starts its next turn.
pub const CUT_OFF: &str = "heiko closed while you were working, and cut \
    your last turn off. Your files are as that turn left them, \
    uncommitted changes included, but what it did after its last stored \
    step is not in this conversation. Check where the work stands, then \
    go on.";

impl Host {
    /// Goes on with `run`, which heiko closing cut off: in the workspace
    /// it has, with [`CUT_OFF`] as the message, on the model it was on.
    pub async fn resume_cut_off(&self, run: &RunId) -> anyhow::Result<()> {
        let record = self
            .store
            .run(&run.0)
            .await?
            .ok_or_else(|| anyhow::anyhow!("No run {}", run.0))?;
        if !matches!(record.completion, Some(Completion::Interrupted {})) {
            anyhow::bail!("{} was not cut off by heiko closing", run.0);
        }
        let choice = self.session_of(run).choice.unwrap_or_else(|| {
            ModelChoice::new(record.model.clone(), Effort::Medium)
        });
        self.resume_by_heiko(run, CUT_OFF, &choice).await
    }

    /// Sweep abandoned workspaces before refreshing the checkout.
    pub async fn recover(&self) -> anyhow::Result<()> {
        self.sweep().await
    }

    pub async fn sweep(&self) -> anyhow::Result<()> {
        // No run starts while the sweep reads what the checkouts hold and
        // who owns it: every repository's, locked in deterministic sorted
        // RepoId order to avoid deadlocking concurrent starts.
        let slots = self.catalog_state().repos.clone();
        let slot_ids: Vec<RepoId> =
            slots.iter().map(|slot| slot.id.clone()).collect();
        let _permits = self.lock_repos_sorted(&slot_ids).await;
        // What the checkouts hold, before what the store says: a run that
        // starts after is in neither.
        let mut held = Vec::new();
        for slot in slots {
            match slot.repository().await {
                Ok(repository) => {
                    let holds = repository.held().await?;
                    held.push((slot.id.clone(), repository, holds));
                }
                Err(error) => eprintln!("heiko-ui: cannot sweep: {error:#}"),
            }
        }
        let runs = runs(&self.store).await?;
        // The runs of this session, and the workspaces they work in,
        // which the store may not name yet.
        let (live, live_workspaces): (HashSet<String>, Vec<String>) = {
            let rt = self.run_table();
            (
                rt.iter()
                    .filter(|(_, entry)| {
                        entry.turn.control().is_some()
                            || entry.session.repo.is_some()
                            || entry.session.workspace.is_some()
                            || entry.session.choice.is_some()
                            || entry.session.issue.is_some()
                            || !entry.session.others.is_empty()
                    })
                    .map(|(run, _)| run.0.to_string())
                    .collect(),
                rt.iter()
                    .filter_map(|(_, entry)| entry.session.workspace.clone())
                    .collect(),
            )
        };
        for (repo, repository, holds) in held {
            let main = repository.main_workspace();
            let mut owners = self.owners(&repo, main, &runs, &live);
            owners.push(Owner {
                run: String::new(),
                standing: Standing::Kept,
                workspaces: live_workspaces.clone(),
                keep: Keep::Workspace(main.to_owned()),
            });
            repository.sweep(owners, holds).await?;
        }
        // A session may contain its own files and broken links. Only
        // explicit disposal of that session may remove its directory.
        Ok(())
    }

    /// The runs of `repo`, whose main chat works in `main`, that may own
    /// its workspaces and heads, and where each stands.
    fn owners(
        &self,
        repo: &RepoId,
        main: &str,
        runs: &Runs,
        live: &HashSet<String>,
    ) -> Vec<Owner> {
        let mut owners = Vec::new();
        for record in &runs.records {
            let Some(tag) = runs.tags.get(&record.id) else {
                continue;
            };
            // A run owns a workspace and a head in each repository it
            // works in.
            if !tag.repos.contains(repo) {
                continue;
            }
            owners.push(Owner {
                run: record.id.clone(),
                standing: if record.ending.is_some()
                    && !live.contains(&record.id)
                {
                    Standing::Landed
                } else {
                    Standing::Kept
                },
                workspaces: vec![RunId(record.id.clone().into()).storage_key()],
                keep: Keep::Workspace(main.to_owned()),
            });
        }
        owners
    }
}
